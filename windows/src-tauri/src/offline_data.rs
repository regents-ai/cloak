//! Offline Data: public datasets downloaded straight from their hosts (never through Tor)
//! into `<data dir>/offline-data/<dataset id>`, with resumable `.part` downloads and
//! path-traversal-safe `.tar.gz` extraction.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cloak_core::{make_owner_only_dir, set_owner_only_file_permissions};
use flate2::read::GzDecoder;
use reqwest::header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

use crate::platform_io::open_folder_in_os;
use crate::{AppError, CloakRuntime, lock_state, session_log};

const EVENT_OFFLINE_DATA_CHANGED: &str = "cloak://offline-data-changed";
const EMIT_EVERY: Duration = Duration::from_millis(200);
const REPORT_EVERY_BYTES: u64 = 128 * 1024;

struct Dataset {
    id: &'static str, name: &'static str, subtitle: &'static str, website_url: &'static str,
    source_label: &'static str, searchable: bool, tiers: &'static [Tier], files: &'static [DataFile],
}
struct Tier { level: u8, label: &'static str, summary: &'static str }
struct DataFile { filename: &'static str, installed_name: &'static str, url: &'static str, bytes: u64, min_level: u8, extract_tar_gz: bool }

const fn file(filename: &'static str, url: &'static str, bytes: u64, min_level: u8) -> DataFile {
    DataFile { filename, installed_name: filename, url, bytes, min_level, extract_tar_gz: false }
}

#[rustfmt::skip]
static DATASETS: [Dataset; 4] = [
    Dataset {
        id: "tinfoilkit", name: "Tinfoil Kit",
        subtitle: "Open-source offline library with Wikipedia, medical and repair guides, offline maps, and local AI in one portable folder (v1.0.0 launcher & setup kit).",
        website_url: "https://github.com/tudor-city-ventures/tinfoil-kit", source_label: "GitHub", searchable: false,
        tiers: &[Tier { level: 1, label: "Kit v1.0.0", summary: "TinfoilKit.tar.gz unpacked with SETUP & Open launchers" }],
        files: &[DataFile {
            filename: "TinfoilKit.tar.gz", installed_name: "TinfoilKit",
            url: "https://github.com/tudor-city-ventures/tinfoil-kit/releases/download/v1.0.0/TinfoilKit.tar.gz",
            bytes: 12_213_157, min_level: 1, extract_tar_gz: true,
        }],
    },
    Dataset {
        id: "kiwix", name: "Kiwix Library",
        subtitle: "Modular offline ZIM archives (WikiMed, Stack Exchange, iFixit, Wikipedia) readable with the open-source Kiwix app.",
        website_url: "https://library.kiwix.org", source_label: "Kiwix", searchable: false,
        tiers: &[
            Tier { level: 1, label: "Minimal", summary: "WikiMed medical reference" },
            Tier { level: 2, label: "Compact", summary: "+ InfoSec Stack Exchange" },
            Tier { level: 3, label: "Standard", summary: "+ Top English Wikipedia & iFixit repair guides" },
            Tier { level: 4, label: "Maximum", summary: "+ Unix/Linux Stack Exchange & Full English Wikipedia" },
        ],
        files: &[
            file("wikipedia_en_medicine_mini_2026-10.zim", "https://download.kiwix.org/zim/wikipedia/wikipedia_en_medicine_mini_2026-10.zim", 174_400_000, 1),
            file("security.stackexchange.com_en_all_2026-10.zim", "https://download.kiwix.org/zim/stack_exchange/security.stackexchange.com_en_all_2026-10.zim", 439_800_000, 2),
            file("wikipedia_en_top_nopic_2026-09.zim", "https://download.kiwix.org/zim/wikipedia/wikipedia_en_top_nopic_2026-09.zim", 2_745_900_000, 3),
            file("ifixit_en_all_2025-12.zim", "https://download.kiwix.org/zim/ifixit/ifixit_en_all_2025-12.zim", 3_570_700_000, 3),
            file("unix.stackexchange.com_en_all_2026-10.zim", "https://download.kiwix.org/zim/stack_exchange/unix.stackexchange.com_en_all_2026-10.zim", 1_316_300_000, 4),
            file("wikipedia_en_all_nopic_2026-06.zim", "https://download.kiwix.org/zim/wikipedia/wikipedia_en_all_nopic_2026-06.zim", 52_690_700_000, 4),
        ],
    },
    Dataset {
        id: "devdocs", name: "DevDocs",
        subtitle: "Offline developer & API documentation JSON bundles (CLI, Web, Python, SQL, Systems). Searchable on this PC in Library.",
        website_url: "https://devdocs.io", source_label: "GitHub", searchable: true,
        tiers: &[
            Tier { level: 1, label: "Minimal", summary: "Git, Bash, HTTP, Markdown, jq" },
            Tier { level: 2, label: "Compact", summary: "+ JavaScript, TypeScript, HTML, CSS, Python 3.13, Node, React" },
            Tier { level: 3, label: "Standard", summary: "+ Go, C, PostgreSQL 17, SQLite, Docker, Kubernetes" },
            Tier { level: 4, label: "Maximum", summary: "+ Rust & C++ full reference" },
        ],
        files: &[
            file("git.json", "https://documents.devdocs.io/git/db.json", 6_334_850, 1),
            file("bash.json", "https://documents.devdocs.io/bash/db.json", 958_336, 1),
            file("http.json", "https://documents.devdocs.io/http/db.json", 7_047_986, 1),
            file("markdown.json", "https://documents.devdocs.io/markdown/db.json", 33_555, 1),
            file("jq.json", "https://documents.devdocs.io/jq/db.json", 311_991, 1),
            file("javascript.json", "https://documents.devdocs.io/javascript/db.json", 12_370_828, 2),
            file("typescript.json", "https://documents.devdocs.io/typescript/db.json", 1_947_534, 2),
            file("html.json", "https://documents.devdocs.io/html/db.json", 5_529_381, 2),
            file("css.json", "https://documents.devdocs.io/css/db.json", 15_878_611, 2),
            file("python-3.13.json", "https://documents.devdocs.io/python~3.13/db.json", 19_127_630, 2),
            file("node.json", "https://documents.devdocs.io/node/db.json", 6_856_259, 2),
            file("react.json", "https://documents.devdocs.io/react/db.json", 8_981_282, 2),
            file("go.json", "https://documents.devdocs.io/go/db.json", 4_973_652, 3),
            file("c.json", "https://documents.devdocs.io/c/db.json", 5_128_537, 3),
            file("postgresql-17.json", "https://documents.devdocs.io/postgresql~17/db.json", 8_336_477, 3),
            file("sqlite.json", "https://documents.devdocs.io/sqlite/db.json", 16_104_928, 3),
            file("docker.json", "https://documents.devdocs.io/docker/db.json", 4_328_150, 3),
            file("kubernetes.json", "https://documents.devdocs.io/kubernetes/db.json", 1_302_728, 3),
            file("rust.json", "https://documents.devdocs.io/rust/db.json", 70_119_547, 4),
            file("cpp.json", "https://documents.devdocs.io/cpp/db.json", 44_891_108, 4),
        ],
    },
    Dataset {
        id: "courtlistener", name: "CourtListener Bulk Data",
        subtitle: "Free Law Project public-domain U.S. courts, judges, citation graphs, and case law opinions (compressed CSV).",
        website_url: "https://www.courtlistener.com/help/api/bulk/", source_label: "Docs", searchable: false,
        tiers: &[
            Tier { level: 1, label: "Minimal", summary: "U.S. Courts & Judges directory" },
            Tier { level: 2, label: "Compact", summary: "+ Full Case Citation Graph" },
            Tier { level: 3, label: "Standard", summary: "+ Opinion Clusters & Case Metadata" },
            Tier { level: 4, label: "Maximum", summary: "+ Full U.S. Court Opinions text archive" },
        ],
        files: &[
            file("courts-2026-09-30.csv.bz2", "https://com-courtlistener-storage.s3-us-west-2.amazonaws.com/bulk-data/courts-2026-09-30.csv.bz2", 80_000, 1),
            file("people-db-people-2026-09-30.csv.bz2", "https://com-courtlistener-storage.s3-us-west-2.amazonaws.com/bulk-data/people-db-people-2026-09-30.csv.bz2", 460_000, 1),
            file("citation-map-2026-09-30.csv.bz2", "https://com-courtlistener-storage.s3-us-west-2.amazonaws.com/bulk-data/citation-map-2026-09-30.csv.bz2", 533_110_000, 2),
            file("opinion-clusters-2026-09-30.csv.bz2", "https://com-courtlistener-storage.s3-us-west-2.amazonaws.com/bulk-data/opinion-clusters-2026-09-30.csv.bz2", 2_467_610_000, 3),
            file("opinions-2026-09-30.csv.bz2", "https://com-courtlistener-storage.s3-us-west-2.amazonaws.com/bulk-data/opinions-2026-09-30.csv.bz2", 55_252_640_000, 4),
        ],
    },
];

impl Dataset {
    fn min_level(&self) -> u8 { self.tiers[0].level }
    fn max_level(&self) -> u8 { self.tiers[self.tiers.len() - 1].level }
    fn clamp(&self, level: u8) -> u8 { level.clamp(self.min_level(), self.max_level()) }
    fn files_up_to(&self, level: u8) -> impl Iterator<Item = &'static DataFile> { self.files.iter().filter(move |f| f.min_level <= level) }
    fn missing(&self, level: u8, installed: &BTreeSet<String>) -> Vec<&'static DataFile> {
        self.files_up_to(level).filter(|f| !installed.contains(f.installed_name)).collect()
    }
    fn complete_level(&self, installed: &BTreeSet<String>) -> u8 {
        self.tiers.iter().take_while(|t| self.missing(t.level, installed).is_empty()).last().map_or(0, |t| t.level)
    }
}

