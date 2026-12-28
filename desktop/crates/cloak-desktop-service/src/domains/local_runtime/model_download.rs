//! Real SHA-256 verified local model downloader bridging `cloak_core::models` onto `RuntimeBridge`.

use crate::runtime_bridge::RuntimeBridge;
use cloak_core::check_provisioning_allowed;
use cloak_core::models::{
    AdapterSpec, CatalogCategory, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL,
    DeleteModelOutcome, InstalledModelStatus, ModelDownloadPhase, ModelDownloadProgress,
    ModelError, ModelRole, PARALLEL_DOWNLOAD_THRESHOLD_BYTES, VerifiedInstallReceipt,
    delete_model_preserving_shared_sidecars, download_files_verified_with_cancel,
    find_curated_model, inspect_model_on_disk, is_safe_model_id, load_curated_catalog,
    local_weight_search_roots, scan_all_installed_models,
};
use cloak_core::security_profile::SecurityProfile;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn has_disk_presence(s: &InstalledModelStatus) -> bool {
    s.installed || s.has_partials || s.installed_bytes > 0
}

pub fn resolve_downloadable_model_spec(model_id: &str) -> Option<CatalogModelSpec> {
    let spec = find_curated_model(model_id, None).ok()?;
    validate_manifest(&spec).ok()?;
    Some(spec)
}

/// Strictly side-effect-free read-only scan of an isolated `models_dir`.
pub fn scan_local_models_dir_readonly(models_dir: &Path) -> BTreeMap<String, InstalledModelStatus> {
    if !models_dir.is_dir() {
        return BTreeMap::new();
    }
    let mut out = BTreeMap::new();
    for status in scan_all_installed_models(models_dir, None).unwrap_or_default() {
        if let Some(u) = status.unfiltered.as_ref()
            && (u.installed || u.downloaded_bytes > 0)
            && !out.contains_key(&u.spec.id)
        {
            let st = inspect_model_on_disk(models_dir, adapter_catalog_spec(&u.spec, &u.spec.id));
            if has_disk_presence(&st) {
                out.insert(st.spec.id.clone(), st);
            }
        }
        if has_disk_presence(&status) {
            out.insert(status.spec.id.clone(), status);
        }
    }
    out
}

pub fn adapter_catalog_spec(
    adapter: &AdapterSpec,
    display_name: impl Into<String>,
) -> CatalogModelSpec {
    CatalogModelSpec {
        id: adapter.id.clone(),
        manifest_name: adapter.id.clone(),
        display_name: display_name.into(),
        role: ModelRole::MoreModels,
        role_title: "Unfiltered LoRA Adapter".into(),
        catalog_category: CatalogCategory::UncensoredAbliterated,
        summary: format!("Pinned Unfiltered LoRA adapter ({})", adapter.file.path),
        repo: adapter.repo.clone(),
        revision: adapter.file.source_revision.clone(),
        license: "apache-2.0".into(),
        declared_license: Some("apache-2.0".into()),
        engine: "llama.cpp".into(),
        is_gguf: true,
        has_mmproj: false,
        total_bytes: adapter.file.size,
        memory_gib: 0.1,
        context_tokens: 0,
        files: vec![adapter.file.clone()],
        unfiltered_lora: None,
        min_engine_build: None,
        drafters: Vec::new(),
    }
}

#[derive(Debug, Clone)]
pub struct PinnedUnfilteredLoraRow {
    pub adapter: AdapterSpec,
    pub display_name: String,
    pub model_labels: Vec<String>,
}

