//! Real SHA-256 verified local model downloader for `CloakSphere::Local`.
//!
//! Spawns `cloak_core::models::download_files_verified_with_cancel` (the cancellable,
//! receipt-verifying sibling of `cloak_core::models::download_model_files`) onto
//! `DesktopService::runtime_bridge()`'s shared Tokio runtime and bridges real observed
//! `ModelDownloadProgress`, `VerifiedInstallReceipt`, `InstalledModelStatus`, and errors
//! back to GPUI over a bounded `smol::channel`.

use cloak_core::check_provisioning_allowed;
use cloak_core::models::{
    AdapterSpec, CatalogCategory, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL,
    DeleteModelOutcome, InstalledModelStatus, ModelDownloadProgress, ModelError, ModelRole,
    PARALLEL_DOWNLOAD_THRESHOLD_BYTES, VerifiedInstallReceipt,
    delete_model_preserving_shared_sidecars, download_files_verified_with_cancel,
    find_curated_model, inspect_model_on_disk, is_safe_model_id, load_curated_catalog,
    local_weight_search_roots, scan_installed_models,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::RuntimeBridge;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Resolves a UI model identifier (`id` or `manifest_name`) to a pinned `CatalogModelSpec`
/// from `cloak_core::models`. Returns `None` for preview/reference entries or `/break-ui`
/// synthetic rows that do not have pinned SHA-256 file manifests in `cloak-core`.
pub(crate) fn resolve_downloadable_model_spec(model_id: &str) -> Option<CatalogModelSpec> {
    let spec = find_curated_model(model_id, None).ok()?;
    validate_manifest(&spec).ok()?;
    Some(spec)
}

/// Strictly side-effect-free read-only scan of an isolated `models_dir`.
/// Never creates directories or mutates files on disk.
pub(crate) fn scan_local_models_dir_readonly(
    models_dir: &Path,
) -> BTreeMap<String, InstalledModelStatus> {
    if !models_dir.is_dir() {
        return BTreeMap::new();
    }
    let mut out = BTreeMap::new();
    for status in scan_installed_models(models_dir, None).unwrap_or_default() {
        if let Some(unfiltered) = status.unfiltered.as_ref()
            && (unfiltered.installed || unfiltered.downloaded_bytes > 0)
            && !out.contains_key(&unfiltered.spec.id)
        {
            let spec = adapter_catalog_spec(&unfiltered.spec, &unfiltered.spec.id);
            let adapter_status = inspect_model_on_disk(models_dir, spec);
            if adapter_status.installed
                || adapter_status.has_partials
                || adapter_status.installed_bytes > 0
            {
                out.insert(adapter_status.spec.id.clone(), adapter_status);
            }
        }
        if status.installed || status.has_partials || status.installed_bytes > 0 {
            out.insert(status.spec.id.clone(), status);
        }
    }
    out
}

/// Builds a pinned `CatalogModelSpec` targeting `<models_dir>/<adapter.id>/` for an optional
/// Unfiltered LoRA adapter (e.g. 8.62 MB Muse Glimmer 1.5 rank-1 LoRA).
pub(crate) fn adapter_catalog_spec(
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
pub(crate) struct PinnedUnfilteredLoraRow {
    pub adapter: AdapterSpec,
    pub display_name: String,
    pub model_labels: Vec<String>,
}

/// Unique pinned Unfiltered LoRA adapters referenced by the curated catalog (cached in memory).
pub(crate) fn pinned_unfiltered_lora_rows() -> &'static [PinnedUnfilteredLoraRow] {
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
                        "Muse Glimmer 1.5 Unfiltered LoRA (Rank-1)".to_owned()
                    }
                    "inkling-mini-uncensored-lora" => "Inkling 2 Mini Unfiltered LoRA".to_owned(),
                    other => other.to_owned(),
                };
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

/// Deletes an installed curated model from `models_dir` while preserving any shared
/// `mmproj` or speculative draft sidecars still referenced by other installed models.
pub(crate) fn delete_curated_model_on_disk(
    models_dir: &Path,
    model_id: &str,
) -> Result<DeleteModelOutcome, ModelError> {
    let catalog = load_curated_catalog(None).unwrap_or_default();
    delete_model_preserving_shared_sidecars(models_dir, model_id, &catalog)
}