fn find(id: &str) -> Result<&'static Dataset, AppError> {
    DATASETS.iter().find(|d| d.id == id).ok_or_else(|| AppError::NotFound(format!("No offline dataset {id}.")))
}
fn folder(data_dir: &Path, id: &str) -> PathBuf { data_dir.join("offline-data").join(id) }
fn installed_names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir).into_iter().flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| !n.ends_with(".part") && !n.starts_with('.')).collect()
}

camel_struct!(@ser pub struct OfflineDatasetDto {
    id: &'static str, name: &'static str, subtitle: &'static str, website_url: &'static str,
    source_label: &'static str, searchable: bool, folder: String, tiers: Vec<OfflineTierDto>,
    selected_level: u8, downloaded_level: u8, has_files: bool,
    progress: Option<OfflineProgressDto>, error: Option<String>,
});
camel_struct!(@ser pub struct OfflineTierDto {
    level: u8, label: &'static str, summary: &'static str, total_bytes: u64, missing_bytes: u64,
});
camel_struct!(@ser pub struct OfflineProgressDto {
    file_name: &'static str, completed_bytes: u64, total_bytes: u64, completed_files: usize, total_files: usize,
});

struct Active { run: Uuid, task: JoinHandle<()>, progress: OfflineProgressDto }
#[derive(Default)]
struct Runs { active: HashMap<&'static str, Active>, errors: HashMap<&'static str, String> }
#[derive(Default)]
pub struct OfflineData(Mutex<Runs>);
impl OfflineData { fn runs(&self) -> Result<MutexGuard<'_, Runs>, AppError> { lock_state(&self.0) } }

fn datasets(runtime: &CloakRuntime, data: &OfflineData) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let cfg = runtime.door_state.config();
    let disk: Vec<_> = DATASETS.iter().map(|d| { let dir = folder(&runtime.data_dir, d.id); let inst = installed_names(&dir); (dir, inst) }).collect();
    let runs = data.runs()?;
    Ok(DATASETS.iter().zip(disk).map(|(d, (dir, installed))| {
        let downloaded_level = d.complete_level(&installed);
        let selected_level = cfg.offline_data_levels.get(d.id).copied()
            .filter(|lvl| (d.min_level()..=d.max_level()).contains(lvl))
            .unwrap_or_else(|| downloaded_level.max(d.min_level()));
        OfflineDatasetDto {
            id: d.id, name: d.name, subtitle: d.subtitle, website_url: d.website_url,
            source_label: d.source_label, searchable: d.searchable,
            folder: fs::canonicalize(&dir).unwrap_or(dir).to_string_lossy().into_owned(),
            tiers: d.tiers.iter().map(|t| OfflineTierDto {
                level: t.level, label: t.label, summary: t.summary,
                total_bytes: d.files_up_to(t.level).map(|f| f.bytes).sum(),
                missing_bytes: d.missing(t.level, &installed).iter().map(|f| f.bytes).sum(),
            }).collect(),
            selected_level, downloaded_level, has_files: !installed.is_empty(),
            progress: runs.active.get(d.id).map(|a| a.progress.clone()),
            error: runs.errors.get(d.id).cloned(),
        }
    }).collect())
}

