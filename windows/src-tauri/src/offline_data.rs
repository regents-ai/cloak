//! Offline Data: public datasets downloaded straight from their hosts (never through Tor)
//! into `<data dir>/offline-data/<dataset id>`, with resumable `.part` downloads and safe `.tar.gz` extraction.

use std::{
    collections::{BTreeSet, HashMap, HashSet}, fs::{self, File, OpenOptions}, io::{self, Write},
    path::{Component, Path, PathBuf}, sync::{Arc, LazyLock, Mutex, MutexGuard, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant},
};
use cloak_core::{make_owner_only_dir, models::OFFLINE_DATASETS_JSON, set_owner_only_file_permissions};
use flate2::read::GzDecoder;
use reqwest::header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State, async_runtime::JoinHandle};
use uuid::Uuid;
use crate::{AppError, CloakRuntime, lock_state, platform_io, session_log};

const EVENT_OFFLINE_DATA_CHANGED: &str = "cloak://offline-data-changed";
const EMIT_EVERY: Duration = Duration::from_millis(200);
const REPORT_EVERY_BYTES: u64 = 128 * 1024;

#[derive(Deserialize)] #[serde(rename_all = "camelCase")]
struct Dataset {
    id: String, name: String, subtitle_pc: String, website_url: String,
    source_label: String, searchable: bool, tiers: Vec<Tier>, files: Vec<DataFile>,
}
#[derive(Deserialize)] #[serde(rename_all = "camelCase")]
struct Tier { level: u8, label: String, summary: String }
#[derive(Deserialize)] #[serde(rename_all = "camelCase")]
struct DataFile { filename: String, installed_name: String, url: String, bytes: u64, min_level: u8, extract_tar_gz: bool }

static DATASETS: LazyLock<Vec<Dataset>> = LazyLock::new(|| {
    serde_json::from_str(OFFLINE_DATASETS_JSON).expect("valid reference/offline-datasets.json")
});

impl Dataset {
    fn min_level(&self) -> u8 { self.tiers[0].level }
    fn max_level(&self) -> u8 { self.tiers[self.tiers.len() - 1].level }
    fn clamp(&self, level: u8) -> u8 { level.clamp(self.min_level(), self.max_level()) }
    fn files_up_to(&self, level: u8) -> impl Iterator<Item = &DataFile> { self.files.iter().filter(move |f| f.min_level <= level) }
    fn missing(&'static self, level: u8, installed: &BTreeSet<String>) -> Vec<&'static DataFile> {
        self.files.iter().filter(|f| f.min_level <= level && !installed.contains(&f.installed_name)).collect()
    }
    fn complete_level(&'static self, installed: &BTreeSet<String>) -> u8 {
        self.tiers.iter().take_while(|t| self.missing(t.level, installed).is_empty()).last().map_or(0, |t| t.level)
    }
}
fn find(id: &str) -> Result<&'static Dataset, AppError> { DATASETS.iter().find(|d| d.id == id).ok_or_else(|| AppError::NotFound(format!("No offline dataset {id}."))) }
fn folder(data_dir: &Path, id: &str) -> PathBuf { data_dir.join("offline-data").join(id) }
fn installed_names(dir: &Path) -> BTreeSet<String> { fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| !n.ends_with(".part") && !n.starts_with('.')).collect() }