/// Parameters for launching one real `cloak_core::models` download on `RuntimeBridge`.
#[derive(Debug, Clone)]
pub(crate) struct ModelDownloadRequest {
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

/// Reason a real download was refused before spawning any Tokio task or network socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModelDownloadStartError {
    PolicyBlocked(String),
    InvalidManifest(String),
}

/// Typed failure classification retained alongside the user-facing `message` so tests and
/// diagnostics never lose the underlying `ModelError` detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelDownloadFailureKind {
    Download,
    ChecksumMismatch,
    ModifiedModel,
    ProfileBlocked,
    Manifest,
    NotFound,
    UnsafePath,
    Io,
}

/// Terminal outcome emitted by the Tokio download worker after inspecting real disk state.
#[derive(Debug, Clone)]
pub(crate) enum ModelDownloadOutcome {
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

fn classify_download_outcome(
    res: Result<VerifiedInstallReceipt, ModelError>,
    status: InstalledModelStatus,
) -> ModelDownloadOutcome {
    let err = match res {
        Ok(receipt) => return ModelDownloadOutcome::Completed { receipt, status },
        Err(err) => err,
    };
    let kind = match &err {
        ModelError::Cancelled => return ModelDownloadOutcome::Cancelled { status },
        ModelError::Download { .. } => ModelDownloadFailureKind::Download,
        ModelError::ChecksumMismatch { .. } => ModelDownloadFailureKind::ChecksumMismatch,
        ModelError::ModifiedModel(_) => ModelDownloadFailureKind::ModifiedModel,
        ModelError::ProfileBlocked(_) => ModelDownloadFailureKind::ProfileBlocked,
        ModelError::Manifest(_) => ModelDownloadFailureKind::Manifest,
        ModelError::NotFound(_) => ModelDownloadFailureKind::NotFound,
        ModelError::UnsafePath(_) => ModelDownloadFailureKind::UnsafePath,
        ModelError::Io(_) => ModelDownloadFailureKind::Io,
    };
    ModelDownloadOutcome::Failed {
        kind,
        message: err.to_string(),
        detail: format!("{err:?}"),
        status,
    }
}

/// Events bridged from the Tokio download worker into GPUI over a bounded `smol::channel`.
#[derive(Debug, Clone)]
pub(crate) enum ModelDownloadEvent {
    Progress(ModelDownloadProgress),
    Finished(Box<ModelDownloadOutcome>),
}

/// Lightweight cloneable projection of an active download for GPUI rendering.
#[derive(Debug, Clone)]
pub(crate) struct ActiveDownloadView {
    pub catalog_key: String,
    pub spec_id: String,
    pub manifest_name: String,
    pub total_bytes: u64,
    pub total_files: usize,
    pub cancelling: bool,
    pub last_progress: Option<ModelDownloadProgress>,
}

impl ActiveDownloadView {
    pub fn matches_model(&self, entry_id: &str, pinned_catalog_id: Option<&str>) -> bool {
        self.catalog_key == entry_id
            || self.spec_id == entry_id
            || self.manifest_name == entry_id
            || pinned_catalog_id.is_some_and(|pid| pid == self.spec_id)
    }

    pub fn progress_percent(&self) -> Option<u64> {
        let prog = self.last_progress.as_ref()?;
        let downloaded = prog.overall_bytes_downloaded;
        let total = prog.overall_total_bytes.max(downloaded).max(1);
        Some((u128::from(downloaded) * 100 / u128::from(total)) as u64)
    }
}

/// Owning handle to a genuinely running `cloak_core::models` download task on `RuntimeBridge`.
///
/// Dropping this handle while the task is still running automatically sets the cooperative
/// cancellation flag AND aborts the Tokio task so no in-flight HTTP sockets can survive
/// window close, replacement, or privacy-policy downgrade.
pub(crate) struct ActiveModelDownload {
    pub generation: u64,
    pub catalog_key: String,
    pub spec: CatalogModelSpec,
    pub display_name: String,
    pub models_dir: PathBuf,
    pub total_bytes: u64,
    pub total_files: usize,
    pub cancelling: bool,
    pub last_progress: Option<ModelDownloadProgress>,
    cancel: Arc<AtomicBool>,
    abort: Option<Box<dyn FnOnce() + Send>>,
}

impl ActiveModelDownload {
    pub fn matches_model(&self, entry_id: &str, pinned_catalog_id: Option<&str>) -> bool {
        self.catalog_key == entry_id
            || self.spec.id == entry_id
            || self.spec.manifest_name == entry_id
            || pinned_catalog_id.is_some_and(|pid| pid == self.spec.id)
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
        }
    }

