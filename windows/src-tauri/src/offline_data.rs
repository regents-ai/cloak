//! Offline Data (plan row 62; the Mac's `OfflineDatasets.swift` and `OfflineDataManager.swift`):
//! public datasets downloaded straight from their own hosts, never through Tor, into
//! `<data dir>\offline-data\<dataset id>`, each at the scale picked on its slider. Files already
//! downloaded at a lower scale stay, and a dropped download picks up where it stopped.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloak_core::{make_owner_only_dir, set_owner_only_file_permissions};
use flate2::read::GzDecoder;
use reqwest::header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

use crate::near_traces::open_folder_in_os;
use crate::{AppError, CloakRuntime, session_log};

/// Sent with every dataset's state when a download moves on, ends or fails.
const EVENT_OFFLINE_DATA_CHANGED: &str = "cloak://offline-data-changed";
/// How often a download under way tells the window, at most.
const EMIT_EVERY: Duration = Duration::from_millis(200);
/// How many bytes arrive between progress updates, as on the Mac.
const REPORT_EVERY_BYTES: u64 = 128 * 1024;

struct Dataset {
    id: &'static str,
    name: &'static str,
    subtitle: &'static str,
    website_url: &'static str,
    source_label: &'static str,
    /// Plain text a Library collection can search.
    searchable: bool,
    tiers: &'static [Tier],
    files: &'static [DataFile],
}

struct Tier {
    level: u8,
    label: &'static str,
    summary: &'static str,
}

struct DataFile {
    filename: &'static str,
    /// The name on disk once downloaded: the folder a `.tar.gz` unpacks to, else `filename`.
    installed_name: &'static str,
    url: &'static str,
    bytes: u64,
    min_level: u8,
    extract_tar_gz: bool,
}

const fn file(filename: &'static str, url: &'static str, bytes: u64, min_level: u8) -> DataFile {
    DataFile {
        filename,
        installed_name: filename,
        url,
        bytes,
        min_level,
        extract_tar_gz: false,
    }
}

/// The Mac's `OfflineDataset.all`, with the same addresses, sizes and scales.
#[rustfmt::skip]
static DATASETS: [Dataset; 4] = [
    Dataset {
        id: "tinfoilkit",
        name: "Tinfoil Kit",
        subtitle: "Open-source offline library with Wikipedia, medical and repair guides, offline maps, and local AI in one portable folder (v1.0.0 launcher & setup kit).",
        website_url: "https://github.com/tudor-city-ventures/tinfoil-kit",
        source_label: "GitHub",
        searchable: false,
        tiers: &[Tier {
            level: 1,
            label: "Kit v1.0.0",
            summary: "TinfoilKit.tar.gz unpacked with SETUP & Open launchers",
        }],
        files: &[DataFile {
            filename: "TinfoilKit.tar.gz",
            installed_name: "TinfoilKit",
            url: "https://github.com/tudor-city-ventures/tinfoil-kit/releases/download/v1.0.0/TinfoilKit.tar.gz",
            bytes: 12_213_157,
            min_level: 1,
            extract_tar_gz: true,
        }],
    },
    Dataset {
        id: "kiwix",
        name: "Kiwix Library",
        subtitle: "Modular offline ZIM archives (WikiMed, Stack Exchange, iFixit, Wikipedia) readable with the open-source Kiwix app.",
        website_url: "https://library.kiwix.org",
        source_label: "Kiwix",
        searchable: false,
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
        id: "devdocs",
        name: "DevDocs",
        subtitle: "Offline developer & API documentation JSON bundles (CLI, Web, Python, SQL, Systems). Searchable on this PC in Library.",
        website_url: "https://devdocs.io",
        source_label: "GitHub",
        searchable: true,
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
        id: "courtlistener",
        name: "CourtListener Bulk Data",
        subtitle: "Free Law Project public-domain U.S. courts, judges, citation graphs, and case law opinions (compressed CSV).",
        website_url: "https://www.courtlistener.com/help/api/bulk/",
        source_label: "Docs",
        searchable: false,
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
    fn min_level(&self) -> u8 {
        self.tiers[0].level
    }

    fn max_level(&self) -> u8 {
        self.tiers[self.tiers.len() - 1].level
    }

    fn clamp(&self, level: u8) -> u8 {
        level.clamp(self.min_level(), self.max_level())
    }

    fn files_up_to(&self, level: u8) -> impl Iterator<Item = &'static DataFile> {
        self.files.iter().filter(move |f| f.min_level <= level)
    }

    fn missing(&self, level: u8, installed: &BTreeSet<String>) -> Vec<&'static DataFile> {
        self.files_up_to(level)
            .filter(|f| !installed.contains(f.installed_name))
            .collect()
    }

    /// The highest scale whose files, and every lower scale's, are all on disk; 0 for none.
    fn complete_level(&self, installed: &BTreeSet<String>) -> u8 {
        self.tiers
            .iter()
            .take_while(|t| self.missing(t.level, installed).is_empty())
            .last()
            .map_or(0, |t| t.level)
    }
}