pub fn pinned_unfiltered_lora_rows() -> &'static [PinnedUnfilteredLoraRow] {
    static ROWS: std::sync::OnceLock<Vec<PinnedUnfilteredLoraRow>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| {
        let mut by_id: BTreeMap<String, PinnedUnfilteredLoraRow> = BTreeMap::new();
        for spec in load_curated_catalog(None).unwrap_or_default() {
            let Some(adapter) = spec.unfiltered_lora else {
                continue;
            };
            let entry = by_id.entry(adapter.id.clone()).or_insert_with(|| {
                let display_name = match adapter.id.as_str() {
                    "muse-glimmer-1.5-uncensored-lora" => {
                        "Muse Glimmer 1.5 Unfiltered LoRA (Rank-1)"
                    }
                    "inkling-mini-uncensored-lora" => "Inkling 2 Mini Unfiltered LoRA",
                    other => other,
                }
                .to_owned();
                PinnedUnfilteredLoraRow {
                    adapter,
                    display_name,
                    model_labels: Vec::new(),
                }
            });
            if !entry.model_labels.contains(&spec.display_name) {
                entry.model_labels.push(spec.display_name);
            }
        }
        by_id.into_values().collect()
    })
}

pub fn delete_curated_model_on_disk(
    models_dir: &Path,
    model_id: &str,
) -> Result<DeleteModelOutcome, ModelError> {
    let catalog = load_curated_catalog(None).unwrap_or_default();
    delete_model_preserving_shared_sidecars(models_dir, model_id, &catalog)
}

#[derive(Debug, Clone)]
pub struct ModelDownloadRequest {
    pub catalog_key: String,
    pub display_name: String,
    pub spec: CatalogModelSpec,
    pub models_dir: PathBuf,
    pub base_url: String,
    pub reuse_roots: Vec<PathBuf>,
    pub parallel_threshold: u64,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
}