fn emit_changed(app: &AppHandle) {
    if let Ok(snap) = datasets(&app.state::<Arc<CloakRuntime>>(), &app.state::<OfflineData>()) {
        let _ = app.emit(EVENT_OFFLINE_DATA_CHANGED, snap);
    }
}

fn save_level(runtime: &CloakRuntime, dataset: &Dataset, level: Option<u8>) -> Result<(), AppError> {
    let updated = runtime.door_state.update_config(|cfg| match level {
        Some(lvl) => { cfg.offline_data_levels.insert(dataset.id.to_string(), lvl); }
        None => { cfg.offline_data_levels.remove(dataset.id); }
    });
    runtime.save_config_and_sync(&updated)
}

#[tauri::command]
pub async fn get_offline_data(runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>) -> Result<Vec<OfflineDatasetDto>, AppError> {
    datasets(&runtime, &data)
}

#[tauri::command]
pub async fn set_offline_data_level(
    dataset_id: String, level: u8, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    save_level(&runtime, dataset, Some(dataset.clamp(level)))?;
    datasets(&runtime, &data)
}

#[tauri::command]
pub async fn download_offline_data(
    dataset_id: String, level: u8, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    if data.runs()?.active.contains_key(dataset.id) { return datasets(&runtime, &data); }
    let level = dataset.clamp(level);
    save_level(&runtime, dataset, Some(level))?;
    let dir = folder(&runtime.data_dir, dataset.id);
    let missing = dataset.missing(level, &installed_names(&dir));
    {
        let mut runs = data.runs()?;
        runs.errors.remove(dataset.id);
        if let Some(first) = missing.first() && !runs.active.contains_key(dataset.id) {
            let progress = OfflineProgressDto {
                file_name: first.filename, completed_bytes: 0,
                total_bytes: missing.iter().map(|f| f.bytes).sum(), completed_files: 0, total_files: missing.len(),
            };
            let run = Uuid::new_v4();
            let task = tauri::async_runtime::spawn(run_download(app.clone(), dataset.id, run, dir, missing));
            runs.active.insert(dataset.id, Active { run, task, progress });
        }
    }
    datasets(&runtime, &data)
}