camel_struct!(@ser pub struct OfflineDatasetDto {
    id: &'static str, name: &'static str, subtitle: &'static str, website_url: &'static str,
    source_label: &'static str, searchable: bool, folder: String, tiers: Vec<OfflineTierDto>,
    selected_level: u8, downloaded_level: u8, has_files: bool, progress: Option<OfflineProgressDto>, error: Option<String>,
});
camel_struct!(@ser pub struct OfflineTierDto { level: u8, label: &'static str, summary: &'static str, total_bytes: u64, missing_bytes: u64 });
camel_struct!(@ser pub struct OfflineProgressDto { file_name: &'static str, completed_bytes: u64, total_bytes: u64, completed_files: usize, total_files: usize });

struct Active { run: Uuid, task: JoinHandle<()>, cancel: Arc<AtomicBool>, extract_lock: Arc<tokio::sync::Mutex<()>>, progress: OfflineProgressDto }
#[derive(Default)] struct Runs { active: HashMap<&'static str, Active>, removing: HashSet<&'static str>, errors: HashMap<&'static str, String> }
#[derive(Default)] pub struct OfflineData(Mutex<Runs>);
impl OfflineData {
    fn runs(&self) -> Result<MutexGuard<'_, Runs>, AppError> { lock_state(&self.0) }
    pub fn cancel_all(&self) {
        if let Ok(mut runs) = self.0.lock() {
            for (_, a) in runs.active.drain() { a.cancel.store(true, Ordering::SeqCst); a.task.abort(); }
        }
    }
}

fn datasets(runtime: &CloakRuntime, data: &OfflineData) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let cfg = runtime.door_state.config();
    let disk: Vec<_> = DATASETS.iter().map(|d| { let dir = folder(&runtime.data_dir, &d.id); let inst = installed_names(&dir); (dir, inst) }).collect();
    let runs = data.runs()?;
    Ok(DATASETS.iter().zip(disk).map(|(d, (dir, installed))| {
        let downloaded_level = d.complete_level(&installed);
        let selected_level = cfg.offline_data_levels.get(&d.id).copied()
            .filter(|lvl| (d.min_level()..=d.max_level()).contains(lvl)).unwrap_or_else(|| downloaded_level.max(d.min_level()));
        OfflineDatasetDto {
            id: &d.id, name: &d.name, subtitle: &d.subtitle_pc, website_url: &d.website_url, source_label: &d.source_label, searchable: d.searchable,
            folder: fs::canonicalize(&dir).unwrap_or(dir).to_string_lossy().into_owned(),
            tiers: d.tiers.iter().map(|t| OfflineTierDto {
                level: t.level, label: &t.label, summary: &t.summary,
                total_bytes: d.files_up_to(t.level).map(|f| f.bytes).sum(),
                missing_bytes: d.missing(t.level, &installed).iter().map(|f| f.bytes).sum(),
            }).collect(),
            selected_level, downloaded_level, has_files: !installed.is_empty(),
            progress: runs.active.get(d.id.as_str()).map(|a| a.progress.clone()), error: runs.errors.get(d.id.as_str()).cloned(),
        }
    }).collect())
}
fn emit_changed(app: &AppHandle) { if let Ok(snap) = datasets(&app.state::<Arc<CloakRuntime>>(), &app.state::<OfflineData>()) { let _ = app.emit(EVENT_OFFLINE_DATA_CHANGED, snap); } }
fn save_level(runtime: &CloakRuntime, dataset: &Dataset, level: Option<u8>) -> Result<(), AppError> {
    let updated = runtime.door_state.update_config(|cfg| {
        if let Some(lvl) = level { cfg.offline_data_levels.insert(dataset.id.clone(), lvl); } else { cfg.offline_data_levels.remove(&dataset.id); }
    });
    runtime.save_config_and_sync(&updated)
}

#[tauri::command] pub async fn get_offline_data(runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>) -> Result<Vec<OfflineDatasetDto>, AppError> { datasets(&runtime, &data) }
#[tauri::command] pub async fn set_offline_data_level(dataset_id: String, level: u8, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?; save_level(&runtime, dataset, Some(dataset.clamp(level)))?; datasets(&runtime, &data)
}
#[tauri::command] pub async fn download_offline_data(dataset_id: String, level: u8, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    { let runs = data.runs()?; if runs.active.contains_key(dataset.id.as_str()) || runs.removing.contains(dataset.id.as_str()) { return datasets(&runtime, &data); } }
    let level = dataset.clamp(level);
    save_level(&runtime, dataset, Some(level))?;
    let dir = folder(&runtime.data_dir, &dataset.id);
    let missing = dataset.missing(level, &installed_names(&dir));
    {
        let mut runs = data.runs()?;
        if runs.removing.contains(dataset.id.as_str()) { return datasets(&runtime, &data); }
        runs.errors.remove(dataset.id.as_str());
        if let Some(first) = missing.first() && !runs.active.contains_key(dataset.id.as_str()) {
            let progress = OfflineProgressDto { file_name: &first.filename, completed_bytes: 0, total_bytes: missing.iter().map(|f| f.bytes).sum(), completed_files: 0, total_files: missing.len() };
            let (run, cancel, extract_lock) = (Uuid::new_v4(), Arc::new(AtomicBool::new(false)), Arc::new(tokio::sync::Mutex::new(())));
            let task = tauri::async_runtime::spawn(run_download(app.clone(), &dataset.id, run, dir, missing, Arc::clone(&cancel), Arc::clone(&extract_lock)));
            runs.active.insert(&dataset.id, Active { run, task, cancel, extract_lock, progress });
        }
    }
    datasets(&runtime, &data)
}
#[tauri::command] pub async fn cancel_offline_data(dataset_id: String, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>) -> Result<Vec<OfflineDatasetDto>, AppError> {
    if let Some(active) = data.runs()?.active.remove(find(&dataset_id)?.id.as_str()) { active.cancel.store(true, Ordering::SeqCst); active.task.abort(); }
    datasets(&runtime, &data)
}
#[tauri::command] pub async fn remove_offline_data(dataset_id: String, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    struct RemovingGuard<'a> { data: &'a OfflineData, id: &'static str }
    impl Drop for RemovingGuard<'_> { fn drop(&mut self) { if let Ok(mut r) = self.data.0.lock() { r.removing.remove(self.id); } } }
    let active = { let mut runs = data.runs()?; runs.removing.insert(&dataset.id); runs.errors.remove(dataset.id.as_str()); runs.active.remove(dataset.id.as_str()) };
    let _removing = RemovingGuard { data: &data, id: &dataset.id };
    if let Some(active) = active {
        active.cancel.store(true, Ordering::SeqCst);
        active.task.abort();
        let _ = active.task.await;
        let _ = active.extract_lock.lock().await;
    }
    let dir = folder(&runtime.data_dir, &dataset.id);
    if let Ok(canonical) = fs::canonicalize(&dir) {
        let path = canonical.to_string_lossy();
        for linked in runtime.list_rag_folders_internal()? { if linked.path == path { runtime.remove_rag_folder_internal(&linked.id)?; } }
    }
    let name = &dataset.name;
    tokio::task::spawn_blocking(move || match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(AppError::Storage(format!("Couldn't delete the {name} files. Close any app using them, then try again."))),
        _ => Ok(()),
    }).await??;
    save_level(&runtime, dataset, None)?;
    datasets(&runtime, &data)
}
tauri_rt_cmd!(pub open_offline_data_folder(dataset_id: String) -> (), |rt| {
    let dir = folder(&rt.data_dir, &find(&dataset_id)?.id);
    make_owner_only_dir(&dir).map_err(|e| AppError::Storage(e.to_string()))?;
    platform_io::open_folder_in_os(&dir)
});