fn find(id: &str) -> Result<&'static Dataset, AppError> {
    DATASETS
        .iter()
        .find(|d| d.id == id)
        .ok_or_else(|| AppError::NotFound(format!("No offline dataset {id}.")))
}

fn folder(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("offline-data").join(id)
}

/// The finished files and folders in a dataset's folder: not `.part` files or hidden ones.
fn installed_names(dir: &Path) -> BTreeSet<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return BTreeSet::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| !name.ends_with(".part") && !name.starts_with('.'))
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineDatasetDto {
    id: &'static str,
    name: &'static str,
    subtitle: &'static str,
    website_url: &'static str,
    source_label: &'static str,
    searchable: bool,
    /// The dataset's folder, written as the Library writes the folders it searches.
    folder: String,
    tiers: Vec<OfflineTierDto>,
    selected_level: u8,
    downloaded_level: u8,
    has_files: bool,
    progress: Option<OfflineProgressDto>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineTierDto {
    level: u8,
    label: &'static str,
    summary: &'static str,
    total_bytes: u64,
    missing_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineProgressDto {
    file_name: &'static str,
    completed_bytes: u64,
    total_bytes: u64,
    completed_files: usize,
    total_files: usize,
}

struct Active {
    run: Uuid,
    task: JoinHandle<()>,
    progress: OfflineProgressDto,
}

#[derive(Default)]
struct Runs {
    active: HashMap<&'static str, Active>,
    errors: HashMap<&'static str, String>,
}

/// Downloads under way and the last failure, by dataset id.
#[derive(Default)]
pub struct OfflineData(Mutex<Runs>);

impl OfflineData {
    fn runs(&self) -> Result<std::sync::MutexGuard<'_, Runs>, AppError> {
        self.0.lock().map_err(|_| AppError::StateLock)
    }
}

fn datasets(
    runtime: &CloakRuntime,
    data: &OfflineData,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let cfg = runtime.door_state.config();
    let disk: Vec<(PathBuf, BTreeSet<String>)> = DATASETS
        .iter()
        .map(|d| {
            let dir = folder(&runtime.data_dir, d.id);
            let installed = installed_names(&dir);
            (dir, installed)
        })
        .collect();
    let runs = data.runs()?;
    Ok(DATASETS
        .iter()
        .zip(disk)
        .map(|(d, (dir, installed))| {
            let downloaded_level = d.complete_level(&installed);
            let selected_level = cfg
                .offline_data_levels
                .get(d.id)
                .copied()
                .filter(|level| (d.min_level()..=d.max_level()).contains(level))
                .unwrap_or_else(|| downloaded_level.max(d.min_level()));
            OfflineDatasetDto {
                id: d.id,
                name: d.name,
                subtitle: d.subtitle,
                website_url: d.website_url,
                source_label: d.source_label,
                searchable: d.searchable,
                folder: fs::canonicalize(&dir)
                    .unwrap_or(dir)
                    .to_string_lossy()
                    .into_owned(),
                tiers: d
                    .tiers
                    .iter()
                    .map(|t| OfflineTierDto {
                        level: t.level,
                        label: t.label,
                        summary: t.summary,
                        total_bytes: d.files_up_to(t.level).map(|f| f.bytes).sum(),
                        missing_bytes: d.missing(t.level, &installed).iter().map(|f| f.bytes).sum(),
                    })
                    .collect(),
                selected_level,
                downloaded_level,
                has_files: !installed.is_empty(),
                progress: runs.active.get(d.id).map(|a| a.progress.clone()),
                error: runs.errors.get(d.id).cloned(),
            }
        })
        .collect())
}

fn emit_changed(app: &AppHandle) {
    let runtime = app.state::<Arc<CloakRuntime>>();
    let data = app.state::<OfflineData>();
    if let Ok(snapshot) = datasets(&runtime, &data) {
        let _ = app.emit(EVENT_OFFLINE_DATA_CHANGED, snapshot);
    }
}

fn save_level(
    runtime: &CloakRuntime,
    dataset: &Dataset,
    level: Option<u8>,
) -> Result<(), AppError> {
    let updated = runtime.door_state.update_config(|cfg| match level {
        Some(level) => {
            cfg.offline_data_levels
                .insert(dataset.id.to_string(), level);
        }
        None => {
            cfg.offline_data_levels.remove(dataset.id);
        }
    });
    runtime.save_config_and_sync(&updated)
}

/// Every dataset: its scales and sizes, what is on this PC, and any download under way.
#[tauri::command]
pub async fn get_offline_data(
    runtime: State<'_, Arc<CloakRuntime>>,
    data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    datasets(&runtime, &data)
}

/// Remembers the scale picked on a dataset's slider.
#[tauri::command]
pub async fn set_offline_data_level(
    dataset_id: String,
    level: u8,
    runtime: State<'_, Arc<CloakRuntime>>,
    data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    save_level(&runtime, dataset, Some(dataset.clamp(level)))?;
    datasets(&runtime, &data)
}

/// Starts downloading what a dataset is missing up to `level`, keeping what is already here.
/// Does nothing while that dataset is already downloading.
#[tauri::command]
pub async fn download_offline_data(
    dataset_id: String,
    level: u8,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    if data.runs()?.active.contains_key(dataset.id) {
        return datasets(&runtime, &data);
    }
    let level = dataset.clamp(level);
    save_level(&runtime, dataset, Some(level))?;
    let dir = folder(&runtime.data_dir, dataset.id);
    let missing = dataset.missing(level, &installed_names(&dir));
    {
        let mut runs = data.runs()?;
        runs.errors.remove(dataset.id);
        if let Some(first) = missing.first()
            && !runs.active.contains_key(dataset.id)
        {
            let progress = OfflineProgressDto {
                file_name: first.filename,
                completed_bytes: 0,
                total_bytes: missing.iter().map(|f| f.bytes).sum(),
                completed_files: 0,
                total_files: missing.len(),
            };
            let run = Uuid::new_v4();
            // The lock is held until the run is listed, so it can always find itself when it ends.
            let task = tauri::async_runtime::spawn(run_download(
                app.clone(),
                dataset.id,
                run,
                dir,
                missing,
            ));
            runs.active.insert(
                dataset.id,
                Active {
                    run,
                    task,
                    progress,
                },
            );
        }
    }
    datasets(&runtime, &data)
}

/// Stops a dataset's download at once. Finished files and the partial file stay, so Download
/// picks up where it stopped.
#[tauri::command]
pub async fn cancel_offline_data(
    dataset_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
    data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    if let Some(active) = data.runs()?.active.remove(dataset.id) {
        active.task.abort();
    }
    datasets(&runtime, &data)
}

/// Stops a dataset's download, takes its folder out of the Library and deletes that folder.
#[tauri::command]
pub async fn remove_offline_data(
    dataset_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
    data: State<'_, OfflineData>,
) -> Result<Vec<OfflineDatasetDto>, AppError> {
    let dataset = find(&dataset_id)?;
    let active = {
        let mut runs = data.runs()?;
        runs.errors.remove(dataset.id);
        runs.active.remove(dataset.id)
    };
    if let Some(active) = active {
        active.task.abort();
        let _ = active.task.await;
    }
    let dir = folder(&runtime.data_dir, dataset.id);
    if let Ok(canonical) = fs::canonicalize(&dir) {
        let path = canonical.to_string_lossy();
        for linked in runtime.list_rag_folders_internal()? {
            if linked.path == path {
                runtime.remove_rag_folder_internal(&linked.id)?;
            }
        }
    }
    let name = dataset.name;
    tokio::task::spawn_blocking(move || match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(AppError::Storage(format!(
            "Couldn't delete the {name} files: {e}"
        ))),
        _ => Ok(()),
    })
    .await
    .map_err(|e| AppError::Runtime(e.to_string()))??;
    save_level(&runtime, dataset, None)?;
    datasets(&runtime, &data)
}