#[tauri::command]
pub async fn cancel_offline_data(
    dataset_id: String, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    if let Some(active) = data.runs()?.active.remove(dataset.id) { active.task.abort(); }
    datasets(&runtime, &data)
}

#[tauri::command]
pub async fn remove_offline_data(
    dataset_id: String, runtime: State<'_, Arc<CloakRuntime>>, data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    let active = { let mut runs = data.runs()?; runs.errors.remove(dataset.id); runs.active.remove(dataset.id) };
    if let Some(active) = active { active.task.abort(); let _ = active.task.await; }
    let dir = folder(&runtime.data_dir, dataset.id);
    if let Ok(canonical) = fs::canonicalize(&dir) {
        let path = canonical.to_string_lossy();
        for linked in runtime.list_rag_folders_internal()? {
            if linked.path == path { runtime.remove_rag_folder_internal(&linked.id)?; }
        }
    }
    let name = dataset.name;
    tokio::task::spawn_blocking(move || match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(AppError::Storage(format!("Couldn't delete the {name} files. Close any app using them, then try again."))),
        _ => Ok(()),
    }).await??;
    save_level(&runtime, dataset, None)?;
    datasets(&runtime, &data)
}

tauri_rt_cmd!(pub open_offline_data_folder(dataset_id: String) -> (), |rt| {
    let dir = folder(&rt.data_dir, find(&dataset_id)?.id);
    make_owner_only_dir(&dir).map_err(|e| AppError::Storage(e.to_string()))?;
    open_folder_in_os(&dir)
});