struct Reporter { app: AppHandle, id: &'static str, run: Uuid, emitted: Instant }
impl Reporter {
    fn update(&mut self, change: impl FnOnce(&mut OfflineProgressDto)) {
        if let Ok(mut runs) = self.app.state::<OfflineData>().0.lock() && let Some(active) = runs.active.get_mut(self.id) && active.run == self.run { change(&mut active.progress); }
        if self.emitted.elapsed() >= EMIT_EVERY { self.emitted = Instant::now(); emit_changed(&self.app); }
    }
}
async fn run_download(app: AppHandle, id: &'static str, run: Uuid, dir: PathBuf, missing: Vec<&'static DataFile>, cancel: Arc<AtomicBool>, extract_lock: Arc<tokio::sync::Mutex<()>>) {
    let mut reporter = Reporter { app: app.clone(), id, run, emitted: Instant::now() };
    let result = download_all(&mut reporter, &dir, &missing, &cancel, &extract_lock).await;
    if let Ok(mut runs) = app.state::<OfflineData>().0.lock() && runs.active.get(id).is_some_and(|a| a.run == run) {
        runs.active.remove(id);
        if let Err(msg) = result { runs.errors.insert(id, msg); }
    }
    emit_changed(&app);
}
async fn download_all(reporter: &mut Reporter, dir: &Path, missing: &[&'static DataFile], cancel: &Arc<AtomicBool>, extract_lock: &Arc<tokio::sync::Mutex<()>>) -> Result<(), String> {
    make_owner_only_dir(dir).map_err(|e| save_error(e, "this dataset"))?;
    let (client, total, mut finished) = (platform_io::http_client()?, missing.iter().map(|f| f.bytes).sum::<u64>(), 0u64);
    for (index, file) in missing.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) { return Err("Download cancelled.".into()); }
        reporter.update(|p| { p.file_name = &file.filename; p.completed_bytes = finished; p.completed_files = index; });
        let dest = dir.join(&file.filename);
        fetch(client, file, &dest, |rx| reporter.update(|p| p.completed_bytes = (finished + rx).min(total))).await?;
        if file.extract_tar_gz {
            let (archive, into, c, lock) = (dest.clone(), dir.to_path_buf(), Arc::clone(cancel), Arc::clone(extract_lock));
            tokio::task::spawn_blocking(move || {
                let _guard = lock.blocking_lock();
                extract_tar_gz(&archive, &into, &c)?;
                let _ = fs::remove_file(&archive);
                Ok::<_, String>(())
            }).await.map_err(|e| e.to_string())??;
        }
        finished += file.bytes;
    }
    Ok(())
}