/// Opens a dataset's folder in File Explorer, making it first if need be.
#[tauri::command]
pub async fn open_offline_data_folder(
    dataset_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let dir = folder(&runtime.data_dir, find(&dataset_id)?.id);
    make_owner_only_dir(&dir).map_err(|e| AppError::Storage(e.to_string()))?;
    open_folder_in_os(&dir)
}

/// Keeps a run's progress current and tells the window, at most every `EMIT_EVERY`.
struct Reporter {
    app: AppHandle,
    id: &'static str,
    run: Uuid,
    emitted: Instant,
}

impl Reporter {
    fn update(&mut self, change: impl FnOnce(&mut OfflineProgressDto)) {
        let data = self.app.state::<OfflineData>();
        if let Ok(mut runs) = data.0.lock()
            && let Some(active) = runs.active.get_mut(self.id)
            && active.run == self.run
        {
            change(&mut active.progress);
        }
        if self.emitted.elapsed() >= EMIT_EVERY {
            self.emitted = Instant::now();
            emit_changed(&self.app);
        }
    }
}

async fn run_download(
    app: AppHandle,
    id: &'static str,
    run: Uuid,
    dir: PathBuf,
    missing: Vec<&'static DataFile>,
) {
    let mut reporter = Reporter {
        app: app.clone(),
        id,
        run,
        emitted: Instant::now(),
    };
    let result = download_all(&mut reporter, &dir, &missing).await;
    if let Ok(mut runs) = app.state::<OfflineData>().0.lock()
        && runs.active.get(id).is_some_and(|a| a.run == run)
    {
        runs.active.remove(id);
        if let Err(message) = result {
            runs.errors.insert(id, message);
        }
    }
    emit_changed(&app);
}

