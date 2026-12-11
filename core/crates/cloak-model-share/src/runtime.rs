//! Unified live runtime manager for OpenFace + ModelTorrent verified HTTPS pulls,
//! confined `cloak-share-worker` verified-first P2P downloads (`disable-upload`),
//! and separately authorized read-only swarm seeding with `<= 2s` policy revocation.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use cloak_core::{
    ComputeArbiterInput, DEFAULT_MODEL_SEEDING_UPLOAD_BPS, MemoryPressureLevel, ModelFileSpec,
    ModelTransferSource, SecurityProfile, check_model_transfer_allowed,
    download_files_verified_with_cancel, evaluate_compute_arbitration, local_weight_search_roots,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::coordinator::{
    CommittedInstallRecord, CoordinatorJournal, ModelDistributionCoordinator,
};
use crate::openface::{
    OPENFACE_DEFAULT_TRACKERS, OpenFaceCatalogEntry, OpenFaceManifest, OpenFaceSecurityAudit,
    build_verified_package_from_parts, collect_local_dir_for_packing,
    fetch_openface_verified_package, pack_openface_hybrid_files,
};
use crate::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
use crate::transport::{
    RqbitTransport, TransferMode, TransferSessionSpec, TransportCapabilities,
};
use crate::worker_ipc::{
    WorkerClientHandle, WorkerIpcRequest, WorkerIpcResponse, WorkerLaunchConfig,
    launch_confined_worker, owner_only_ipc_runtime_dir, resolve_share_worker_binary,
};

const MAX_RETAINED_TERMINAL_STATUSES: usize = 24;