fn save_error(e: io::Error, what: &str) -> String {
    session_log::note("offline-data", format!("Saving {what} failed: {e}"));
    if e.kind() == io::ErrorKind::StorageFull { format!("Not enough space on this PC for {what}.") } else { format!("Couldn't save {what} on this PC.") }
}
fn interrupted(e: reqwest::Error) -> String {
    session_log::note("offline-data", format!("Download stopped: {e}"));
    "The download was interrupted. Click Download again to continue.".into()
}
async fn fetch(client: &reqwest::Client, file: &DataFile, destination: &Path, mut on_bytes: impl FnMut(u64)) -> Result<(), String> {
    let (part, val_path) = (destination.with_file_name(format!("{}.part", file.filename)), destination.with_file_name(format!("{}.part.etag", file.filename)));
    let clear_part = || { let _ = fs::remove_file(&part); let _ = fs::remove_file(&val_path); };
    let validator = fs::read_to_string(&val_path).map(|v| v.trim().to_string()).unwrap_or_default();
    let existing = if validator.is_empty() { 0 } else { fs::metadata(&part).map_or(0, |m| m.len()) };
    let mut req = client.get(&file.url);
    if existing > 0 { req = req.header(RANGE, format!("bytes={existing}-")).header(IF_RANGE, &validator); }
    let mut resp = req.send().await.map_err(interrupted)?;
    let status = resp.status().as_u16();
    if status == 416 && existing > 0 { clear_part(); return Err("Partial file out of range. Click Download again to retry cleanly.".into()); }
    if status != 200 && status != 206 { return Err(format!("Download failed (HTTP {status}).")); }
    let resuming = status == 206 && existing > 0 && part.exists();
    if resuming && !resp.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or_default().trim().to_ascii_lowercase().starts_with(&format!("bytes {existing}-")) {
        clear_part(); return Err("Server returned an unexpected byte range. Click Download again to restart cleanly.".into());
    }
    let mut out = if resuming { OpenOptions::new().append(true).open(&part) }
        else { File::create(&part).and_then(|f| set_owner_only_file_permissions(&part).map(|()| f)) }.map_err(|e| save_error(e, &file.filename))?;
    if !resuming {
        match resp.headers().get(ETAG).or_else(|| resp.headers().get(LAST_MODIFIED)).and_then(|v| v.to_str().ok()).filter(|v| !v.trim().is_empty()) {
            Some(v) => { let _ = fs::write(&val_path, v); } None => { let _ = fs::remove_file(&val_path); }
        }
    }
    let (mut written, mut reported) = if resuming { on_bytes(existing); (existing, existing) } else { (0, 0) };
    while let Some(chunk) = resp.chunk().await.map_err(interrupted)? {
        out.write_all(&chunk).map_err(|e| save_error(e, &file.filename))?;
        written += chunk.len() as u64;
        if written - reported >= REPORT_EVERY_BYTES { reported = written; on_bytes(written); }
    }
    drop(out); on_bytes(written);
    let _ = fs::remove_file(destination);
    fs::rename(&part, destination).map_err(|e| save_error(e, &file.filename))?;
    let _ = fs::remove_file(&val_path);
    Ok(())
}
fn extract_tar_gz(archive: &Path, dir: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let open = || File::open(archive).map(|f| tar::Archive::new(GzDecoder::new(f)));
    let inspect_err = |_| format!("Couldn't inspect {name}.");
    for entry in open().map_err(inspect_err)?.entries().map_err(inspect_err)? {
        if cancel.load(Ordering::SeqCst) { return Err("Cancelled.".into()); }
        if entry.map_err(inspect_err)?.path().map_err(inspect_err)?.components().any(|c| matches!(c, Component::RootDir | Component::Prefix(_) | Component::ParentDir)) {
            return Err(format!("Refused unsafe archive path in {name}."));
        }
    }
    let mut arch = open().map_err(|e| format!("Couldn't unpack {name}: {e}"))?;
    for entry in arch.entries().map_err(|e| format!("Couldn't unpack {name}: {e}"))? {
        if cancel.load(Ordering::SeqCst) { return Err("Cancelled.".into()); }
        entry.map_err(|e| format!("Couldn't unpack {name}: {e}"))?.unpack_in(dir).map_err(|e| format!("Couldn't unpack {name}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    fn tar_gz(path: &Path, build: impl FnOnce(&mut tar::Builder<GzEncoder<File>>)) {
        let mut b = tar::Builder::new(GzEncoder::new(File::create(path).unwrap(), Compression::default()));
        build(&mut b); b.into_inner().unwrap().finish().unwrap();
    }
    fn raw_file(b: &mut tar::Builder<GzEncoder<File>>, name: &[u8], data: &[u8]) {
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
        h.set_size(data.len() as u64); h.set_mode(0o644); h.set_entry_type(tar::EntryType::Regular); h.set_cksum();
        b.append(&h, data).unwrap();
    }
    #[test]
    fn unpacking_never_writes_outside_the_dataset_folder() {
        let root = tempfile::tempdir().unwrap();
        let (dir, outside, archive) = (root.path().join("tinfoilkit"), root.path().join("outside"), root.path().join("kit.tar.gz"));
        fs::create_dir_all(&dir).unwrap(); fs::create_dir_all(&outside).unwrap();
        let no_cancel = AtomicBool::new(false);
        for evil in [&b"TinfoilKit/../../outside/up.txt"[..], b"/cloak-offline-absolute.txt"] {
            tar_gz(&archive, |b| { raw_file(b, b"TinfoilKit/first.txt", b"first"); raw_file(b, evil, b"owned"); });
            assert_eq!(extract_tar_gz(&archive, &dir, &no_cancel), Err("Refused unsafe archive path in kit.tar.gz.".into()));
            assert!(fs::read_dir(&dir).unwrap().next().is_none());
        }
        tar_gz(&archive, |b| {
            let mut link = tar::Header::new_gnu(); link.set_entry_type(tar::EntryType::Symlink); link.set_size(0); link.set_mode(0o777);
            b.append_link(&mut link, "TinfoilKit/out", &outside).unwrap();
            raw_file(b, b"TinfoilKit/out/owned.txt", b"owned");
        });
        assert!(extract_tar_gz(&archive, &dir, &no_cancel).is_err() && fs::read_dir(&outside).unwrap().next().is_none());
    }
}