async fn download_all(
    reporter: &mut Reporter,
    dir: &Path,
    missing: &[&'static DataFile],
) -> Result<(), String> {
    make_owner_only_dir(dir).map_err(|e| save_error(e, "this dataset"))?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .user_agent("curl/8.7.1")
        .build()
        .map_err(|e| e.to_string())?;
    let total: u64 = missing.iter().map(|f| f.bytes).sum();
    let mut finished = 0;
    for (index, file) in missing.iter().enumerate() {
        reporter.update(|p| {
            p.file_name = file.filename;
            p.completed_bytes = finished;
            p.completed_files = index;
        });
        let destination = dir.join(file.filename);
        fetch(&client, file, &destination, |received| {
            reporter.update(|p| p.completed_bytes = (finished + received).min(total));
        })
        .await?;
        if file.extract_tar_gz {
            let archive = destination.clone();
            let into = dir.to_path_buf();
            tokio::task::spawn_blocking(move || {
                extract_tar_gz(&archive, &into)?;
                let _ = fs::remove_file(&archive);
                Ok::<_, String>(())
            })
            .await
            .map_err(|e| e.to_string())??;
        }
        finished += file.bytes;
    }
    Ok(())
}

fn save_error(e: io::Error, what: &str) -> String {
    session_log::note("offline-data", format!("Saving {what} failed: {e}"));
    if e.kind() == io::ErrorKind::StorageFull {
        format!("Not enough space on this PC for {what}.")
    } else {
        format!("Couldn't save {what} on this PC.")
    }
}

fn interrupted(e: reqwest::Error) -> String {
    session_log::note("offline-data", format!("Download stopped: {e}"));
    "The download was interrupted. Click Download again to continue.".to_string()
}

/// Streams one file into `<destination>.part` and moves it into place when it is complete
/// (the Mac's `downloadFile`). A partial file resumes only while the server still has the same
/// file, checked with the ETag or Last-Modified saved beside it in `<destination>.part.etag`.
async fn fetch(
    client: &reqwest::Client,
    file: &DataFile,
    destination: &Path,
    mut on_bytes: impl FnMut(u64),
) -> Result<(), String> {
    let part = destination.with_file_name(format!("{}.part", file.filename));
    let validator_path = destination.with_file_name(format!("{}.part.etag", file.filename));
    let on_disk = fs::metadata(&part).map_or(0, |m| m.len());
    let validator = fs::read_to_string(&validator_path)
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let mut request = client.get(file.url);
    let existing = if validator.is_empty() { 0 } else { on_disk };
    if existing > 0 {
        request = request
            .header(RANGE, format!("bytes={existing}-"))
            .header(IF_RANGE, &validator);
    }
    let mut response = request.send().await.map_err(interrupted)?;
    let status = response.status().as_u16();
    if status == 416 && existing > 0 {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(&validator_path);
        return Err(
            "Partial file out of range. Click Download again to retry cleanly.".to_string(),
        );
    }
    if status != 200 && status != 206 {
        return Err(format!("Download failed (HTTP {status})."));
    }
    let resuming = status == 206 && existing > 0 && part.exists();
    if resuming {
        let range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if !range.starts_with(&format!("bytes {existing}-")) {
            let _ = fs::remove_file(&part);
            let _ = fs::remove_file(&validator_path);
            return Err(
                "Server returned an unexpected byte range. Click Download again to restart cleanly."
                    .to_string(),
            );
        }
    }
    let mut out = if resuming {
        OpenOptions::new().append(true).open(&part)
    } else {
        File::create(&part).and_then(|f| set_owner_only_file_permissions(&part).map(|()| f))
    }
    .map_err(|e| save_error(e, file.filename))?;
    if !resuming {
        let headers = response.headers();
        match headers
            .get(ETAG)
            .or_else(|| headers.get(LAST_MODIFIED))
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.trim().is_empty())
        {
            Some(v) => {
                let _ = fs::write(&validator_path, v);
            }
            None => {
                let _ = fs::remove_file(&validator_path);
            }
        }
    }

    let mut written = if resuming { existing } else { 0 };
    let mut reported = written;
    if resuming {
        on_bytes(written);
    }
    while let Some(chunk) = response.chunk().await.map_err(interrupted)? {
        out.write_all(&chunk)
            .map_err(|e| save_error(e, file.filename))?;
        written += chunk.len() as u64;
        if written - reported >= REPORT_EVERY_BYTES {
            reported = written;
            on_bytes(written);
        }
    }
    drop(out);
    on_bytes(written);
    let _ = fs::remove_file(destination);
    fs::rename(&part, destination).map_err(|e| save_error(e, file.filename))?;
    let _ = fs::remove_file(&validator_path);
    Ok(())
}