fn is_active_phase(phase: &str) -> bool {
    matches!(phase, "downloading" | "verifying" | "seeding")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveTransferStatus {
    pub id: String,
    pub kind: String, // "download-https" | "download-p2p" | "seed"
    pub repo_id: String,
    pub install_id: Option<String>,
    pub infohash_v1: String,
    pub infohash_v2: Option<String>,
    pub phase: String,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
    pub live_peers: usize,
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub upload_cap_bps: Option<u64>,
    pub error: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareRuntimeSnapshot {
    pub posture: WorkerSandboxPosture,
    pub capabilities: TransportCapabilities,
    pub coordinator: CoordinatorJournal,
    pub live_transfers: Vec<LiveTransferStatus>,
    pub worker_binary_available: bool,
}

struct ManagedHandle {
    cancel: Arc<AtomicBool>,
    worker: Arc<AsyncMutex<Option<WorkerClientHandle>>>,
}

#[derive(Default)]
pub struct ShareRuntimeManager {
    statuses: Mutex<BTreeMap<String, LiveTransferStatus>>,
    handles: Mutex<BTreeMap<String, ManagedHandle>>,
    reconciled_once: AtomicBool,
}

static GLOBAL_SHARE_RUNTIME: OnceLock<Arc<ShareRuntimeManager>> = OnceLock::new();

pub fn global_share_runtime() -> Arc<ShareRuntimeManager> {
    GLOBAL_SHARE_RUNTIME.get_or_init(|| Arc::new(ShareRuntimeManager::default())).clone()
}

fn available_volume_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0 {
            #[allow(clippy::unnecessary_cast)]
            return Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64));
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn default_idle_arbiter(upload_cap_bps: Option<u64>) -> cloak_core::ComputeArbiterDecision {
    evaluate_compute_arbitration(&ComputeArbiterInput {
        host_ram_bytes: 32 << 30,
        free_ram_bytes: 16 << 30,
        memory_pressure: MemoryPressureLevel::Normal,
        foreground_human_active: false,
        active_coding_turns: 0,
        active_paid_commitments: 0,
        nearest_commitment_deadline_secs: None,
        darkbloom_serving_active: false,
        yukon_sprint_active: false,
        on_ac_power: true,
        thermal_nominal: true,
        user_idle_secs: 300,
        min_idle_secs_for_yield: 180,
        metered_or_unknown_network: false,
        disk_pressure_high: false,
        requested_upload_cap_bps: upload_cap_bps,
        active_model_install: false,
    })
}

impl ShareRuntimeManager {
    fn open_coordinator(&self, data_dir: &Path) -> Result<ModelDistributionCoordinator, String> {
        let mut coord = ModelDistributionCoordinator::open(data_dir).map_err(|e| e.to_string())?;
        if !self.reconciled_once.swap(true, Ordering::SeqCst) {
            let _ = coord.reconcile_on_startup();
        }
        Ok(coord)
    }

    /// Zero-disk in-memory flags for 1 Hz `NetworkTrafficMonitor` policy classification (`SM-02`).
    pub fn telemetry_flags(&self) -> (bool, bool, bool) {
        let Ok(map) = self.statuses.lock() else { return (false, false, false); };
        let mut https = false;
        let mut p2p_dl = false;
        let mut p2p_seed = false;
        for st in map.values() {
            if !is_active_phase(&st.phase) { continue; }
            match st.kind.as_str() {
                "download-https" => https = true,
                "download-p2p" => p2p_dl = true,
                "seed" => p2p_seed = true,
                _ => {}
            }
        }
        (https, p2p_dl, p2p_seed)
    }

    pub fn snapshot(&self, data_dir: &Path) -> Result<ShareRuntimeSnapshot, String> {
        let mut coord = self.open_coordinator(data_dir)?;
        for (id, inst) in &mut coord.journal.installs {
            if inst.repo_id.is_none() || inst.license_spdx.is_none() {
                let compat_path = data_dir.join("model-share/metainfo").join(format!("{id}.modeltorrent.json"));
                if let Ok(raw) = fs::read(&compat_path)
                    && let Ok(compat) = serde_json::from_slice::<crate::contracts::ModelTorrentCompatManifest>(&raw)
                {
                    if inst.repo_id.is_none() { inst.repo_id = compat.repo.or(Some(compat.name)); }
                    if inst.license_spdx.is_none() { inst.license_spdx = compat.license; }
                }
            }
        }
        let mut live_transfers: Vec<LiveTransferStatus> = self.statuses.lock().map(|m| m.values().cloned().collect()).unwrap_or_default();
        live_transfers.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let worker_binary_available = resolve_share_worker_binary(std::env::current_exe().ok().as_deref()).is_some();
        Ok(ShareRuntimeSnapshot {
            posture: probe_worker_sandbox_posture(),
            capabilities: RqbitTransport::capabilities(),
            coordinator: coord.journal,
            live_transfers,
            worker_binary_available,
        })
    }

    fn upsert_status(&self, st: LiveTransferStatus) {
        if let Ok(mut map) = self.statuses.lock() {
            map.insert(st.id.clone(), st);
            let mut terminal: Vec<(DateTime<Utc>, String)> = map.iter()
                .filter(|(_, v)| !is_active_phase(&v.phase))
                .map(|(k, v)| (v.updated_at, k.clone()))
                .collect();
            if terminal.len() > MAX_RETAINED_TERMINAL_STATUSES {
                terminal.sort_by_key(|(ts, _)| *ts);
                let excess = terminal.len() - MAX_RETAINED_TERMINAL_STATUSES;
                for (_, old_id) in terminal.into_iter().take(excess) {
                    map.remove(&old_id);
                }
            }
        }
    }

    fn update_status(&self, id: &str, f: impl FnOnce(&mut LiveTransferStatus)) {
        if let Ok(mut map) = self.statuses.lock() && let Some(st) = map.get_mut(id) {
            f(st);
            st.updated_at = Utc::now();
        }
    }

    /// Starts a verified HTTPS (default) or opt-in confined P2P (`disable-upload`) download for an OpenFace repo.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_openface_download(
        self: &Arc<Self>,
        data_dir: PathBuf,
        mirror_url: Option<String>,
        repo_type: String,
        repo_id: String,
        use_p2p: bool,
        allow_dht: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
        explicit_p2p_consent: bool,
    ) -> Result<LiveTransferStatus, String> {
        let source = if use_p2p { ModelTransferSource::P2pDownload } else { ModelTransferSource::HttpsProvisioning };
        check_model_transfer_allowed(profile, offline_session_enforced, source, "OpenFace model download")?;
        if use_p2p && !explicit_p2p_consent {
            return Err("Explicit user consent is required before joining a public P2P swarm.".into());
        }
        let posture = probe_worker_sandbox_posture();
        if use_p2p && !posture.p2p_allowed() {
            return Err(format!("SandboxUnavailable: {}", posture.detail));
        }

        let pkg = fetch_openface_verified_package(
            mirror_url.as_deref(),
            &repo_type,
            &repo_id,
            profile,
            offline_session_enforced,
        )
        .await
        .map_err(|e| e.to_string())?;

        let mut coord = self.open_coordinator(&data_dir)?;
        coord.sync_policy(profile, offline_session_enforced).map_err(|e| e.to_string())?;
        if let Ok(map) = self.statuses.lock()
            && map.values().any(|s| (s.kind == "download-https" || s.kind == "download-p2p") && is_active_phase(&s.phase) && s.infohash_v1 == pkg.audited.infohash_v1)
        {
            return Err(format!("A download for '{}' is already in progress.", pkg.audited.repo_id));
        }
        let plan = coord
            .plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), pkg.audited.trust_badge, None, posture.p2p_allowed())
            .map_err(|e| e.to_string())?;
        let avail_bytes = available_volume_bytes(&data_dir).unwrap_or(plan.required_reservation_bytes.saturating_add(1 << 30));
        let idem = format!("openface-{}-{}-{}", pkg.audited.infohash_v1, if use_p2p { "p2p" } else { "https" }, Uuid::new_v4().simple());
        let job = coord
            .start_install_job(&idem, &plan, source, avail_bytes, explicit_p2p_consent, 4 * 3600)
            .map_err(|e| e.to_string())?;

        let status = LiveTransferStatus {
            id: job.job_id.clone(),
            kind: if use_p2p { "download-p2p".into() } else { "download-https".into() },
            repo_id: pkg.audited.repo_id.clone(),
            install_id: None,
            infohash_v1: pkg.audited.infohash_v1.clone(),
            infohash_v2: Some(pkg.audited.infohash_v2.clone()),
            phase: "downloading".into(),
            downloaded_bytes: 0,
            uploaded_bytes: 0,
            total_bytes: pkg.audited.total_size_bytes,
            live_peers: 0,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            upload_cap_bps: None,
            error: None,
            updated_at: Utc::now(),
        };
        self.upsert_status(status.clone());

        let cancel = Arc::new(AtomicBool::new(false));
        let worker_slot = Arc::new(AsyncMutex::new(None));
        if let Ok(mut hm) = self.handles.lock() {
            hm.insert(job.job_id.clone(), ManagedHandle { cancel: cancel.clone(), worker: worker_slot.clone() });
        }

        let mgr = self.clone();
        let job_id = job.job_id.clone();
        let staging_dir = job.staging_dir.clone();
        tokio::spawn(async move {
            let outcome: Result<CommittedInstallRecord, String> = if use_p2p {
                mgr.run_p2p_download_task(&data_dir, &job_id, &staging_dir, &pkg, allow_dht, &cancel, &worker_slot).await
            } else {
                mgr.run_https_download_task(&data_dir, &job_id, &staging_dir, &pkg, &cancel).await
            };
            match outcome {
                Ok(inst) => mgr.update_status(&job_id, |s| {
                    s.phase = "completed".into();
                    s.install_id = Some(inst.install_id);
                    s.downloaded_bytes = inst.total_bytes;
                    s.download_speed_bps = 0;
                    s.live_peers = 0;
                }),
                Err(err) => {
                    if let Ok(mut c) = ModelDistributionCoordinator::open(&data_dir) {
                        let _ = c.cancel_job(&job_id);
                    }
                    let was_cancelled = cancel.load(Ordering::SeqCst);
                    mgr.update_status(&job_id, |s| {
                        s.phase = if was_cancelled { "stopped".into() } else { "failed".into() };
                        s.error = if was_cancelled { None } else { Some(err) };
                        s.download_speed_bps = 0;
                        s.live_peers = 0;
                    });
                }
            }
            if let Ok(mut hm) = mgr.handles.lock() { hm.remove(&job_id); }
        });

        Ok(status)
    }

    async fn run_https_download_task(
        &self,
        data_dir: &Path,
        job_id: &str,
        staging_dir: &Path,
        pkg: &crate::openface::OpenFaceVerifiedPackage,
        cancel: &Arc<AtomicBool>,
    ) -> Result<CommittedInstallRecord, String> {
        let base_url = if pkg.entry.manifest.repo_type == "dataset" {
            "https://huggingface.co/datasets"
        } else {
            cloak_core::models::DEFAULT_HUGGINGFACE_BASE_URL
        };
        let specs: Vec<ModelFileSpec> = pkg.entry.manifest.files.iter().map(|f| ModelFileSpec {
            path: f.path.clone(),
            remote_path: f.path.clone(),
            source_repo: pkg.entry.manifest.repo_id.clone(),
            source_revision: pkg.entry.manifest.revision.clone(),
            sha256: f.sha256.to_ascii_lowercase(),
            size: f.size_bytes,
        }).collect();
        let staging_parent = staging_dir.parent().ok_or_else(|| "invalid staging path".to_string())?;
        let staging_leaf = staging_dir.file_name().and_then(|s| s.to_str()).ok_or_else(|| "invalid staging leaf".to_string())?;
        let reuse = local_weight_search_roots(&data_dir.join("models"));
        let job_id_owned = job_id.to_string();
        let mgr_ref = global_share_runtime();
        let _receipt = download_files_verified_with_cancel(
            staging_parent,
            staging_leaf,
            &specs,
            base_url,
            &reuse,
            cloak_core::models::PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
            Some(cancel.clone()),
            move |p: cloak_core::ModelDownloadProgress| {
                mgr_ref.update_status(&job_id_owned, |s| {
                    s.downloaded_bytes = p.overall_bytes_downloaded;
                    s.total_bytes = p.overall_total_bytes.max(s.total_bytes);
                });
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        self.update_status(job_id, |s| s.phase = "verifying".into());
        let mut coord = ModelDistributionCoordinator::open(data_dir).map_err(|e| e.to_string())?;
        let inst = coord
            .commit_staged_job(job_id, &pkg.artifact, &pkg.binding, &pkg.torrent_bytes, None)
            .map_err(|e| e.to_string())?;
        let _ = coord.set_install_metadata(&inst.install_id, Some(pkg.audited.repo_id.clone()), pkg.audited.license.clone());
        // Persist ModelTorrent compat manifest sidecar in `metainfo/` (never inside runtime view!).
        let compat_path = data_dir.join("model-share/metainfo").join(format!("{}.modeltorrent.json", inst.install_id));
        if let Ok(bytes) = serde_json::to_vec_pretty(&pkg.compat_manifest) {
            let _ = cloak_core::storage::write_owner_only_atomically(&compat_path, &bytes);
        }
        Ok(inst)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_p2p_download_task(
        &self,
        data_dir: &Path,
        job_id: &str,
        staging_dir: &Path,
        pkg: &crate::openface::OpenFaceVerifiedPackage,
        allow_dht: bool,
        cancel: &Arc<AtomicBool>,
        worker_slot: &Arc<AsyncMutex<Option<WorkerClientHandle>>>,
    ) -> Result<CommittedInstallRecord, String> {
        let worker_bin = resolve_share_worker_binary(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| "cloak-share-worker binary not found (build core --bin cloak-share-worker)".to_string())?;
        let runtime_dir = owner_only_ipc_runtime_dir().map_err(|e| e.to_string())?;
        let mut handle = launch_confined_worker(WorkerLaunchConfig {
            worker_bin,
            job_id: job_id.to_string(),
            runtime_dir,
            writable_staging_dir: Some(staging_dir.to_path_buf()),
            readonly_seed_dir: None,
        })
        .await
        .map_err(|e| e.to_string())?;

        let spec = TransferSessionSpec {
            mode: TransferMode::DownloadNoUpload,
            torrent_bytes: pkg.torrent_bytes.clone(),
            target_dir: staging_dir.to_path_buf(),
            initial_peers: vec![],
            approved_trackers: pkg.binding.allowed_discovery_policy.approved_trackers.clone(),
            allow_dht,
            upload_limit_bps: None,
            download_limit_bps: None,
            seed_listen_addr: None,
            allow_loopback_peers_for_test: false,
        };
        let nonce = handle.nonce().to_string();
        match handle.send_request(&WorkerIpcRequest::StartSession { nonce: nonce.clone(), job_id: job_id.to_string(), spec }).await {
            Ok(WorkerIpcResponse::SessionStarted { .. }) => {}
            Ok(WorkerIpcResponse::Error { code, message }) => {
                let _ = handle.stop_bounded().await;
                return Err(format!("{code}: {message}"));
            }
            Err(e) => {
                let _ = handle.stop_bounded().await;
                return Err(e.to_string());
            }
            _ => {
                let _ = handle.stop_bounded().await;
                return Err("unexpected worker response starting download".into());
            }
        }
        *worker_slot.lock().await = Some(handle);

        loop {
            if cancel.load(Ordering::Relaxed) {
                if let Some(h) = worker_slot.lock().await.take() { let _ = h.stop_bounded().await; }
                return Err("download cancelled".into());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            let mut guard = worker_slot.lock().await;
            let Some(h) = guard.as_mut() else { return Err("worker stopped".into()); };
            match h.send_request(&WorkerIpcRequest::Stats { nonce: nonce.clone(), job_id: job_id.to_string() }).await {
                Ok(WorkerIpcResponse::Stats { stats: Some(st) }) => {
                    self.update_status(job_id, |s| {
                        s.downloaded_bytes = st.downloaded_bytes;
                        s.uploaded_bytes = st.uploaded_bytes;
                        s.total_bytes = st.total_bytes.max(s.total_bytes);
                        s.live_peers = st.live_peers;
                        s.download_speed_bps = st.download_speed_bps;
                    });
                    if st.finished {
                        drop(guard);
                        if let Some(done_h) = worker_slot.lock().await.take() { let _ = done_h.stop_bounded().await; }
                        break;
                    }
                }
                Ok(WorkerIpcResponse::Error { code, message }) => {
                    drop(guard);
                    if let Some(bad_h) = worker_slot.lock().await.take() { let _ = bad_h.stop_bounded().await; }
                    return Err(format!("{code}: {message}"));
                }
                Err(e) => {
                    drop(guard);
                    if let Some(bad_h) = worker_slot.lock().await.take() { let _ = bad_h.stop_bounded().await; }
                    return Err(e.to_string());
                }
                _ => {}
            }
        }

        // Download worker is completely stopped BEFORE trusted coordinator verifies full-file SHA-256!
        self.update_status(job_id, |s| s.phase = "verifying".into());
        let mut coord = ModelDistributionCoordinator::open(data_dir).map_err(|e| e.to_string())?;
        let inst = coord
            .commit_staged_job(job_id, &pkg.artifact, &pkg.binding, &pkg.torrent_bytes, None)
            .map_err(|e| e.to_string())?;
        let _ = coord.set_install_metadata(&inst.install_id, Some(pkg.audited.repo_id.clone()), pkg.audited.license.clone());
        let compat_path = data_dir.join("model-share/metainfo").join(format!("{}.modeltorrent.json", inst.install_id));
        if let Ok(bytes) = serde_json::to_vec_pretty(&pkg.compat_manifest) {
            let _ = cloak_core::storage::write_owner_only_atomically(&compat_path, &bytes);
        }
        Ok(inst)
    }

    /// Starts an explicitly authorized read-only confined seeding session for an already-committed install.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_seed_for_install(
        self: &Arc<Self>,
        data_dir: PathBuf,
        install_id: String,
        upload_cap_bps: Option<u64>,
        allow_dht: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
        explicit_seed_consent: bool,
    ) -> Result<LiveTransferStatus, String> {
        check_model_transfer_allowed(profile, offline_session_enforced, ModelTransferSource::P2pSeeding, "OpenFace/ModelTorrent swarm seeding")?;
        if !explicit_seed_consent {
            return Err("Explicit user consent is required before seeding model weights.".into());
        }
        let posture = probe_worker_sandbox_posture();
        if !posture.p2p_allowed() {
            return Err(format!("SandboxUnavailable: {}", posture.detail));
        }

        let mut coord = self.open_coordinator(&data_dir)?;
        coord.sync_policy(profile, offline_session_enforced).map_err(|e| e.to_string())?;
        if let Ok(map) = self.statuses.lock()
            && map.values().any(|s| s.kind == "seed" && is_active_phase(&s.phase) && s.install_id.as_deref() == Some(install_id.as_str()))
        {
            return Err(format!("Bundle '{install_id}' is already actively seeding."));
        }
        let inst = coord.journal.installs.get(&install_id)
            .ok_or_else(|| format!("NotFound: committed install '{install_id}'"))?
            .clone();
        let torrent_bytes = fs::read(&inst.metainfo_path).map_err(|e| format!("missing metainfo: {e}"))?;
        let parsed = crate::bencode::parse_v1_torrent_bytes(&torrent_bytes).map_err(|e| e.to_string())?;

        // Re-verify SPDX license from compat sidecar if present, failing closed on missing/restricted license!
        let compat_path = data_dir.join("model-share/metainfo").join(format!("{}.modeltorrent.json", inst.install_id));
        let compat: crate::contracts::ModelTorrentCompatManifest = serde_json::from_slice(
            &fs::read(&compat_path).map_err(|_| "RightsDenied: missing verified license metadata for committed install".to_string())?
        ).map_err(|e| format!("RightsDenied: invalid license metadata: {e}"))?;
        let spdx = compat.license.as_deref().unwrap_or("");
        if !crate::contracts::is_permissive_spdx_for_seeding(spdx) {
            return Err(format!("RightsDenied: license '{}' is not eligible for public swarm seeding", if spdx.is_empty() { "missing" } else { spdx }));
        }

        let worker_bin = resolve_share_worker_binary(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| "cloak-share-worker binary not found".to_string())?;
        let cap = upload_cap_bps.unwrap_or(DEFAULT_MODEL_SEEDING_UPLOAD_BPS).clamp(64 * 1024, 256 * 1024 * 1024);
        let arb = default_idle_arbiter(Some(cap));
        if !arb.allow_model_seeding {
            return Err(format!("QoSPaused: {}", arb.seeding_pause_reasons.join(", ")));
        }

        let share_id = format!("seed-{}", Uuid::new_v4().simple());
        let runtime_dir = owner_only_ipc_runtime_dir().map_err(|e| e.to_string())?;
        let mut handle = launch_confined_worker(WorkerLaunchConfig {
            worker_bin,
            job_id: share_id.clone(),
            runtime_dir,
            writable_staging_dir: None,
            readonly_seed_dir: Some(inst.payload_dir.clone()),
        })
        .await
        .map_err(|e| e.to_string())?;

        let trackers = if !parsed.announce_urls.is_empty() {
            parsed.announce_urls.clone()
        } else {
            OPENFACE_DEFAULT_TRACKERS.iter().map(|s| (*s).to_string()).collect()
        };
        let spec = TransferSessionSpec {
            mode: TransferMode::ReadOnlySeed,
            torrent_bytes,
            target_dir: inst.payload_dir.clone(),
            initial_peers: vec![],
            approved_trackers: trackers,
            allow_dht,
            upload_limit_bps: Some(cap.min(u32::MAX as u64) as u32),
            download_limit_bps: None,
            seed_listen_addr: None,
            allow_loopback_peers_for_test: false,
        };
        let nonce = handle.nonce().to_string();
        match handle.send_request(&WorkerIpcRequest::StartSession { nonce: nonce.clone(), job_id: share_id.clone(), spec }).await {
            Ok(WorkerIpcResponse::SessionStarted { .. }) => {}
            Ok(WorkerIpcResponse::Error { code, message }) => {
                let _ = handle.stop_bounded().await;
                return Err(format!("{code}: {message}"));
            }
            Err(e) => {
                let _ = handle.stop_bounded().await;
                return Err(e.to_string());
            }
            _ => {
                let _ = handle.stop_bounded().await;
                return Err("unexpected worker response starting seed".into());
            }
        }

        let status = LiveTransferStatus {
            id: share_id.clone(),
            kind: "seed".into(),
            repo_id: compat.repo.unwrap_or_else(|| parsed.name.clone()),
            install_id: Some(inst.install_id.clone()),
            infohash_v1: parsed.infohash_v1.clone(),
            infohash_v2: parsed.infohash_v2.clone(),
            phase: "seeding".into(),
            downloaded_bytes: inst.total_bytes,
            uploaded_bytes: 0,
            total_bytes: inst.total_bytes,
            live_peers: 0,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            upload_cap_bps: Some(cap),
            error: None,
            updated_at: Utc::now(),
        };
        self.upsert_status(status.clone());
        let _ = coord.acquire_seed_lease(&share_id, &inst.install_id);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_slot = Arc::new(AsyncMutex::new(Some(handle)));
        if let Ok(mut hm) = self.handles.lock() {
            hm.insert(share_id.clone(), ManagedHandle { cancel: cancel.clone(), worker: worker_slot.clone() });
        }

        let mgr = self.clone();
        let sid = share_id.clone();
        let lease_dir = data_dir.clone();
        tokio::spawn(async move {
            loop {
                if cancel.load(Ordering::SeqCst) { break; }
                tokio::time::sleep(Duration::from_secs(2)).await;
                let mut guard = worker_slot.lock().await;
                let Some(h) = guard.as_mut() else { break; };
                match h.send_request(&WorkerIpcRequest::Stats { nonce: nonce.clone(), job_id: sid.clone() }).await {
                    Ok(WorkerIpcResponse::Stats { stats: Some(st) }) => {
                        mgr.update_status(&sid, |s| {
                            s.uploaded_bytes = st.uploaded_bytes;
                            s.live_peers = st.live_peers;
                            s.upload_speed_bps = st.upload_speed_bps;
                        });
                    }
                    Err(_) => break,
                    _ => {}
                }
            }
            if let Some(h) = worker_slot.lock().await.take() { let _ = h.stop_bounded().await; }
            if let Ok(mut c) = ModelDistributionCoordinator::open(&lease_dir) {
                let _ = c.release_seed_lease(&sid);
            }
            mgr.update_status(&sid, |s| { s.phase = "stopped".into(); s.upload_speed_bps = 0; s.live_peers = 0; });
            if let Ok(mut hm) = mgr.handles.lock() { hm.remove(&sid); }
        });

        Ok(status)
    }

    /// Packs a verified local model directory into an OpenFace canonical Hybrid v1+v2 bundle
    /// using streaming fixed-RAM hashing + isolated file copy (zero external hard-links, `SM-10`).
    pub fn pack_local_dir_for_sharing(
        &self,
        data_dir: &Path,
        source_dir: &Path,
        repo_id: &str,
        revision_sha: &str,
        license_spdx: &str,
    ) -> Result<CommittedInstallRecord, String> {
        if !crate::contracts::is_permissive_spdx_for_seeding(license_spdx) {
            return Err(format!("RightsDenied: license '{license_spdx}' is not in Cloak's permissive SPDX allowlist"));
        }
        let collected = collect_local_dir_for_packing(source_dir).map_err(|e| e.to_string())?;
        if collected.is_empty() { return Err("source directory has no packable files".into()); }
        let slug = format!("{}@{}", repo_id.replace('/', "--"), &revision_sha.chars().take(12).collect::<String>());
        let trackers: Vec<String> = OPENFACE_DEFAULT_TRACKERS.iter().map(|s| (*s).to_string()).collect();
        let packed = pack_openface_hybrid_files(&slug, &collected, None, &trackers, &[]).map_err(|e| e.to_string())?;

        let manifest = OpenFaceManifest {
            schema_version: crate::openface::OPENFACE_SCHEMA_VERSION.into(),
            repo_id: repo_id.to_string(),
            repo_type: "model".into(),
            revision: revision_sha.to_ascii_lowercase(),
            subset: String::new(),
            include_prefixes: vec![],
            part_index: 0,
            part_total: 0,
            upstream_url: format!("https://huggingface.co/{repo_id}"),
            license: license_spdx.to_string(),
            tier: 2,
            tags: vec![],
            summary: "Locally packed OpenFace + ModelTorrent hybrid bundle".into(),
            total_size_bytes: packed.total_bytes,
            piece_length: packed.piece_length,
            infohash_v1: packed.infohash_v1.clone(),
            infohash_v2: packed.infohash_v2.clone(),
            magnet_uri: packed.magnet_uri.clone(),
            webseeds: vec![],
            trackers,
            files: packed.files.clone(),
            security: OpenFaceSecurityAudit {
                status: if crate::contracts::audit_pickle_paths(packed.files.iter().map(|f| f.path.as_str())).is_empty() { "safe".into() } else { "caution_pickle".into() },
                has_pickle_files: !crate::contracts::audit_pickle_paths(packed.files.iter().map(|f| f.path.as_str())).is_empty(),
                pickle_files: crate::contracts::audit_pickle_paths(packed.files.iter().map(|f| f.path.as_str())),
                notes: "Local audit".into(),
            },
            attestations: vec![],
            created_at: Utc::now(),
        };
        let entry = OpenFaceCatalogEntry {
            manifest, seeder_count: 0, tracker_seeders: 0, tracker_leechers: 0,
            health: "endangered".into(), verified_witnesses: 0, has_torrent_blob: true,
        };
        let pkg = build_verified_package_from_parts(crate::openface::DEFAULT_OPENFACE_MIRROR, entry, packed.torrent_bytes)
            .map_err(|e| e.to_string())?;

        let mut coord = self.open_coordinator(data_dir)?;
        let plan = coord
            .plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), pkg.audited.trust_badge, None, true)
            .map_err(|e| e.to_string())?;
        let avail = available_volume_bytes(data_dir).unwrap_or(plan.required_reservation_bytes.saturating_add(1 << 30));
        let job = coord
            .start_install_job(&format!("local-pack-{}", Uuid::new_v4().simple()), &plan, ModelTransferSource::LocalImport, avail, false, 3600)
            .map_err(|e| e.to_string())?;
        for (rel, src_path, _) in &collected {
            let dst = job.staging_dir.join(rel);
            if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
            fs::copy(src_path, &dst).map_err(|e| e.to_string())?;
        }
        let inst = coord.commit_staged_job(&job.job_id, &pkg.artifact, &pkg.binding, &pkg.torrent_bytes, None).map_err(|e| e.to_string())?;
        let _ = coord.set_install_metadata(&inst.install_id, Some(repo_id.to_string()), Some(license_spdx.to_string()));
        let compat_path = data_dir.join("model-share/metainfo").join(format!("{}.modeltorrent.json", inst.install_id));
        if let Ok(bytes) = serde_json::to_vec_pretty(&pkg.compat_manifest) {
            let _ = cloak_core::storage::write_owner_only_atomically(&compat_path, &bytes);
        }
        Ok(inst)
    }

    /// Stops one active transfer/seed or all active transfers/seeds within `<= 2s` (`NET-02`, `SM-04`).
    pub async fn stop_transfers(&self, data_dir: &Path, target_id: Option<&str>) -> Result<usize, String> {
        let to_stop: Vec<(String, ManagedHandle)> = {
            let mut hm = self.handles.lock().map_err(|_| "lock poisoned".to_string())?;
            match target_id {
                Some(id) => hm.remove(id).map(|h| vec![(id.to_string(), h)]).unwrap_or_default(),
                None => std::mem::take(&mut *hm).into_iter().collect(),
            }
        };
        let mut stopped = 0usize;
        for (id, mh) in to_stop {
            mh.cancel.store(true, Ordering::SeqCst);
            if let Some(h) = mh.worker.lock().await.take() {
                let _ = h.stop_bounded().await;
            }
            self.update_status(&id, |s| {
                if is_active_phase(&s.phase) {
                    s.phase = "stopped".into();
                    s.error = None;
                }
                s.download_speed_bps = 0;
                s.upload_speed_bps = 0;
                s.live_peers = 0;
            });
            stopped += 1;
        }
        if let Ok(mut coord) = ModelDistributionCoordinator::open(data_dir) {
            let share_ids: Vec<String> = coord.journal.shares.keys().cloned().collect();
            for sid in share_ids {
                if target_id.is_none() || target_id == Some(sid.as_str()) {
                    let _ = coord.stop_share(&sid);
                }
            }
            if let Some(id) = target_id {
                let _ = coord.release_seed_lease(id);
            } else {
                let lease_ids: Vec<String> = coord.journal.leases.iter()
                    .filter(|(_, l)| l.kind == crate::coordinator::LeaseKind::ActiveSeed)
                    .map(|(k, _)| k.clone())
                    .collect();
                for lid in lease_ids {
                    if let Some(sid) = lid.strip_prefix("lease-seed-") {
                        let _ = coord.release_seed_lease(sid);
                    }
                }
            }
        }
        Ok(stopped)
    }

    /// Enforces `SecurityProfile` + `offlineSessionEnforced` changes immediately (`NET-02`, `SM-03`).
    pub async fn sync_policy(&self, data_dir: &Path, profile: SecurityProfile, offline_session_enforced: bool) -> Result<usize, String> {
        let mut coord = self.open_coordinator(data_dir)?;
        let _ = coord.sync_policy(profile, offline_session_enforced).map_err(|e| e.to_string())?;
        let disallow_https = offline_session_enforced || matches!(profile, SecurityProfile::AnonCloud);
        let disallow_p2p = offline_session_enforced || !matches!(profile, SecurityProfile::PrivateCloud);
        if disallow_https || disallow_p2p {
            let to_revoke: Vec<String> = self.statuses.lock().map(|m| {
                m.values()
                    .filter(|s| is_active_phase(&s.phase) && match s.kind.as_str() {
                        "download-https" => disallow_https,
                        "download-p2p" | "seed" => disallow_p2p,
                        _ => offline_session_enforced,
                    })
                    .map(|s| s.id.clone())
                    .collect()
            }).unwrap_or_default();
            let mut count = 0usize;
            for id in to_revoke {
                count += self.stop_transfers(data_dir, Some(&id)).await?;
            }
            Ok(count)
        } else {
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn state_machine_invariants_anon_cloud_stops_https_clean_stop_and_short_ipc_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = Arc::new(ShareRuntimeManager::default());

        #[cfg(unix)]
        {
            let ipc_dir = owner_only_ipc_runtime_dir().unwrap();
            let sock_len = ipc_dir.join("s-0123456789.sock").to_string_lossy().len();
            assert!(sock_len < 96, "Unix socket path must be < 96 bytes (got {sock_len})");
        }

        let cancel_https = Arc::new(AtomicBool::new(false));
        let cancel_p2p = Arc::new(AtomicBool::new(false));
        mgr.upsert_status(LiveTransferStatus {
            id: "job-https".into(), kind: "download-https".into(), repo_id: "Qwen/Qwen3-0.6B".into(),
            install_id: None, infohash_v1: "a".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 100, uploaded_bytes: 0, total_bytes: 1000, live_peers: 0,
            download_speed_bps: 50, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        mgr.upsert_status(LiveTransferStatus {
            id: "job-p2p".into(), kind: "download-p2p".into(), repo_id: "org/p2p".into(),
            install_id: None, infohash_v1: "b".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 200, uploaded_bytes: 0, total_bytes: 2000, live_peers: 3,
            download_speed_bps: 100, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        mgr.upsert_status(LiveTransferStatus {
            id: "job-done".into(), kind: "download-https".into(), repo_id: "org/done".into(),
            install_id: Some("inst-done".into()), infohash_v1: "c".repeat(40), infohash_v2: None, phase: "completed".into(),
            downloaded_bytes: 500, uploaded_bytes: 0, total_bytes: 500, live_peers: 0,
            download_speed_bps: 0, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        {
            let mut hm = mgr.handles.lock().unwrap();
            hm.insert("job-https".into(), ManagedHandle { cancel: cancel_https.clone(), worker: Arc::new(AsyncMutex::new(None)) });
            hm.insert("job-p2p".into(), ManagedHandle { cancel: cancel_p2p.clone(), worker: Arc::new(AsyncMutex::new(None)) });
        }
        assert_eq!(mgr.telemetry_flags(), (true, true, false));

        let stopped_local = mgr.sync_policy(tmp.path(), SecurityProfile::LocalOnly, false).await.unwrap();
        assert_eq!(stopped_local, 1);
        assert!(cancel_p2p.load(Ordering::SeqCst));
        assert!(!cancel_https.load(Ordering::SeqCst));
        assert_eq!(mgr.telemetry_flags(), (true, false, false));

        let stopped_anon = mgr.sync_policy(tmp.path(), SecurityProfile::AnonCloud, false).await.unwrap();
        assert_eq!(stopped_anon, 1);
        assert!(cancel_https.load(Ordering::SeqCst));
        assert_eq!(mgr.telemetry_flags(), (false, false, false));
        let statuses = mgr.statuses.lock().unwrap();
        assert_eq!(statuses["job-https"].phase, "stopped");
        assert_eq!(statuses["job-https"].error, None);
        assert_eq!(statuses["job-done"].phase, "completed");
        drop(statuses);

        let src = tmp.path().join("src-model");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("model.gguf"), vec![42u8; 40_000]).unwrap();
        fs::write(src.join("LICENSE"), b"Apache-2.0").unwrap();
        let inst = mgr.pack_local_dir_for_sharing(tmp.path(), &src, "org/stream-demo", &"a".repeat(40), "Apache-2.0").unwrap();
        let snap = mgr.snapshot(tmp.path()).unwrap();
        let saved = snap.coordinator.installs.get(&inst.install_id).unwrap();
        assert_eq!(saved.repo_id.as_deref(), Some("org/stream-demo"));
        assert_eq!(saved.license_spdx.as_deref(), Some("Apache-2.0"));
    }
}