impl ModelDownloadRequest {
    pub fn for_curated_spec(
        catalog_key: impl Into<String>,
        display_name: impl Into<String>,
        spec: CatalogModelSpec,
        models_dir: PathBuf,
        security_profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Self {
        let reuse_roots = local_weight_search_roots(&models_dir);
        Self {
            catalog_key: catalog_key.into(),
            display_name: display_name.into(),
            spec,
            models_dir,
            base_url: DEFAULT_HUGGINGFACE_BASE_URL.to_owned(),
            reuse_roots,
            parallel_threshold: PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
            security_profile,
            offline_session_enforced,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDownloadStartError {
    PolicyBlocked(String),
    InvalidManifest(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelDownloadFailureKind {
    Download,
    ChecksumMismatch,
    ModifiedModel,
    ProfileBlocked,
    Manifest,
    NotFound,
    UnsafePath,
    Io,
}

#[derive(Debug, Clone)]
pub enum ModelDownloadOutcome {
    Completed {
        receipt: VerifiedInstallReceipt,
        status: InstalledModelStatus,
    },
    Cancelled {
        status: InstalledModelStatus,
    },
    Failed {
        kind: ModelDownloadFailureKind,
        message: String,
        detail: String,
        status: InstalledModelStatus,
    },
}

pub fn classify_download_outcome(
    res: Result<VerifiedInstallReceipt, ModelError>,
    status: InstalledModelStatus,
) -> ModelDownloadOutcome {
    use ModelDownloadFailureKind as K;
    let err = match res {
        Ok(receipt) => return ModelDownloadOutcome::Completed { receipt, status },
        Err(ModelError::Cancelled) => return ModelDownloadOutcome::Cancelled { status },
        Err(err) => err,
    };
    let kind = match &err {
        ModelError::Download { .. } => K::Download,
        ModelError::ChecksumMismatch { .. } => K::ChecksumMismatch,
        ModelError::ModifiedModel(_) => K::ModifiedModel,
        ModelError::ProfileBlocked(_) => K::ProfileBlocked,
        ModelError::Manifest(_) => K::Manifest,
        ModelError::NotFound(_) => K::NotFound,
        ModelError::UnsafePath(_) => K::UnsafePath,
        ModelError::Io(_) | ModelError::Cancelled => K::Io,
    };
    // Keep transport details (including temporary download URLs) out of the notice and log.
    let message = match &err {
        ModelError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
            "The drive is full. Free up space and try again.".into()
        }
        ModelError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            "Check that Cloak can read and write the models folder.".into()
        }
        ModelError::Io(_) => {
            "Cloak couldn’t read or save the model. Check the models folder.".into()
        }
        ModelError::Download { detail, .. } => {
            // Direct downloads report HTTP status first. Range requests report the received
            // status after the expected one.
            let status_code = detail
                .strip_prefix("HTTP ")
                .or_else(|| {
                    detail
                        .strip_prefix("expected HTTP ")?
                        .rsplit_once(", got ")
                        .map(|(_, code)| code)
                })
                .and_then(|s| s.split_whitespace().next());
            match status_code {
                Some("401" | "403") => {
                    "The host denied access. Choose another model or import a local copy."
                }
                Some("404" | "410") => {
                    "The model file is unavailable. Choose another model or import a local copy."
                }
                Some("429" | "503") => "The download host is busy. Try again shortly.",
                _ if status.can_resume() => "The download stopped. Resume it in Local Models.",
                _ => "The download stopped. Try again.",
            }
            .into()
        }
        _ => err.to_string(),
    };
    ModelDownloadOutcome::Failed {
        kind,
        message,
        detail: format!("{err:?}"),
        status,
    }
}

#[derive(Debug, Clone)]
pub enum ModelDownloadEvent {
    Progress(ModelDownloadProgress),
    Finished(Box<ModelDownloadOutcome>),
}

#[derive(Debug, Clone)]
pub struct ActiveDownloadView {
    pub catalog_key: String,
    pub spec_id: String,
    pub manifest_name: String,
    pub total_bytes: u64,
    pub total_files: usize,
    pub cancelling: bool,
    pub last_progress: Option<ModelDownloadProgress>,
    pub waiting_for_server: bool,
}

impl ActiveDownloadView {
    pub fn matches_model(&self, id: &str, pinned: Option<&str>) -> bool {
        [&self.catalog_key, &self.spec_id, &self.manifest_name]
            .iter()
            .any(|s| s.as_str() == id)
            || pinned == Some(self.spec_id.as_str())
    }

    pub fn progress_percent(&self) -> Option<u64> {
        let p = self.last_progress.as_ref()?;
        let total = p.overall_total_bytes.max(p.overall_bytes_downloaded).max(1);
        Some((u128::from(p.overall_bytes_downloaded) * 100 / u128::from(total)) as u64)
    }
}

/// Owning handle to an in-flight download task; Drop cooperatively cancels and aborts Tokio.
pub struct ActiveModelDownload {
    pub generation: u64,
    pub catalog_key: String,
    pub spec: CatalogModelSpec,
    pub display_name: String,
    pub models_dir: PathBuf,
    pub total_bytes: u64,
    pub total_files: usize,
    pub cancelling: bool,
    pub last_progress: Option<ModelDownloadProgress>,
    changed_at: Instant,
    waiting_for_server: bool,
    cancel: Arc<AtomicBool>,
    abort: Option<Box<dyn FnOnce() + Send>>,
}

fn is_active_network_transfer(prog: &ModelDownloadProgress) -> bool {
    prog.phase == ModelDownloadPhase::Downloading
        && (prog.overall_total_bytes == 0
            || prog.overall_bytes_downloaded < prog.overall_total_bytes)
        && (prog.file_total_bytes == 0 || prog.file_bytes_downloaded < prog.file_total_bytes)
}

impl ActiveModelDownload {
    /// The existing progress poll also runs while the network is silent.
    pub fn update_progress(
        &mut self,
        next: Option<ModelDownloadProgress>,
    ) -> Option<(&ModelDownloadProgress, bool)> {
        if self.cancelling {
            return None;
        }
        if next.is_some() && self.last_progress != next {
            self.last_progress = next;
            self.changed_at = Instant::now();
            self.waiting_for_server = false;
        } else if !self.waiting_for_server
            && self.changed_at.elapsed() >= Duration::from_secs(5)
            && self
                .last_progress
                .as_ref()
                .is_some_and(is_active_network_transfer)
        {
            self.waiting_for_server = true;
        } else {
            return None;
        }
        Some((self.last_progress.as_ref()?, self.waiting_for_server))
    }

    pub fn matches_model(&self, id: &str, pinned: Option<&str>) -> bool {
        [&self.catalog_key, &self.spec.id, &self.spec.manifest_name]
            .iter()
            .any(|s| s.as_str() == id)
            || pinned == Some(self.spec.id.as_str())
    }

    pub fn view(&self) -> ActiveDownloadView {
        ActiveDownloadView {
            catalog_key: self.catalog_key.clone(),
            spec_id: self.spec.id.clone(),
            manifest_name: self.spec.manifest_name.clone(),
            total_bytes: self.total_bytes,
            total_files: self.total_files,
            cancelling: self.cancelling,
            last_progress: self.last_progress.clone(),
            waiting_for_server: !self.cancelling && self.waiting_for_server,
        }
    }

    pub fn request_cancel(&mut self) {
        self.cancelling = true;
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn cancel_and_abort(&mut self) {
        self.request_cancel();
        if let Some(abort_fn) = self.abort.take() {
            abort_fn();
        }
    }

    pub fn mark_finished(&mut self) {
        self.abort = None;
    }
}

impl Drop for ActiveModelDownload {
    fn drop(&mut self) {
        self.cancel_and_abort();
    }
}

pub fn validate_model_download_request(
    req: &ModelDownloadRequest,
) -> Result<(), ModelDownloadStartError> {
    check_provisioning_allowed(
        req.security_profile,
        req.offline_session_enforced,
        "Model download",
    )
    .map_err(ModelDownloadStartError::PolicyBlocked)?;
    validate_manifest(&req.spec)
}

fn validate_manifest(spec: &CatalogModelSpec) -> Result<(), ModelDownloadStartError> {
    let id = &spec.id;
    if !is_safe_model_id(id) {
        return Err(ModelDownloadStartError::InvalidManifest(format!(
            "Refused unsafe model identifier '{id}'."
        )));
    }
    if spec.files.is_empty() {
        return Err(ModelDownloadStartError::InvalidManifest(format!(
            "Model '{id}' has no pinned SHA-256 files in manifest."
        )));
    }
    Ok(())
}

/// Validates policy and manifest before spawning a SHA-256 verified download on `bridge`.
pub fn spawn_model_download(
    bridge: &RuntimeBridge,
    generation: u64,
    req: ModelDownloadRequest,
) -> Result<
    (
        ActiveModelDownload,
        smol::channel::Receiver<ModelDownloadEvent>,
    ),
    ModelDownloadStartError,
> {
    validate_model_download_request(&req)?;
    let total_files = req.spec.files.len();
    let total_bytes: u64 = req.spec.files.iter().map(|f| f.size).sum();
    let cancel = Arc::new(AtomicBool::new(false));
    // Keep the most recent byte count, including the last chunk before a stall.
    let (tx, rx) = smol::channel::bounded::<ModelDownloadEvent>(1);
    let (cancel_bg, spec, models_dir) = (
        Arc::clone(&cancel),
        req.spec.clone(),
        req.models_dir.clone(),
    );
    let join_handle = bridge.spawn(async move {
        let res = download_files_verified_with_cancel(
            &models_dir,
            &spec.id,
            &spec.files,
            &req.base_url,
            &req.reuse_roots,
            req.parallel_threshold,
            Some(cancel_bg),
            |prog| {
                let _ = tx.force_send(ModelDownloadEvent::Progress(prog));
            },
        )
        .await;
        let outcome = classify_download_outcome(res, inspect_model_on_disk(&models_dir, spec));
        let _ = tx
            .send(ModelDownloadEvent::Finished(Box::new(outcome)))
            .await;
    });
    let pending = rx.clone();
    let active = ActiveModelDownload {
        generation,
        catalog_key: req.catalog_key,
        spec: req.spec,
        display_name: req.display_name,
        models_dir: req.models_dir,
        total_bytes,
        total_files,
        cancelling: false,
        last_progress: None,
        changed_at: Instant::now(),
        waiting_for_server: false,
        cancel,
        abort: Some(Box::new(move || {
            // Aborting the task alone leaves the last progress update in the one-slot queue.
            pending.close();
            let _ = pending.try_recv();
            join_handle.abort();
        })),
    };
    Ok((active, rx))
}