struct Reporter { app: AppHandle, id: &'static str, run: Uuid, emitted: Instant }
impl Reporter {
    fn update(&mut self, change: impl FnOnce(&mut OfflineProgressDto)) {
        if let Ok(mut runs) = self.app.state::<OfflineData>().0.lock()
            && let Some(active) = runs.active.get_mut(self.id) && active.run == self.run
        { change(&mut active.progress); }
        if self.emitted.elapsed() >= EMIT_EVERY { self.emitted = Instant::now(); emit_changed(&self.app); }
    }
}

async fn run_download(app: AppHandle, id: &'static str, run: Uuid, dir: PathBuf, missing: Vec<&'static DataFile>) {
    let mut reporter = Reporter { app: app.clone(), id, run, emitted: Instant::now() };
    let result = download_all(&mut reporter, &dir, &missing).await;
    if let Ok(mut runs) = app.state::<OfflineData>().0.lock() && runs.active.get(id).is_some_and(|a| a.run == run) {
        runs.active.remove(id);
        if let Err(msg) = result { runs.errors.insert(id, msg); }
    }
    emit_changed(&app);
}

async fn download_all(reporter: &mut Reporter, dir: &Path, missing: &[&'static DataFile]) -> Result<(), String> {
    make_owner_only_dir(dir).map_err(|e| save_error(e, "this dataset"))?;
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).read_timeout(Duration::from_secs(60))
        .user_agent("curl/8.7.1").build().map_err(|e| e.to_string())?;
    let (total, mut finished) = (missing.iter().map(|f| f.bytes).sum::<u64>(), 0u64);
    for (index, file) in missing.iter().enumerate() {
        reporter.update(|p| { p.file_name = file.filename; p.completed_bytes = finished; p.completed_files = index; });
        let dest = dir.join(file.filename);
        fetch(&client, file, &dest, |rx| reporter.update(|p| p.completed_bytes = (finished + rx).min(total))).await?;
        if file.extract_tar_gz {
            let (archive, into) = (dest.clone(), dir.to_path_buf());
            tokio::task::spawn_blocking(move || { extract_tar_gz(&archive, &into)?; let _ = fs::remove_file(&archive); Ok::<_, String>(()) })
                .await.map_err(|e| e.to_string())??;
        }
        finished += file.bytes;
    }
    Ok(())
}

fn save_error(e: io::Error, what: &str) -> String {
    session_log::note("offline-data", format!("Saving {what} failed: {e}"));
    if e.kind() == io::ErrorKind::StorageFull { format!("Not enough space on this PC for {what}.") }
    else { format!("Couldn't save {what} on this PC.") }
}

fn interrupted(e: reqwest::Error) -> String {
    session_log::note("offline-data", format!("Download stopped: {e}"));
    "The download was interrupted. Click Download again to continue.".to_string()
}

async fn fetch(client: &reqwest::Client, file: &DataFile, destination: &Path, mut on_bytes: impl FnMut(u64)) -> Result<(), String> {
    let part = destination.with_file_name(format!("{}.part", file.filename));
    let val_path = destination.with_file_name(format!("{}.part.etag", file.filename));
    let validator = fs::read_to_string(&val_path).map(|v| v.trim().to_string()).unwrap_or_default();
    let existing = if validator.is_empty() { 0 } else { fs::metadata(&part).map_or(0, |m| m.len()) };
    let mut req = client.get(file.url);
    if existing > 0 { req = req.header(RANGE, format!("bytes={existing}-")).header(IF_RANGE, &validator); }
    let mut resp = req.send().await.map_err(interrupted)?;
    let status = resp.status().as_u16();
    if status == 416 && existing > 0 {
        let _ = fs::remove_file(&part); let _ = fs::remove_file(&val_path);
        return Err("Partial file out of range. Click Download again to retry cleanly.".to_string());
    }
    if status != 200 && status != 206 { return Err(format!("Download failed (HTTP {status}).")); }
    let resuming = status == 206 && existing > 0 && part.exists();
    if resuming {
        let range = resp.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or_default().trim().to_ascii_lowercase();
        if !range.starts_with(&format!("bytes {existing}-")) {
            let _ = fs::remove_file(&part); let _ = fs::remove_file(&val_path);
            return Err("Server returned an unexpected byte range. Click Download again to restart cleanly.".to_string());
        }
    }
    let mut out = if resuming { OpenOptions::new().append(true).open(&part) }
        else { File::create(&part).and_then(|f| set_owner_only_file_permissions(&part).map(|()| f)) }
        .map_err(|e| save_error(e, file.filename))?;
    if !resuming {
        match resp.headers().get(ETAG).or_else(|| resp.headers().get(LAST_MODIFIED)).and_then(|v| v.to_str().ok()).filter(|v| !v.trim().is_empty()) {
            Some(v) => { let _ = fs::write(&val_path, v); }
            None => { let _ = fs::remove_file(&val_path); }
        }
    }
    let (mut written, mut reported) = if resuming { on_bytes(existing); (existing, existing) } else { (0, 0) };
    while let Some(chunk) = resp.chunk().await.map_err(interrupted)? {
        out.write_all(&chunk).map_err(|e| save_error(e, file.filename))?;
        written += chunk.len() as u64;
        if written - reported >= REPORT_EVERY_BYTES { reported = written; on_bytes(written); }
    }
    drop(out);
    on_bytes(written);
    let _ = fs::remove_file(destination);
    fs::rename(&part, destination).map_err(|e| save_error(e, file.filename))?;
    let _ = fs::remove_file(&val_path);
    Ok(())
}

fn extract_tar_gz(archive: &Path, dir: &Path) -> Result<(), String> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let open = || File::open(archive).map(|f| tar::Archive::new(GzDecoder::new(f)));
    let inspect_err = |_| format!("Couldn't inspect {name}.");
    for entry in open().map_err(inspect_err)?.entries().map_err(inspect_err)? {
        let entry = entry.map_err(inspect_err)?;
        if entry.path().map_err(inspect_err)?.components().any(|c| matches!(c, Component::RootDir | Component::Prefix(_) | Component::ParentDir)) {
            return Err(format!("Refused unsafe archive path in {name}."));
        }
    }
    open().and_then(|mut a| a.unpack(dir)).map_err(|e| format!("Couldn't unpack {name}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    fn tar_gz(path: &Path, build: impl FnOnce(&mut tar::Builder<GzEncoder<File>>)) {
        let mut b = tar::Builder::new(GzEncoder::new(File::create(path).unwrap(), Compression::default()));
        build(&mut b);
        b.into_inner().unwrap().finish().unwrap();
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
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        for evil in [&b"TinfoilKit/../../outside/up.txt"[..], b"/cloak-offline-absolute.txt"] {
            tar_gz(&archive, |b| { raw_file(b, b"TinfoilKit/first.txt", b"first"); raw_file(b, evil, b"owned"); });
            assert_eq!(extract_tar_gz(&archive, &dir), Err("Refused unsafe archive path in kit.tar.gz.".to_string()));
            assert!(fs::read_dir(&dir).unwrap().next().is_none());
        }
        tar_gz(&archive, |b| {
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink); link.set_size(0); link.set_mode(0o777);
            b.append_link(&mut link, "TinfoilKit/out", &outside).unwrap();
            raw_file(b, b"TinfoilKit/out/owned.txt", b"owned");
        });
        assert!(extract_tar_gz(&archive, &dir).is_err() && fs::read_dir(&outside).unwrap().next().is_none());
    }
}