/// Unpacks a `.tar.gz` into `dir` (the Mac's `extractTarGz`). The whole archive is refused when
/// any entry names an absolute path or steps up with `..`, and unpacking never writes through a
/// link that leads outside `dir`.
fn extract_tar_gz(archive: &Path, dir: &Path) -> Result<(), String> {
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let open = || File::open(archive).map(|f| tar::Archive::new(GzDecoder::new(f)));
    let inspect_error = |_| format!("Couldn't inspect {name}.");
    let mut listing = open().map_err(inspect_error)?;
    for entry in listing.entries().map_err(inspect_error)? {
        let entry = entry.map_err(inspect_error)?;
        let path = entry.path().map_err(inspect_error)?;
        if path.components().any(|c| {
            matches!(
                c,
                Component::RootDir | Component::Prefix(_) | Component::ParentDir
            )
        }) {
            return Err(format!("Refused unsafe archive path in {name}."));
        }
    }
    open()
        .and_then(|mut archive| archive.unpack(dir))
        .map_err(|e| format!("Couldn't unpack {name}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn tar_gz(path: &Path, build: impl FnOnce(&mut tar::Builder<GzEncoder<File>>)) {
        let mut builder = tar::Builder::new(GzEncoder::new(
            File::create(path).unwrap(),
            Compression::default(),
        ));
        build(&mut builder);
        builder.into_inner().unwrap().finish().unwrap();
    }

    /// A file entry named exactly `name`: the archive builder itself refuses `..` and absolute names.
    fn raw_file(builder: &mut tar::Builder<GzEncoder<File>>, name: &[u8], data: &[u8]) {
        let mut header = tar::Header::new_gnu();
        header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder.append(&header, data).unwrap();
    }

    #[test]
    fn unpacking_never_writes_outside_the_dataset_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("tinfoilkit");
        let outside = root.path().join("outside");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let archive = root.path().join("kit.tar.gz");

        // An entry that steps up with `..` or names an absolute path refuses the whole archive,
        // so not even the entries before it are unpacked.
        for evil in [
            &b"TinfoilKit/../../outside/up.txt"[..],
            b"/cloak-offline-absolute.txt",
        ] {
            tar_gz(&archive, |b| {
                raw_file(b, b"TinfoilKit/first.txt", b"first");
                raw_file(b, evil, b"owned");
            });
            assert_eq!(
                extract_tar_gz(&archive, &dir),
                Err("Refused unsafe archive path in kit.tar.gz.".to_string())
            );
            assert!(fs::read_dir(&dir).unwrap().next().is_none());
        }

        // A link that leads out of the folder is never written through.
        tar_gz(&archive, |b| {
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o777);
            b.append_link(&mut link, "TinfoilKit/out", &outside)
                .unwrap();
            raw_file(b, b"TinfoilKit/out/owned.txt", b"owned");
        });
        assert!(extract_tar_gz(&archive, &dir).is_err());
        assert!(fs::read_dir(&outside).unwrap().next().is_none());
    }
}