    /// Signals cooperative cancellation so `cloak_core::models` flushes and preserves
    /// resumable `.part` checkpoints before returning `ModelError::Cancelled`.
    pub fn request_cancel(&mut self) {
        self.cancelling = true;
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Immediately cancels and aborts the Tokio task (used for policy downgrade, window close,
    /// replacement, or a connect-phase timeout during cancellation).
    pub fn cancel_and_abort(&mut self) {
        self.request_cancel();
        if let Some(abort_fn) = self.abort.take() {
            abort_fn();
        }
    }

    /// Marks the task already finished so dropping the handle does not issue a redundant abort.
    pub fn mark_finished(&mut self) {
        self.abort = None;
    }
}

impl Drop for ActiveModelDownload {
    fn drop(&mut self) {
        self.cancel_and_abort();
    }
}

/// Validates policy and manifest safety before cancelling any prior task or spawning a socket.
pub(crate) fn validate_model_download_request(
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
    use ModelDownloadStartError::InvalidManifest;
    let id = &spec.id;
    if !is_safe_model_id(id) {
        return Err(InvalidManifest(format!(
            "Refused unsafe model identifier '{id}'."
        )));
    }
    if spec.files.is_empty() {
        return Err(InvalidManifest(format!(
            "Model '{id}' has no pinned SHA-256 files in manifest."
        )));
    }
    Ok(())
}

/// Validates provisioning policy and spawns a real `cloak_core::models` SHA-256 verified
/// download on `bridge`.
///
/// Guarantees zero Tokio tasks and zero sockets are created if `check_provisioning_allowed`
/// rejects the current `SecurityProfile` / `offline_session_enforced` state.
pub(crate) fn spawn_model_download(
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
    let (tx, rx) = smol::channel::bounded::<ModelDownloadEvent>(64);

    let cancel_for_task = Arc::clone(&cancel);
    let spec = req.spec.clone();
    let models_dir = req.models_dir.clone();
    let join_handle = bridge.spawn(async move {
        let mut last_emit = Instant::now();
        let mut last_file_idx = None;

        let res = download_files_verified_with_cancel(
            &models_dir,
            &spec.id,
            &spec.files,
            &req.base_url,
            &req.reuse_roots,
            req.parallel_threshold,
            Some(cancel_for_task),
            |prog| {
                let is_boundary = prog.reused
                    || prog.file_bytes_downloaded == 0
                    || prog.file_bytes_downloaded >= prog.file_total_bytes
                    || prog.overall_bytes_downloaded >= prog.overall_total_bytes
                    || last_file_idx != Some(prog.file_index);
                if is_boundary || last_emit.elapsed() >= Duration::from_millis(80) {
                    last_emit = Instant::now();
                    last_file_idx = Some(prog.file_index);
                    let _ = tx.try_send(ModelDownloadEvent::Progress(prog));
                }
            },
        )
        .await;

        let outcome = classify_download_outcome(res, inspect_model_on_disk(&models_dir, spec));
        let _ = tx
            .send(ModelDownloadEvent::Finished(Box::new(outcome)))
            .await;
    });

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
        cancel,
        abort: Some(Box::new(move || join_handle.abort())),
    };

    Ok((active, rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::models::{ModelFileSpec, ModelRole};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    const TEST_CHUNK: &[u8] = b"cloak-desktop-live-model-download-test-payload-";
    const TEST_REPEATS: usize = 512;
    const TEST_PAYLOAD_SHA256: &str =
        "91628db8b8b53697cb7618e0cc2f3402dd1cd93b7146fa8a4478f4f573194a6c";

    fn test_payload() -> Vec<u8> {
        TEST_CHUNK.repeat(TEST_REPEATS)
    }

    fn make_test_spec(id: &str, size: u64, sha256: &str) -> CatalogModelSpec {
        CatalogModelSpec {
            id: id.into(),
            manifest_name: id.into(),
            display_name: "Test Verified GGUF".into(),
            role: ModelRole::FastSmall,
            role_title: "Fast & small".into(),
            catalog_category: Default::default(),
            summary: "Loopback verification model".into(),
            repo: "regents/test-model".into(),
            revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
            license: "mit".into(),
            declared_license: Some("mit".into()),
            engine: "llama.cpp".into(),
            is_gguf: true,
            has_mmproj: false,
            total_bytes: size,
            memory_gib: 1.0,
            context_tokens: 4096,
            files: vec![ModelFileSpec {
                path: "weights.gguf".into(),
                remote_path: "weights.gguf".into(),
                source_repo: "regents/test-model".into(),
                source_revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
                size,
                sha256: sha256.into(),
            }],
            unfiltered_lora: None,
            min_engine_build: None,
            drafters: Vec::new(),
        }
    }

    fn read_http_request_headers(stream: &mut std::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        while buf.len() < 16_384 {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn spawn_loopback_http_server(
        payload: Vec<u8>,
        chunk_delay: Option<Duration>,
        hang_without_headers: bool,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        listener
            .set_nonblocking(true)
            .expect("set_nonblocking listener");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let body = payload.clone();
                        let stop_conn = Arc::clone(&stop_bg);
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let _ = read_http_request_headers(&mut stream);
                            if hang_without_headers {
                                while !stop_conn.load(Ordering::Relaxed) {
                                    std::thread::sleep(Duration::from_millis(20));
                                }
                                return;
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(hdr.as_bytes()).is_err() {
                                return;
                            }
                            if let Some(delay) = chunk_delay {
                                for chunk in body.chunks(256) {
                                    if stop_conn.load(Ordering::Relaxed)
                                        || stream.write_all(chunk).is_err()
                                    {
                                        return;
                                    }
                                    let _ = stream.flush();
                                    std::thread::sleep(delay);
                                }
                            } else {
                                let _ = stream.write_all(&body);
                                let _ = stream.flush();
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), hits, stop)
    }

    #[test]
    fn resolves_only_curated_pinned_models_and_rejects_unpinned_or_unsafe_ids() {
        assert_eq!(
            resolve_downloadable_model_spec("qwen4-35b-a3b-ud-q3")
                .expect("qwen4 pinned")
                .id,
            "qwen4-35b-a3b-ud-q3"
        );
        assert_eq!(
            resolve_downloadable_model_spec("inkling-mini-ora-2.6bpw")
                .expect("manifest alias pinned")
                .id,
            "inkling-2-mini-2.6"
        );
        assert_eq!(
            resolve_downloadable_model_spec("qwen35-4b-vmlx")
                .expect("qwen35 manifest alias pinned")
                .id,
            "qwen35-4b"
        );
        assert_eq!(
            resolve_downloadable_model_spec("nvidia-nemotron-3.5-decision-8b-nvfp4")
                .expect("Nemotron pinned in 0.11.5 curated catalog")
                .id,
            "nvidia-nemotron-3.5-decision-8b-nvfp4"
        );
        assert!(resolve_downloadable_model_spec("worst-nemotron-long").is_none());
        assert!(resolve_downloadable_model_spec("../escape").is_none());
    }

    #[test]
    fn policy_blocks_local_only_anon_cloud_and_offline_before_any_socket() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, hits, stop) = spawn_loopback_http_server(payload.clone(), None, false);
        let dir = tempfile::tempdir().expect("tempdir");
        let spec = make_test_spec("policy-test", payload.len() as u64, TEST_PAYLOAD_SHA256);

        for (profile, offline) in [
            (SecurityProfile::LocalOnly, false),
            (SecurityProfile::AnonCloud, false),
            (SecurityProfile::PrivateCloud, true),
        ] {
            let req = ModelDownloadRequest {
                catalog_key: spec.id.clone(),
                display_name: spec.display_name.clone(),
                spec: spec.clone(),
                models_dir: dir.path().join("models"),
                base_url: base_url.clone(),
                reuse_roots: Vec::new(),
                parallel_threshold: u64::MAX,
                security_profile: profile,
                offline_session_enforced: offline,
            };
            let res = spawn_model_download(&bridge, 1, req);
            assert!(matches!(
                res,
                Err(ModelDownloadStartError::PolicyBlocked(_))
            ));
        }

        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn real_download_reports_observed_progress_sha256_receipt_and_installed_status() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, hits, stop) = spawn_loopback_http_server(payload.clone(), None, false);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let spec = make_test_spec("live-verified", payload.len() as u64, TEST_PAYLOAD_SHA256);

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 7, req).expect("spawn");
        let mut progress_events = Vec::new();
        let mut finished = None;
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p) => progress_events.push(p),
                ModelDownloadEvent::Finished(out) => {
                    active.mark_finished();
                    finished = Some(*out);
                    break;
                }
            }
        }

        assert!(hits.load(Ordering::SeqCst) >= 1);
        assert!(!progress_events.is_empty());
        assert_eq!(
            progress_events.last().unwrap().overall_bytes_downloaded,
            payload.len() as u64
        );
        let Some(ModelDownloadOutcome::Completed { receipt, status }) = finished else {
            panic!("expected Completed outcome, got {finished:?}");
        };
        assert!(status.installed);
        assert_eq!(status.installed_bytes, payload.len() as u64);
        assert!(status.weights_path.is_some());
        assert_eq!(receipt.total_bytes, payload.len() as u64);
        assert_eq!(receipt.files.len(), 1);
        assert_eq!(
            std::fs::read(models_dir.join("live-verified/weights.gguf")).expect("weights file"),
            payload
        );
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn checksum_mismatch_fails_honestly_and_leaves_model_uninstalled() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, _, stop) = spawn_loopback_http_server(payload.clone(), None, false);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let wrong_sha = "0".repeat(64);
        let spec = make_test_spec("tampered-model", payload.len() as u64, &wrong_sha);

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 2, req).expect("spawn");
        let mut finished = None;
        while let Ok(ev) = rx.recv_blocking() {
            if let ModelDownloadEvent::Finished(out) = ev {
                active.mark_finished();
                finished = Some(*out);
                break;
            }
        }

        let Some(ModelDownloadOutcome::Failed {
            kind,
            message,
            detail,
            status,
        }) = finished
        else {
            panic!("expected Failed outcome, got {finished:?}");
        };
        assert_eq!(kind, ModelDownloadFailureKind::ChecksumMismatch);
        assert!(detail.contains("ChecksumMismatch"));
        assert!(!status.installed);
        assert!(message.contains("didn't match") || message.contains("verification"));
        assert!(!models_dir.join("tampered-model/weights.gguf").exists());
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn cooperative_cancel_stops_active_stream_and_reports_real_partial_bytes() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, _, stop) =
            spawn_loopback_http_server(payload.clone(), Some(Duration::from_millis(12)), false);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let spec = make_test_spec(
            "cancel-midstream",
            payload.len() as u64,
            TEST_PAYLOAD_SHA256,
        );

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir,
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 3, req).expect("spawn");
        let mut cancelled = false;
        let mut finished = None;
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p) if !cancelled && p.overall_bytes_downloaded > 0 => {
                    active.request_cancel();
                    cancelled = true;
                }
                ModelDownloadEvent::Progress(_) => {}
                ModelDownloadEvent::Finished(out) => {
                    active.mark_finished();
                    finished = Some(*out);
                    break;
                }
            }
        }

        assert!(
            cancelled,
            "expected at least one real progress tick before cancel"
        );
        let Some(ModelDownloadOutcome::Cancelled { status }) = finished else {
            panic!("expected Cancelled outcome, got {finished:?}");
        };
        assert!(!status.installed);
        assert!(status.has_partials);
        assert!(status.partial_bytes > 0);
        assert!(status.partial_bytes < payload.len() as u64);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn hard_abort_tears_down_hung_connect_immediately_without_hanging() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, hits, stop) = spawn_loopback_http_server(payload.clone(), None, true);
        let dir = tempfile::tempdir().expect("tempdir");
        let spec = make_test_spec("hung-server", payload.len() as u64, TEST_PAYLOAD_SHA256);

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: dir.path().join("models"),
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 4, req).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(2);
        while hits.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(hits.load(Ordering::SeqCst) >= 1);

        active.cancel_and_abort();
        // Aborting the Tokio task drops the sender immediately so recv finishes promptly.
        let recv_res = rx.recv_blocking();
        assert!(recv_res.is_err());
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn readonly_disk_scan_is_side_effect_free_on_missing_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("does-not-exist/models");
        let scanned = scan_local_models_dir_readonly(&missing);
        assert!(scanned.is_empty());
        assert!(!missing.exists());
    }

    fn spawn_loopback_range_server(
        files: std::collections::HashMap<String, Vec<u8>>,
        chunk_delay: Option<Duration>,
        slow_suffix: Option<&'static str>,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        spawn_loopback_range_server_gated(files, chunk_delay, slow_suffix, None)
    }

    fn spawn_loopback_range_server_gated(
        files: std::collections::HashMap<String, Vec<u8>>,
        chunk_delay: Option<Duration>,
        slow_suffix: Option<&'static str>,
        slow_gate: Option<Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind range loopback");
        let addr = listener.local_addr().expect("local addr");
        listener.set_nonblocking(true).expect("nonblocking");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let files_c = files.clone();
                        let stop_conn = Arc::clone(&stop_bg);
                        let gate_conn = slow_gate.clone();
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let req = read_http_request_headers(&mut stream);
                            let first = req.lines().next().unwrap_or("");
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("GET");
                            let target = parts.next().unwrap_or("/");
                            let fname = target.rsplit('/').next().unwrap_or("");
                            let Some(body) = files_c.get(fname) else {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                                return;
                            };
                            if method == "HEAD" {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.flush();
                                return;
                            }
                            let is_slow = slow_suffix.is_none_or(|suf| fname.ends_with(suf));
                            let delay = if is_slow { chunk_delay } else { None };
                            if let Some(rline) = req
                                .lines()
                                .find(|l| l.to_ascii_lowercase().starts_with("range: bytes="))
                                && let Some((_, spec)) = rline.split_once('=')
                                && let Some((s, e)) = spec.trim().split_once('-')
                                && let Ok(start) = s.parse::<usize>()
                            {
                                let end = if e.is_empty() {
                                    body.len().saturating_sub(1)
                                } else {
                                    e.parse::<usize>()
                                        .unwrap_or(body.len().saturating_sub(1))
                                        .min(body.len().saturating_sub(1))
                                };
                                if start <= end && end < body.len() {
                                    let slice = &body[start..=end];
                                    let hdr = format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        body.len(),
                                        slice.len()
                                    );
                                    if stream.write_all(hdr.as_bytes()).is_err() {
                                        return;
                                    }
                                    if let Some(d) = delay {
                                        for chunk in slice.chunks(512) {
                                            if stop_conn.load(Ordering::Relaxed)
                                                || stream.write_all(chunk).is_err()
                                            {
                                                return;
                                            }
                                            let _ = stream.flush();
                                            std::thread::sleep(d);
                                        }
                                    } else {
                                        let _ = stream.write_all(slice);
                                        let _ = stream.flush();
                                    }
                                    return;
                                }
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(hdr.as_bytes()).is_err() {
                                return;
                            }
                            if let Some(d) = delay {
                                for (idx, chunk) in body.chunks(512).enumerate() {
                                    if stop_conn.load(Ordering::Relaxed)
                                        || stream.write_all(chunk).is_err()
                                    {
                                        return;
                                    }
                                    let _ = stream.flush();
                                    if idx == 0
                                        && let Some(ref gate) = gate_conn
                                    {
                                        let (lock, cv) = &**gate;
                                        let deadline =
                                            std::time::Instant::now() + Duration::from_secs(2);
                                        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                                        while !*g && !stop_conn.load(Ordering::Relaxed) {
                                            let rem = deadline.saturating_duration_since(
                                                std::time::Instant::now(),
                                            );
                                            if rem.is_zero() {
                                                break;
                                            }
                                            let (ng, _) = cv
                                                .wait_timeout(g, rem)
                                                .unwrap_or_else(|e| e.into_inner());
                                            g = ng;
                                        }
                                    }
                                    std::thread::sleep(d);
                                }
                            } else {
                                let _ = stream.write_all(body);
                                let _ = stream.flush();
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), hits, stop)
    }

    #[test]
    fn parallel_8way_range_cancel_preserves_checkpoint_and_resumes_to_verified_receipt() {
        const PARALLEL_SHA: &str =
            "e32d92510f7e1c6acbf14afec28643fb51ef2a877202d3f1d73105425891775d";

        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload: Vec<u8> = (0..65_536u32)
            .map(|i| (i.wrapping_mul(37) & 0xff) as u8)
            .collect();
        let sha = PARALLEL_SHA;
        let mut files = std::collections::HashMap::new();
        files.insert("weights.gguf".to_owned(), payload.clone());

        let (slow_url, slow_hits, stop_slow) =
            spawn_loopback_range_server(files.clone(), Some(Duration::from_millis(25)), None);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let spec = make_test_spec("parallel-resume", payload.len() as u64, sha);

        // Phase 1: Start 8-way parallel Range download (threshold 4096 < 65536) and cancel mid-way.
        let req1 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec: spec.clone(),
            models_dir: models_dir.clone(),
            base_url: slow_url,
            reuse_roots: Vec::new(),
            parallel_threshold: 4_096,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active1, rx1) = spawn_model_download(&bridge, 10, req1).expect("spawn 1");
        let mut requested_cancel = false;
        let mut outcome1 = None;
        while let Ok(ev) = rx1.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p)
                    if !requested_cancel && p.overall_bytes_downloaded > 0 =>
                {
                    active1.request_cancel();
                    requested_cancel = true;
                }
                ModelDownloadEvent::Progress(_) => {}
                ModelDownloadEvent::Finished(out) => {
                    active1.mark_finished();
                    outcome1 = Some(*out);
                    break;
                }
            }
        }
        assert!(
            requested_cancel,
            "expected live parallel Range bytes before cancel"
        );
        assert!(
            slow_hits.load(Ordering::SeqCst) >= 2,
            "expected HEAD + parallel Range requests"
        );
        let Some(ModelDownloadOutcome::Cancelled { status: st1 }) = outcome1 else {
            panic!("expected Cancelled outcome, got {outcome1:?}");
        };
        assert!(!st1.installed);
        assert!(st1.has_partials);
        assert!(st1.partial_bytes > 0 && st1.partial_bytes < payload.len() as u64);
        assert!(
            models_dir
                .join("parallel-resume/weights.gguf.part.json")
                .is_file(),
            "parallel checkpoint .part.json must be preserved on cooperative cancel"
        );
        stop_slow.store(true, Ordering::Relaxed);

        // Phase 2: Resume from saved .part.json checkpoint against fast Range server.
        let (fast_url, _, stop_fast) = spawn_loopback_range_server(files, None, None);
        let req2 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url: fast_url,
            reuse_roots: Vec::new(),
            parallel_threshold: 4_096,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active2, rx2) = spawn_model_download(&bridge, 11, req2).expect("spawn 2");
        let mut outcome2 = None;
        while let Ok(ev) = rx2.recv_blocking() {
            if let ModelDownloadEvent::Finished(out) = ev {
                active2.mark_finished();
                outcome2 = Some(*out);
                break;
            }
        }
        let Some(ModelDownloadOutcome::Completed {
            receipt,
            status: st2,
        }) = outcome2
        else {
            panic!("expected Completed outcome on resume, got {outcome2:?}");
        };
        assert!(st2.installed);
        assert!(!st2.has_partials);
        assert_eq!(st2.installed_bytes, payload.len() as u64);
        assert_eq!(receipt.total_bytes, payload.len() as u64);
        assert_eq!(
            std::fs::read(models_dir.join("parallel-resume/weights.gguf")).expect("resumed file"),
            payload
        );
        assert!(
            !models_dir
                .join("parallel-resume/weights.gguf.part.json")
                .exists()
        );
        stop_fast.store(true, Ordering::Relaxed);
    }

    #[test]
    fn multi_file_cancel_after_first_file_reports_installed_bytes_and_resumes_second_file() {
        const F1_SHA: &str = "84192c39e5867635295ee1d7b92588ae67c4e0cdb716dd8244b8965c0cb6744a";
        const F2_SHA: &str = "5590f967d3a47d3d9d9418e76ac919ab33c683284ed43fce7fb2e148f4e2ee7d";

        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let f1_bytes = b"file-one-verified-weights-payload-".repeat(256);
        let f2_bytes = b"file-two-mmproj-projector-payload-".repeat(256);
        let mut files_map = std::collections::HashMap::new();
        files_map.insert("weights.gguf".to_owned(), f1_bytes.clone());
        files_map.insert("mmproj.gguf".to_owned(), f2_bytes.clone());

        let slow_gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let (slow_f2_url, _, stop_slow) = spawn_loopback_range_server_gated(
            files_map.clone(),
            Some(Duration::from_millis(20)),
            Some("mmproj.gguf"),
            Some(Arc::clone(&slow_gate)),
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let mut spec = make_test_spec("multi-file-model", f1_bytes.len() as u64, F1_SHA);
        spec.total_bytes = (f1_bytes.len() + f2_bytes.len()) as u64;
        spec.has_mmproj = true;
        spec.files.push(ModelFileSpec {
            path: "mmproj.gguf".into(),
            remote_path: "mmproj.gguf".into(),
            source_repo: "regents/test-model".into(),
            source_revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
            size: f2_bytes.len() as u64,
            sha256: F2_SHA.into(),
        });

        let req1 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec: spec.clone(),
            models_dir: models_dir.clone(),
            base_url: slow_f2_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active1, rx1) = spawn_model_download(&bridge, 20, req1).expect("spawn multi 1");
        let mut cancelled = false;
        let mut out1 = None;
        while let Ok(ev) = rx1.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p)
                    if !cancelled
                        && (p.file_index == 1
                            || p.overall_bytes_downloaded >= f1_bytes.len() as u64) =>
                {
                    active1.request_cancel();
                    cancelled = true;
                    let (lock, cv) = &*slow_gate;
                    *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                    cv.notify_all();
                }
                ModelDownloadEvent::Progress(_) => {}
                ModelDownloadEvent::Finished(out) => {
                    active1.mark_finished();
                    out1 = Some(*out);
                    break;
                }
            }
        }
        stop_slow.store(true, Ordering::Relaxed);
        let (lock, cv) = &*slow_gate;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
        assert!(cancelled, "expected cancel during file 2, got {out1:?}");
        let Some(ModelDownloadOutcome::Cancelled { status: st1 }) = out1 else {
            panic!("expected Cancelled outcome on multi-file, got {out1:?}");
        };
        assert!(!st1.installed);
        assert_eq!(st1.installed_bytes, f1_bytes.len() as u64);
        stop_slow.store(true, Ordering::Relaxed);

        // Resume: file 1 is already verified in-place, only file 2 finishes.
        let (fast_url, _, stop_fast) = spawn_loopback_range_server(files_map, None, None);
        let req2 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url: fast_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active2, rx2) = spawn_model_download(&bridge, 21, req2).expect("spawn multi 2");
        let mut out2 = None;
        while let Ok(ev) = rx2.recv_blocking() {
            if let ModelDownloadEvent::Finished(out) = ev {
                active2.mark_finished();
                out2 = Some(*out);
                break;
            }
        }
        let Some(ModelDownloadOutcome::Completed {
            receipt,
            status: st2,
        }) = out2
        else {
            panic!("expected Completed outcome on multi-file resume, got {out2:?}");
        };
        assert!(st2.installed);
        assert_eq!(receipt.files.len(), 2);
        assert_eq!(
            st2.installed_bytes,
            (f1_bytes.len() + f2_bytes.len()) as u64
        );
        assert!(st2.weights_path.is_some());
        assert!(st2.mmproj_path.is_some());
        stop_fast.store(true, Ordering::Relaxed);
    }

    #[test]
    fn classify_download_outcome_preserves_failure_and_detail_without_blanket_cancel_remap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spec = make_test_spec("diag-model", 16, TEST_PAYLOAD_SHA256);
        let status = inspect_model_on_disk(dir.path(), spec);
        let out = classify_download_outcome(
            Err(ModelError::Download {
                path: "weights.gguf".into(),
                detail: "HTTP 500 upstream".into(),
            }),
            status.clone(),
        );
        let ModelDownloadOutcome::Failed {
            kind,
            message,
            detail,
            ..
        } = out
        else {
            panic!("expected Failed outcome, got {out:?}");
        };
        assert_eq!(kind, ModelDownloadFailureKind::Download);
        assert!(message.contains("download stopped"));
        assert!(detail.contains("HTTP 500 upstream"));

        let cancelled = classify_download_outcome(Err(ModelError::Cancelled), status);
        assert!(matches!(cancelled, ModelDownloadOutcome::Cancelled { .. }));
    }
}
