//! Unified live runtime manager for OpenFace + ModelTorrent verified HTTPS pulls,
//! confined `cloak-share-worker` verified-first P2P downloads (`disable-upload`),
//! and separately authorized read-only swarm seeding with bounded stop confirmation.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use cloak_core::{
    ComputeArbiterInput, DEFAULT_MODEL_SEEDING_UPLOAD_BPS, MemoryPressureLevel,
    ModelTransferSource, SecurityProfile, check_model_transfer_allowed,
    download_files_verified_with_cancel, evaluate_compute_arbitration, local_weight_search_roots,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use crate::bencode::ParsedTorrentV1;
use crate::coordinator::{
    ActiveShareRecord, CommittedInstallRecord, CoordinatorError, CoordinatorJournal,
    ModelDistributionCoordinator, REVOKED_BY_POLICY, SharingState,
};
use crate::openface::{
    OPENFACE_DEFAULT_TRACKERS, OpenFaceCatalogEntry, OpenFaceError, OpenFaceManifest, OpenFaceSecurityAudit, OpenFaceSelection,
    OpenFaceVerifiedPackage, build_verified_package_from_parts, collect_local_dir_for_packing,
    fetch_openface_verified_package, pack_openface_hybrid_files,
};
use crate::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
use crate::transport::{
    RqbitTransport, TransferMode, TransferSessionSpec, TransportCapabilities,
};
use crate::worker_ipc::{
    WorkerClientHandle, WorkerIpcRequest, WorkerIpcResponse, WorkerLaunchConfig,
    launch_confined_worker, resolve_share_worker_binary,
};

const MAX_RETAINED_TERMINAL_STATUSES: usize = 24;

// Defaults until the app asks the user: a sharing session ends after 24 hours or 10 GiB uploaded.
const SHARE_TTL_HOURS: u64 = 24;
const SHARE_BYTE_BUDGET: u64 = 10 << 30;

/// How long a stop waits, across all its targets, for each task to confirm its worker exited.
const STOP_CONFIRM_BOUND: Duration = Duration::from_secs(3);
const UNCONFIRMED_STOP: &str = "Could not confirm the transfer stopped. Restart Cloak before trying again.";
const STOPPED_REASON: &str = "Stopped.";

fn is_active_phase(phase: &str) -> bool {
    matches!(phase, "checking" | "starting" | "downloading" | "verifying" | "seeding" | "stopping")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveTransferStatus {
    pub id: String,
    pub kind: String, // "download-https" | "download-p2p" | "seed"
    pub repo_id: String,
    pub install_id: Option<String>,
    pub selection: Option<OpenFaceSelection>,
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
    pub seed_blocks: BTreeMap<String, &'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicySyncOutcome {
    pub policy_epoch: u64,
    pub revoked_jobs: Vec<String>,
    pub revoked_shares: Vec<String>,
    pub stopped_live: usize,
}

/// A stopper's side of one live transfer. The transfer's task alone owns its worker.
struct ManagedHandle {
    stop: watch::Sender<bool>,
    /// The task's answer once stopped: `true` when its worker is confirmed exited.
    exited: oneshot::Receiver<bool>,
}

/// The task's side of one live transfer.
struct TaskSignals {
    stop: watch::Receiver<bool>,
    exited: oneshot::Sender<bool>,
}

fn live_signals() -> (ManagedHandle, TaskSignals) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (exited_tx, exited_rx) = oneshot::channel();
    (ManagedHandle { stop: stop_tx, exited: exited_rx }, TaskSignals { stop: stop_rx, exited: exited_tx })
}

/// Waits for `work` unless a stop is signalled first, which abandons it at once (a pending worker
/// request included).
async fn unless_stopped<T>(stop: &mut watch::Receiver<bool>, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => None,
        out = work => Some(out),
    }
}

/// Live transfers a stop took: each with its last uploaded byte count, and those whose exit was not confirmed.
#[derive(Default)]
struct StopReport {
    targets: Vec<(String, u64, bool)>,
}

impl StopReport {
    fn result(&self) -> Result<usize, String> {
        let unconfirmed: Vec<_> = self.targets.iter()
            .filter(|(_, _, confirmed)| !confirmed)
            .map(|(id, _, _)| id.as_str())
            .collect();
        if unconfirmed.is_empty() {
            Ok(self.targets.len())
        } else {
            Err(format!("Could not confirm these transfers stopped: {}", unconfirmed.join(", ")))
        }
    }
}

/// Why a seeding session ended without being stopped.
enum SeedEnd {
    /// Its upload or time limit was reached (the plain reason).
    Limit(&'static str),
    /// Its journal share is no longer active: a policy change revoked it.
    Revoked,
    /// The worker answered with an error or stopped answering.
    Failed(String),
}

#[derive(Default)]
pub struct ShareRuntimeManager {
    statuses: Mutex<BTreeMap<String, LiveTransferStatus>>,
    handles: Mutex<BTreeMap<String, ManagedHandle>>,
    /// The long-lived coordinator owning each data directory this process has touched.
    coordinators: Mutex<BTreeMap<PathBuf, ModelDistributionCoordinator>>,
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

/// Record each share's exit confirmation alongside its last uploaded byte count.
fn settle_stopped(coord: &mut ModelDistributionCoordinator, report: &StopReport, reason: &str) -> Result<Vec<String>, CoordinatorError> {
    let mut ended = Vec::new();
    for (id, uploaded, confirmed) in &report.targets {
        let outcome = if *confirmed { Ok(reason) } else { Err(UNCONFIRMED_STOP) };
        if coord.journal.shares.contains_key(id) && coord.record_share_stop(id, *uploaded, outcome)? {
            ended.push(id.clone());
        }
    }
    Ok(ended)
}

/// Reads the journal from disk, never waiting on the coordinator: `false` once the share ended or was revoked.
fn share_is_active(data_dir: &Path, share_id: &str) -> bool {
    ModelDistributionCoordinator::read_journal(data_dir)
        .is_ok_and(|j| j.shares.get(share_id).is_some_and(|s| s.state == SharingState::Active))
}

impl ShareRuntimeManager {
    /// Runs `f` on this process's owner of `data_dir`, becoming the owner on first use.
    /// `f` is synchronous, so the map lock is never held across an `.await`.
    fn with_coordinator<T>(
        &self,
        data_dir: &Path,
        f: impl FnOnce(&mut ModelDistributionCoordinator) -> Result<T, CoordinatorError>,
    ) -> Result<T, CoordinatorError> {
        let mut owners = self.coordinators.lock().unwrap_or_else(|e| e.into_inner());
        let coord = match owners.entry(data_dir.to_path_buf()) {
            Entry::Occupied(owner) => owner.into_mut(),
            Entry::Vacant(slot) => slot.insert(ModelDistributionCoordinator::open(data_dir)?),
        };
        f(coord)
    }

    /// Stores a verified, fully staged package's sharing permission, commits it, records its metadata,
    /// and writes the ModelTorrent compat sidecar in `metainfo/` (never inside the runtime view).
    fn commit_verified_package(&self, data_dir: &Path, job_id: &str, pkg: &OpenFaceVerifiedPackage) -> Result<CommittedInstallRecord, String> {
        let inst = self.with_coordinator(data_dir, |coord| {
            coord.store_share_permission(&pkg.artifact, &pkg.rights)?;
            let inst = coord.commit_staged_job(job_id, &pkg.artifact, &pkg.binding, &pkg.torrent_bytes, None)?;
            let _ = coord.set_install_metadata(&inst.install_id, Some(pkg.audited.repo_id.clone()), pkg.audited.license.clone());
            Ok(inst)
        }).map_err(|e| e.to_string())?;
        let compat_path = data_dir.join("model-share/metainfo").join(format!("{}.modeltorrent.json", inst.install_id));
        if let Ok(bytes) = serde_json::to_vec_pretty(&pkg.compat_manifest) {
            let _ = cloak_core::storage::write_owner_only_atomically(&compat_path, &bytes);
        }
        Ok(inst)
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

    /// Reads status from the journal on disk. Becomes the owner first when nobody owns `data_dir`;
    /// never waits behind a running commit and never writes while an owner exists.
    pub fn snapshot(&self, data_dir: &Path) -> Result<ShareRuntimeSnapshot, String> {
        if let Ok(mut owners) = self.coordinators.try_lock()
            && !owners.contains_key(data_dir)
        {
            match ModelDistributionCoordinator::open(data_dir) {
                Ok(coord) => { owners.insert(data_dir.to_path_buf(), coord); }
                Err(CoordinatorError::OwnedElsewhere(_)) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let mut live_transfers: Vec<LiveTransferStatus> = self.statuses.lock().map(|m| m.values().cloned().collect()).unwrap_or_default();
        live_transfers.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        let mut journal = ModelDistributionCoordinator::read_journal(data_dir).map_err(|e| e.to_string())?;
        let mut seed_blocks: BTreeMap<_, _> = journal.seed_reservations().map(|(id, reason)| (id.to_owned(), reason)).collect();
        let root = data_dir.join("model-share");
        for (id, inst) in &mut journal.installs {
            // Display the same stored decision used at launch. Metadata alone never grants permission.
            if !seed_blocks.contains_key(id) {
                let allowed = ModelDistributionCoordinator::read_share_permission(&root, inst)
                    .ok().and_then(|p| p.rights.allows_curated_sharing(&p.artifact).ok());
                match allowed {
                    Some(true) => {}
                    Some(false) => { seed_blocks.insert(id.clone(), "The saved permission allows downloads only."); }
                    None => { seed_blocks.insert(id.clone(), "Install this model again to save its sharing permission."); }
                }
            }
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
        let worker_binary_available = resolve_share_worker_binary(std::env::current_exe().ok().as_deref()).is_some();
        Ok(ShareRuntimeSnapshot {
            posture: probe_worker_sandbox_posture(),
            capabilities: RqbitTransport::capabilities(),
            coordinator: journal,
            live_transfers,
            worker_binary_available,
            seed_blocks,
        })
    }

    fn upsert_status(&self, st: LiveTransferStatus) {
        let mut map = self.statuses.lock().unwrap_or_else(|e| e.into_inner());
        Self::insert_status(&mut map, st);
    }

    fn insert_status(map: &mut BTreeMap<String, LiveTransferStatus>, st: LiveTransferStatus) {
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
        selection: OpenFaceSelection,
        use_p2p: bool,
        allow_dht: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
        explicit_p2p_consent: bool,
    ) -> Result<LiveTransferStatus, OpenFaceError> {
        let source = if use_p2p { ModelTransferSource::P2pDownload } else { ModelTransferSource::HttpsProvisioning };
        check_model_transfer_allowed(profile, offline_session_enforced, source, "OpenFace model download")
            .map_err(OpenFaceError::PolicyDenied)?;
        if use_p2p && !explicit_p2p_consent {
            return Err(OpenFaceError::PolicyDenied("Explicit user consent is required before joining a public P2P swarm.".into()));
        }
        let posture = probe_worker_sandbox_posture();
        if use_p2p && !posture.p2p_allowed() {
            return Err(OpenFaceError::PolicyDenied(posture.detail));
        }

        let id = Uuid::new_v4();
        let mut status = LiveTransferStatus {
            id: format!("job-{id}"),
            kind: if use_p2p { "download-p2p".into() } else { "download-https".into() },
            repo_id: selection.repo_id.clone(),
            install_id: None,
            infohash_v1: selection.infohash_v1.clone(),
            infohash_v2: Some(selection.infohash_v2.clone()),
            selection: Some(selection.clone()),
            phase: "checking".into(),
            downloaded_bytes: 0,
            uploaded_bytes: 0,
            total_bytes: 0,
            live_peers: 0,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            upload_cap_bps: None,
            error: None,
            updated_at: Utc::now(),
        };
        // The metadata request is part of the same cancellable operation. A
        // policy change or Stop must not leave a lookup that can start later.
        let (handle, mut signals) = live_signals();
        {
            let mut map = self.statuses.lock().unwrap_or_else(|e| e.into_inner());
            if map.values().any(|s| s.kind != "seed" && is_active_phase(&s.phase) && s.infohash_v1 == selection.infohash_v1) {
                return Err(OpenFaceError::Transfer(format!("A download for '{}' is already in progress.", selection.repo_id)));
            }
            self.handles.lock().unwrap_or_else(|e| e.into_inner()).insert(status.id.clone(), handle);
            Self::insert_status(&mut map, status.clone());
        }
        let lookup = fetch_openface_verified_package(&selection, profile, offline_session_enforced);
        let prepared = unless_stopped(&mut signals.stop, lookup).await
            .unwrap_or(Err(OpenFaceError::Stopped))
            .and_then(|(pkg, record)| {
                let job = self.with_coordinator(&data_dir, |coord| {
                    if *signals.stop.borrow() { return Err(CoordinatorError::PolicyRevoked(STOPPED_REASON.into())); }
                    coord.sync_policy(profile, offline_session_enforced)?;
                    let plan = coord.plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), pkg.audited.trust_badge, None, posture.p2p_allowed())?;
                    let avail_bytes = available_volume_bytes(&data_dir).unwrap_or(plan.required_reservation_bytes.saturating_add(1 << 30));
                    let idem = format!("openface-{}-{}-{}", pkg.audited.infohash_v1, if use_p2p { "p2p" } else { "https" }, id.simple());
                    coord.start_install_job_with_id(id, &idem, &plan, source, avail_bytes, explicit_p2p_consent, 4 * 3600)
                }).map_err(|e| OpenFaceError::Transfer(e.to_string()))?;
                Ok((pkg, record, job))
            });
        let (pkg, record, job) = match prepared {
            Ok(ready) => ready,
            Err(error) => {
                let _ = signals.exited.send(true);
                if self.release_handle(&status.id) {
                    self.statuses.lock().unwrap_or_else(|e| e.into_inner()).remove(&status.id);
                }
                return Err(error);
            }
        };
        status.phase = "downloading".into();
        status.total_bytes = pkg.audited.total_size_bytes;
        self.update_status(&status.id, |current| {
            if current.phase == "checking" { *current = status.clone(); }
        });

        let mgr = self.clone();
        let job_id = job.job_id.clone();
        let staging_dir = job.staging_dir.clone();
        tokio::spawn(async move {
            let TaskSignals { mut stop, exited } = signals;
            let mut worker = None;
            let transfer = if *stop.borrow() {
                Err(STOPPED_REASON.into())
            } else if use_p2p {
                mgr.run_p2p_download_task(&job_id, &staging_dir, &pkg, allow_dht, &mut stop, &mut worker).await
            } else {
                mgr.run_https_download_task(&data_dir, &job_id, &staging_dir, &pkg, &mut stop).await
            };
            let confirmed = match worker {
                Some(w) => w.stop_bounded().await.is_ok(),
                None => true,
            };
            let _ = exited.send(confirmed);
            // Whoever removes the handle owns the outcome: a stopper that took it records the status itself.
            let owned = mgr.release_handle(&job_id);
            let outcome = match transfer {
                _ if !confirmed => Err(UNCONFIRMED_STOP.to_string()),
                Err(e) => Err(e),
                Ok(()) if !owned => Err("download cancelled".to_string()),
                Ok(()) => {
                    // The download worker is confirmed exited before the coordinator verifies every file's SHA-256.
                    mgr.update_status(&job_id, |s| s.phase = "verifying".into());
                    // Keep the exact reviewed metadata by journal job, including for two
                    // different mirrors of the same artifact. Never add it to the payload.
                    let path = data_dir.join("model-share/metainfo").join(format!("{job_id}.openface.json"));
                    serde_json::to_vec(&record).map_err(|e| e.to_string())
                        .and_then(|bytes| cloak_core::storage::write_owner_only_atomically(&path, &bytes).map_err(|e| e.to_string()))
                        .and_then(|()| mgr.commit_verified_package(&data_dir, &job_id, &pkg))
                }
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
                    let _ = mgr.with_coordinator(&data_dir, |c| c.cancel_job(&job_id));
                    if owned {
                        mgr.update_status(&job_id, |s| {
                            s.phase = "failed".into();
                            s.error = Some(err);
                            s.download_speed_bps = 0;
                            s.live_peers = 0;
                        });
                    }
                }
            }
        });

        Ok(status)
    }

    /// Downloads every file over verified HTTPS into the job's staging directory. A stop drops the
    /// download at once, which aborts its in-flight requests.
    async fn run_https_download_task(
        &self,
        data_dir: &Path,
        job_id: &str,
        staging_dir: &Path,
        pkg: &OpenFaceVerifiedPackage,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        let manifest = &pkg.entry.manifest;
        let base_url = manifest.https_base();
        let specs: Vec<_> = manifest.files.iter().map(|f| manifest.file_spec(f)).collect();
        let staging_parent = staging_dir.parent().ok_or_else(|| "invalid staging path".to_string())?;
        let staging_leaf = staging_dir.file_name().and_then(|s| s.to_str()).ok_or_else(|| "invalid staging leaf".to_string())?;
        let reuse = local_weight_search_roots(&data_dir.join("models"));
        let job_id_owned = job_id.to_string();
        let mgr_ref = global_share_runtime();
        let download = download_files_verified_with_cancel(
            staging_parent,
            staging_leaf,
            &specs,
            base_url,
            &reuse,
            cloak_core::models::PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
            None,
            move |p: cloak_core::ModelDownloadProgress| {
                mgr_ref.update_status(&job_id_owned, |s| {
                    s.downloaded_bytes = p.overall_bytes_downloaded;
                    s.total_bytes = p.overall_total_bytes.max(s.total_bytes);
                });
            },
        );
        match unless_stopped(stop, download).await {
            Some(receipt) => receipt.map(|_| ()).map_err(|e| e.to_string()),
            None => Err("download cancelled".into()),
        }
    }

    /// Downloads through a confined worker (`disable-upload`). The worker goes into `worker` the moment it
    /// launches, so the caller always stops it, whatever this returns.
    #[allow(clippy::too_many_arguments)]
    async fn run_p2p_download_task(
        &self,
        job_id: &str,
        staging_dir: &Path,
        pkg: &OpenFaceVerifiedPackage,
        allow_dht: bool,
        stop: &mut watch::Receiver<bool>,
        worker: &mut Option<WorkerClientHandle>,
    ) -> Result<(), String> {
        let worker_bin = resolve_share_worker_binary(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| "cloak-share-worker binary not found (build core --bin cloak-share-worker)".to_string())?;
        let handle = worker.insert(launch_confined_worker(WorkerLaunchConfig {
            worker_bin,
            job_id: job_id.to_string(),
            writable_staging_dir: Some(staging_dir.to_path_buf()),
            readonly_seed_dir: None,
        })
        .await
        .map_err(|e| e.to_string())?);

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
        let start = WorkerIpcRequest::StartSession { nonce: nonce.clone(), job_id: job_id.to_string(), spec };
        match unless_stopped(stop, handle.send_request(&start)).await {
            None => return Err("download cancelled".into()),
            Some(Ok(WorkerIpcResponse::SessionStarted { .. })) => {}
            Some(Ok(WorkerIpcResponse::Error { code, message })) => return Err(format!("{code}: {message}")),
            Some(Err(e)) => return Err(e.to_string()),
            Some(Ok(_)) => return Err("unexpected worker response starting download".into()),
        }

        let stats = WorkerIpcRequest::Stats { nonce, job_id: job_id.to_string() };
        loop {
            let tick = unless_stopped(stop, async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                handle.send_request(&stats).await
            });
            match tick.await {
                None => return Err("download cancelled".into()),
                Some(Ok(WorkerIpcResponse::Stats { stats: Some(st) })) => {
                    self.update_status(job_id, |s| {
                        s.downloaded_bytes = st.downloaded_bytes;
                        s.uploaded_bytes = st.uploaded_bytes;
                        s.total_bytes = st.total_bytes.max(s.total_bytes);
                        s.live_peers = st.live_peers;
                        s.download_speed_bps = st.download_speed_bps;
                    });
                    if st.finished { return Ok(()); }
                }
                Some(Ok(WorkerIpcResponse::Error { code, message })) => return Err(format!("{code}: {message}")),
                Some(Err(e)) => return Err(e.to_string()),
                Some(Ok(_)) => {}
            }
        }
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

        let worker_bin = resolve_share_worker_binary(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| "cloak-share-worker binary not found".to_string())?;
        let (inst, share) = self
            .authorize_share(&data_dir, &install_id, upload_cap_bps, posture.sandbox_enforced, profile, offline_session_enforced)
            .map_err(|e| e.to_string())?;
        let mut status = LiveTransferStatus {
            id: share.share_id.clone(),
            kind: "seed".into(),
            repo_id: inst.repo_id.clone().unwrap_or_else(|| inst.install_id.clone()),
            install_id: Some(inst.install_id.clone()),
            selection: None,
            infohash_v1: String::new(),
            infohash_v2: None,
            phase: "starting".into(),
            downloaded_bytes: inst.total_bytes,
            uploaded_bytes: 0,
            total_bytes: inst.total_bytes,
            live_peers: 0,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            upload_cap_bps: Some(share.upload_cap_bps),
            error: None,
            updated_at: Utc::now(),
        };
        // Stop and policy changes must reach a seed even while its helper is starting.
        let (handle, mut signals) = live_signals();
        self.handles.lock().unwrap_or_else(|e| e.into_inner()).insert(share.share_id.clone(), handle);
        self.upsert_status(status.clone());
        let (worker, parsed) = match Self::launch_seed_worker(&data_dir, worker_bin, &inst, &share, allow_dht, &mut signals.stop).await {
            Ok(launched) => launched,
            Err((mut e, worker)) => {
                let confirmed = match worker {
                    Some(handle) => handle.stop_bounded().await.is_ok(),
                    None => true,
                };
                let _ = signals.exited.send(confirmed);
                if !self.release_handle(&share.share_id) {
                    // The caller that took the handle records the outcome, including a timeout.
                    return Err(if confirmed { "Sharing cancelled." } else { UNCONFIRMED_STOP }.into());
                }
                let outcome = if confirmed { Ok("Could not start sharing.") } else {
                    e = format!("{e} {UNCONFIRMED_STOP}");
                    Err(UNCONFIRMED_STOP)
                };
                self.update_status(&share.share_id, |s| {
                    s.phase = "failed".into();
                    s.error = Some(e.clone());
                });
                let ended = self.with_coordinator(&data_dir, |c| c.record_share_stop(&share.share_id, 0, outcome));
                return Err(match ended {
                    Ok(_) => e,
                    Err(journal) => format!("{e} ({journal})"),
                });
            }
        };
        status.repo_id = inst.repo_id.unwrap_or(parsed.name);
        status.infohash_v1 = parsed.infohash_v1;
        status.infohash_v2 = parsed.infohash_v2;
        status.phase = "seeding".into();
        self.update_status(&share.share_id, |s| {
            if s.phase == "starting" { *s = status.clone(); }
        });
        let mgr = self.clone();
        tokio::spawn(async move { mgr.run_seed(data_dir, share, worker, signals).await });
        Ok(status)
    }

    /// In one coordinator step: applies the current policy, loads the install and its stored sharing
    /// permission, and starts a journal share (with its seed lease) under the arbiter's rate and the
    /// session's byte and time limits. Nothing is written when any of these refuses.
    fn authorize_share(
        &self,
        data_dir: &Path,
        install_id: &str,
        upload_cap_bps: Option<u64>,
        sandbox_enforced: bool,
        profile: SecurityProfile,
        offline_session_enforced: bool,
    ) -> Result<(CommittedInstallRecord, ActiveShareRecord), CoordinatorError> {
        let cap = upload_cap_bps.unwrap_or(DEFAULT_MODEL_SEEDING_UPLOAD_BPS).clamp(64 * 1024, 256 * 1024 * 1024);
        let arbiter = default_idle_arbiter(Some(cap));
        self.with_coordinator(data_dir, |coord| {
            coord.sync_policy(profile, offline_session_enforced)?;
            let inst = coord.journal.installs.get(install_id).cloned()
                .ok_or_else(|| CoordinatorError::NotFound(format!("committed install '{install_id}'")))?;
            let permission = coord.load_share_permission(&inst)?;
            let share = coord.start_share(
                install_id,
                &permission.artifact,
                &permission.rights,
                None,
                &arbiter,
                sandbox_enforced,
                Some(cap),
                SHARE_BYTE_BUDGET,
                SHARE_TTL_HOURS,
            )?;
            Ok((inst, share))
        })
    }

    /// Launches a read-only confined worker seeding `inst` under `share`'s id and upload cap.
    /// Return any running worker to the caller so it can confirm the exit before recording a stop.
    async fn launch_seed_worker(
        data_dir: &Path,
        worker_bin: PathBuf,
        inst: &CommittedInstallRecord,
        share: &ActiveShareRecord,
        allow_dht: bool,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(WorkerClientHandle, ParsedTorrentV1), (String, Option<Box<WorkerClientHandle>>)> {
        let torrent_bytes = fs::read(&inst.metainfo_path).map_err(|e| (format!("missing metainfo: {e}"), None))?;
        let parsed = crate::bencode::parse_v1_torrent_bytes(&torrent_bytes).map_err(|e| (e.to_string(), None))?;
        let share_id = &share.share_id;
        let mut handle = launch_confined_worker(WorkerLaunchConfig {
            worker_bin,
            job_id: share_id.clone(),
            writable_staging_dir: None,
            readonly_seed_dir: Some(inst.payload_dir.clone()),
        })
        .await
        .map_err(|e| (e.to_string(), None))?;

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
            upload_limit_bps: Some(share.upload_cap_bps.min(u32::MAX as u64) as u32),
            download_limit_bps: None,
            seed_listen_addr: None,
            allow_loopback_peers_for_test: false,
        };
        let nonce = handle.nonce().to_string();
        let start = WorkerIpcRequest::StartSession { nonce, job_id: share_id.clone(), spec };
        // Policy may have revoked the journal entry between authorization and registration.
        if !share_is_active(data_dir, share_id) {
            return Err((REVOKED_BY_POLICY.into(), Some(Box::new(handle))));
        }
        let failure = match unless_stopped(stop, handle.send_request(&start)).await {
            None => "Sharing cancelled.".to_string(),
            Some(Ok(WorkerIpcResponse::SessionStarted { .. })) => return Ok((handle, parsed)),
            Some(Ok(WorkerIpcResponse::Error { code, message })) => format!("{code}: {message}"),
            Some(Err(e)) => e.to_string(),
            Some(Ok(_)) => "unexpected worker response starting seed".to_string(),
        };
        Err((failure, Some(Box::new(handle))))
    }

    /// Owns one seeding session's worker until it ends: watches it, confirms the worker exited,
    /// then (when no stop took it) records the outcome and ends the journal share exactly once.
    async fn run_seed(&self, data_dir: PathBuf, share: ActiveShareRecord, mut worker: WorkerClientHandle, signals: TaskSignals) {
        let TaskSignals { mut stop, exited } = signals;
        let (uploaded, ended) = self.watch_seed(&data_dir, &share, &mut worker, &mut stop).await;
        self.update_status(&share.share_id, |s| {
            if s.phase == "seeding" { s.phase = "stopping".into(); }
        });
        let confirmed = worker.stop_bounded().await.is_ok();
        let _ = exited.send(confirmed);
        // Whoever removes the handle owns the outcome: a stopper that took it settles the share itself.
        let Some(ended) = ended.filter(|_| self.release_handle(&share.share_id)) else { return };
        let (phase, error, reason) = match ended {
            SeedEnd::Limit(reason) => ("completed", None, reason),
            SeedEnd::Revoked => ("stopped", None, STOPPED_REASON),
            SeedEnd::Failed(e) => ("failed", Some(e), "Stopped after an error."),
        };
        let (phase, error) = if confirmed { (phase, error) } else { ("failed", Some(UNCONFIRMED_STOP.to_string())) };
        let outcome = if confirmed { Ok(reason) } else { Err(UNCONFIRMED_STOP) };
        let error = match self.with_coordinator(&data_dir, |c| c.record_share_stop(&share.share_id, uploaded, outcome)) {
            Ok(_) => error,
            Err(e) => Some(format!("{} Could not save sharing history. {e}", error.as_deref().unwrap_or(reason))),
        };
        self.update_status(&share.share_id, |s| {
            s.phase = phase.into();
            s.error = error;
            s.uploaded_bytes = uploaded;
            s.upload_speed_bps = 0;
            s.live_peers = 0;
        });
    }

    /// Polls the worker every 2 s until a stop (`None`), a limit, a revocation or a worker failure.
    /// Returns the last uploaded byte count with how the session ended.
    async fn watch_seed(
        &self,
        data_dir: &Path,
        share: &ActiveShareRecord,
        worker: &mut WorkerClientHandle,
        stop: &mut watch::Receiver<bool>,
    ) -> (u64, Option<SeedEnd>) {
        let stats = WorkerIpcRequest::Stats { nonce: worker.nonce().to_string(), job_id: share.share_id.clone() };
        let mut uploaded = 0;
        loop {
            let tick = unless_stopped(stop, async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                worker.send_request(&stats).await
            });
            match tick.await {
                None => return (uploaded, None),
                Some(Ok(WorkerIpcResponse::Stats { stats: Some(st) })) => {
                    uploaded = st.uploaded_bytes;
                    self.update_status(&share.share_id, |s| {
                        s.uploaded_bytes = st.uploaded_bytes;
                        s.live_peers = st.live_peers;
                        s.upload_speed_bps = st.upload_speed_bps;
                    });
                }
                Some(Ok(WorkerIpcResponse::Error { code, message })) => return (uploaded, Some(SeedEnd::Failed(format!("{code}: {message}")))),
                Some(Err(e)) => return (uploaded, Some(SeedEnd::Failed(e.to_string()))),
                Some(Ok(_)) => {}
            }
            if let Some(reason) = share.limit_reached(uploaded, Utc::now()) {
                return (uploaded, Some(SeedEnd::Limit(reason)));
            }
            if !share_is_active(data_dir, &share.share_id) {
                return (uploaded, Some(SeedEnd::Revoked));
            }
        }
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
        let slug = format!("{}@{}", repo_id.replace('/', "--"), revision_sha.chars().take(12).collect::<String>());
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
            security: OpenFaceSecurityAudit::for_local_paths(packed.files.iter().map(|f| f.path.as_str())),
            attestations: vec![],
            created_at: Utc::now(),
        };
        let entry = OpenFaceCatalogEntry {
            manifest, seeder_count: 0, tracker_seeders: 0, tracker_leechers: 0,
            health: "endangered".into(), verified_witnesses: 0, has_torrent_blob: true,
        };
        let pkg = build_verified_package_from_parts(crate::openface::DEFAULT_OPENFACE_MIRROR, entry, packed.torrent_bytes)
            .map_err(|e| e.to_string())?;

        let job = self.with_coordinator(data_dir, |coord| {
            let plan = coord.plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), pkg.audited.trust_badge, None, true)?;
            let avail = available_volume_bytes(data_dir).unwrap_or(plan.required_reservation_bytes.saturating_add(1 << 30));
            coord.start_install_job(&format!("local-pack-{}", Uuid::new_v4().simple()), &plan, ModelTransferSource::LocalImport, avail, false, 3600)
        }).map_err(|e| e.to_string())?;
        for (rel, src_path, _) in &collected {
            let dst = job.staging_dir.join(rel);
            if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
            fs::copy(src_path, &dst).map_err(|e| e.to_string())?;
        }
        self.commit_verified_package(data_dir, &job.job_id, &pkg)
    }

    /// Stops one live transfer (`target_id`) or all of them, bounded by `STOP_CONFIRM_BOUND` (`NET-02`, `SM-04`),
    /// then ends their shares in the journal. Errs naming any transfer whose worker exit was not confirmed.
    pub async fn stop_transfers(&self, data_dir: &Path, target_id: Option<&str>) -> Result<usize, String> {
        let report = self.stop_live(self.take_handles(|id| target_id.is_none_or(|t| t == id))).await;
        let settled = if report.targets.is_empty() {
            Ok(())
        } else {
            self.with_coordinator(data_dir, |c| settle_stopped(c, &report, STOPPED_REASON).map(|_| ()))
        };
        let stopped = report.result()?;
        settled.map_err(|e| e.to_string())?;
        Ok(stopped)
    }

    /// Removes the live transfers `wanted` selects; their stopper now owns their outcome.
    fn take_handles(&self, wanted: impl Fn(&str) -> bool) -> Vec<(String, ManagedHandle)> {
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = handles.keys().filter(|id| wanted(id)).cloned().collect();
        ids.into_iter().filter_map(|id| handles.remove(&id).map(|h| (id, h))).collect()
    }

    /// A task that ended on its own takes its handle back: `true` when no stop took it first.
    fn release_handle(&self, id: &str) -> bool {
        self.handles.lock().unwrap_or_else(|e| e.into_inner()).remove(id).is_some()
    }

    /// Signals every target to stop, then waits (one shared deadline) for each task to confirm its worker
    /// exited. Never touches the coordinator, so a stop never waits behind a running commit. Only a
    /// confirmed exit shows as "stopped".
    async fn stop_live(&self, targets: Vec<(String, ManagedHandle)>) -> StopReport {
        for (id, handle) in &targets {
            self.update_status(id, |s| s.phase = "stopping".into());
            let _ = handle.stop.send(true);
        }
        let deadline = tokio::time::Instant::now() + STOP_CONFIRM_BOUND;
        let mut report = StopReport::default();
        for (id, handle) in targets {
            let confirmed = matches!(tokio::time::timeout_at(deadline, handle.exited).await, Ok(Ok(true)));
            let mut uploaded = 0;
            self.update_status(&id, |s| {
                s.phase = if confirmed { "stopped" } else { "failed" }.into();
                s.error = (!confirmed).then(|| UNCONFIRMED_STOP.to_string());
                s.download_speed_bps = 0;
                s.upload_speed_bps = 0;
                s.live_peers = 0;
                uploaded = s.uploaded_bytes;
            });
            report.targets.push((id, uploaded, confirmed));
        }
        report
    }

    /// Enforces `SecurityProfile` + `offlineSessionEnforced` changes immediately (`NET-02`, `SM-03`):
    /// live transfers the new policy forbids stop first, then the coordinator records the change.
    pub async fn sync_policy(&self, data_dir: &Path, profile: SecurityProfile, offline_session_enforced: bool) -> Result<PolicySyncOutcome, String> {
        let disallow_https = offline_session_enforced || matches!(profile, SecurityProfile::AnonCloud);
        let disallow_p2p = offline_session_enforced || !matches!(profile, SecurityProfile::PrivateCloud);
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
        let report = self.stop_live(self.take_handles(|id| to_revoke.iter().any(|r| r == id))).await;
        let (policy_epoch, revoked_jobs, revoked_shares) = self.with_coordinator(data_dir, |coord| {
            let ended = settle_stopped(coord, &report, REVOKED_BY_POLICY)?;
            let (epoch, jobs, shares) = coord.sync_policy(profile, offline_session_enforced)?;
            Ok((epoch, jobs, ended.into_iter().chain(shares).collect()))
        }).map_err(|e| e.to_string())?;
        let stopped_live = report.result()?;
        Ok(PolicySyncOutcome { policy_epoch, revoked_jobs, revoked_shares, stopped_live })
    }

    /// Deletes a stopped job's private staging directory through this process's owner.
    pub fn discard_staging(&self, data_dir: &Path, job_id: &str) -> Result<bool, CoordinatorError> {
        self.with_coordinator(data_dir, |coord| coord.discard_staging(job_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::coordinator::{LeaseKind, TransferJobPhase, TransferJobRecord};

    /// Registers a live transfer whose task is stuck in a request that never answers, as a worker's stats
    /// call can be. The task notes when it is told to stop, then confirms its exit only when `confirms`.
    fn spawn_stuck_task(mgr: &ShareRuntimeManager, id: &str, confirms: bool) -> Arc<AtomicBool> {
        let (handle, TaskSignals { mut stop, exited }) = live_signals();
        mgr.handles.lock().unwrap().insert(id.into(), handle);
        let told = Arc::new(AtomicBool::new(false));
        let noted = told.clone();
        tokio::spawn(async move {
            assert!(unless_stopped(&mut stop, std::future::pending::<()>()).await.is_none());
            noted.store(true, Ordering::SeqCst);
            if confirms {
                let _ = exited.send(true);
            } else {
                let _held = exited;
                std::future::pending::<()>().await;
            }
        });
        told
    }

    fn live_status(id: &str, kind: &str) -> LiveTransferStatus {
        LiveTransferStatus {
            id: id.into(), kind: kind.into(), repo_id: "org/live".into(), selection: None, install_id: None,
            infohash_v1: "d".repeat(40), infohash_v2: None,
            phase: if kind == "seed" { "seeding" } else { "downloading" }.into(),
            downloaded_bytes: 0, uploaded_bytes: 0, total_bytes: 1000, live_peers: 2,
            download_speed_bps: 10, upload_speed_bps: 10, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn state_machine_invariants_anon_cloud_stops_https_and_clean_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = Arc::new(ShareRuntimeManager::default());

        mgr.upsert_status(LiveTransferStatus {
            id: "job-https".into(), kind: "download-https".into(), repo_id: "Qwen/Qwen3-0.6B".into(),
            selection: None, install_id: None, infohash_v1: "a".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 100, uploaded_bytes: 0, total_bytes: 1000, live_peers: 0,
            download_speed_bps: 50, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        mgr.upsert_status(LiveTransferStatus {
            id: "job-p2p".into(), kind: "download-p2p".into(), repo_id: "org/p2p".into(),
            selection: None, install_id: None, infohash_v1: "b".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 200, uploaded_bytes: 0, total_bytes: 2000, live_peers: 3,
            download_speed_bps: 100, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        mgr.upsert_status(LiveTransferStatus {
            id: "job-done".into(), kind: "download-https".into(), repo_id: "org/done".into(),
            selection: None, install_id: Some("inst-done".into()), infohash_v1: "c".repeat(40), infohash_v2: None, phase: "completed".into(),
            downloaded_bytes: 500, uploaded_bytes: 0, total_bytes: 500, live_peers: 0,
            download_speed_bps: 0, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        let told_https = spawn_stuck_task(&mgr, "job-https", true);
        let told_p2p = spawn_stuck_task(&mgr, "job-p2p", true);
        assert_eq!(mgr.telemetry_flags(), (true, true, false));

        let stopped_local = mgr.sync_policy(tmp.path(), SecurityProfile::LocalOnly, false).await.unwrap().stopped_live;
        assert_eq!(stopped_local, 1);
        assert!(told_p2p.load(Ordering::SeqCst));
        assert!(!told_https.load(Ordering::SeqCst));
        assert_eq!(mgr.telemetry_flags(), (true, false, false));

        let stopped_anon = mgr.sync_policy(tmp.path(), SecurityProfile::AnonCloud, false).await.unwrap().stopped_live;
        assert_eq!(stopped_anon, 1);
        assert!(told_https.load(Ordering::SeqCst));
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

    const STAGED_FILES: [(&str, &[u8]); 2] = [("LICENSE", b"Apache-2.0"), ("model.gguf", &[7u8; 40_000])];

    /// An offline verified package built like `pack_local_dir_for_sharing` builds one.
    fn offline_package(license: &str) -> OpenFaceVerifiedPackage {
        let packed = crate::openface::pack_openface_hybrid_bytes("org--poll-demo@111111111111", &STAGED_FILES, Some(16_384), &[], &[]).unwrap();
        let entry: OpenFaceCatalogEntry = serde_json::from_value(serde_json::json!({ "manifest": {
            "schema_version": crate::openface::OPENFACE_SCHEMA_VERSION, "repo_id": "org/poll-demo", "repo_type": "model",
            "revision": "1".repeat(40), "license": license, "total_size_bytes": packed.total_bytes,
            "piece_length": packed.piece_length, "infohash_v1": packed.infohash_v1, "infohash_v2": packed.infohash_v2,
            "magnet_uri": packed.magnet_uri, "files": packed.files,
            "security": { "status": "safe", "has_pickle_files": false }, "created_at": Utc::now(),
        }, "has_torrent_blob": true })).unwrap();
        build_verified_package_from_parts(crate::openface::DEFAULT_OPENFACE_MIRROR, entry, packed.torrent_bytes).unwrap()
    }

    fn start_https_job(mgr: &ShareRuntimeManager, data_dir: &Path, pkg: &OpenFaceVerifiedPackage) -> TransferJobRecord {
        mgr.with_coordinator(data_dir, |c| {
            c.sync_policy(SecurityProfile::PrivateCloud, false)?;
            let plan = c.plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), pkg.audited.trust_badge, None, false)?;
            c.start_install_job("poll-job", &plan, ModelTransferSource::HttpsProvisioning, 1 << 30, false, 3600)
        }).unwrap()
    }

    fn write_staged_files(staging_dir: &Path) {
        for (path, data) in STAGED_FILES { fs::write(staging_dir.join(path), data).unwrap(); }
    }

    #[test]
    fn status_polling_does_not_disturb_a_download_and_completion_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = offline_package("Apache-2.0");
        let mgr = ShareRuntimeManager::default();
        let job = start_https_job(&mgr, tmp.path(), &pkg);
        for _ in 0..3 {
            let snap = mgr.snapshot(tmp.path()).unwrap();
            assert_eq!(snap.coordinator.jobs[&job.job_id].phase, TransferJobPhase::Downloading);
            assert!(snap.coordinator.leases.contains_key(&format!("lease-job-{}", job.job_id)));
        }
        write_staged_files(&job.staging_dir);
        let inst = mgr.commit_verified_package(tmp.path(), &job.job_id, &pkg).unwrap();
        let snap = mgr.snapshot(tmp.path()).unwrap();
        assert_eq!(snap.coordinator.jobs[&job.job_id].phase, TransferJobPhase::Completed);
        assert!(snap.coordinator.installs.contains_key(&inst.install_id));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn policy_change_stops_live_transfers_while_the_coordinator_is_busy() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = Arc::new(ShareRuntimeManager::default());
        mgr.with_coordinator(tmp.path(), |c| c.sync_policy(SecurityProfile::PrivateCloud, false)).unwrap();
        mgr.upsert_status(LiveTransferStatus {
            id: "job-p2p".into(), kind: "download-p2p".into(), repo_id: "org/p2p".into(),
            selection: None, install_id: None, infohash_v1: "b".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 200, uploaded_bytes: 0, total_bytes: 2000, live_peers: 3,
            download_speed_bps: 100, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        let told = spawn_stuck_task(&mgr, "job-p2p", true);

        // Another thread holds the coordinator, as a commit hashing a large download does.
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = {
            let (mgr, dir) = (mgr.clone(), tmp.path().to_path_buf());
            std::thread::spawn(move || mgr.with_coordinator(&dir, |_| {
                held_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            }))
        };
        held_rx.recv().unwrap();

        let sync = {
            let (mgr, dir) = (mgr.clone(), tmp.path().to_path_buf());
            tokio::spawn(async move { mgr.sync_policy(&dir, SecurityProfile::LocalOnly, false).await })
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while mgr.telemetry_flags() != (false, false, false) {
            assert!(std::time::Instant::now() < deadline, "the live transfer must stop without waiting for the coordinator");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(told.load(Ordering::SeqCst));
        assert_eq!(mgr.statuses.lock().unwrap()["job-p2p"].phase, "stopped");
        assert!(!sync.is_finished(), "recording the change still waits for the coordinator");

        release_tx.send(()).unwrap();
        holder.join().unwrap().unwrap();
        let outcome = sync.await.unwrap().unwrap();
        assert_eq!(outcome.stopped_live, 1);
        assert_eq!(mgr.snapshot(tmp.path()).unwrap().coordinator.security_profile, SecurityProfile::LocalOnly);
    }

    #[test]
    fn a_second_manager_can_read_but_not_change() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = offline_package("Apache-2.0");
        let first = ShareRuntimeManager::default();
        let job = start_https_job(&first, tmp.path(), &pkg);

        // A second manager stands in for a second process: its owner lock conflicts with the first.
        let second = ShareRuntimeManager::default();
        assert_eq!(second.snapshot(tmp.path()).unwrap().coordinator.jobs[&job.job_id].phase, TransferJobPhase::Downloading);
        assert!(matches!(second.discard_staging(tmp.path(), &job.job_id), Err(CoordinatorError::OwnedElsewhere(_))));
        assert!(job.staging_dir.is_dir());

        write_staged_files(&job.staging_dir);
        let inst = first.commit_verified_package(tmp.path(), &job.job_id, &pkg).unwrap();
        let seen = second.snapshot(tmp.path()).unwrap().coordinator;
        assert_eq!(seen.jobs[&job.job_id].phase, TransferJobPhase::Completed);
        assert!(seen.installs.contains_key(&inst.install_id));
    }

    /// Commits `pkg` through a fresh HTTPS job, as a finished download does.
    fn commit_package(mgr: &ShareRuntimeManager, data_dir: &Path, pkg: &OpenFaceVerifiedPackage) -> CommittedInstallRecord {
        let job = start_https_job(mgr, data_dir, pkg);
        write_staged_files(&job.staging_dir);
        mgr.commit_verified_package(data_dir, &job.job_id, pkg).unwrap()
    }

    fn authorize(mgr: &ShareRuntimeManager, data_dir: &Path, install_id: &str) -> Result<(CommittedInstallRecord, ActiveShareRecord), CoordinatorError> {
        mgr.authorize_share(data_dir, install_id, None, true, SecurityProfile::PrivateCloud, false)
    }

    /// The journal's share records and seed leases.
    fn seed_records(data_dir: &Path) -> (usize, usize) {
        let journal = ModelDistributionCoordinator::read_journal(data_dir).unwrap();
        (journal.shares.len(), journal.leases.values().filter(|l| l.kind == LeaseKind::ActiveSeed).count())
    }

    #[test]
    fn sharing_is_authorised_only_from_the_stored_permission() {
        let mgr = ShareRuntimeManager::default();
        let permissive = offline_package("Apache-2.0");

        // Committing a permissive package stores its permission; authorising starts the share and its seed
        // lease before any worker exists.
        let shared = tempfile::tempdir().unwrap();
        let inst = commit_package(&mgr, shared.path(), &permissive);
        let stored = mgr.with_coordinator(shared.path(), |c| c.load_share_permission(&inst)).unwrap();
        assert_eq!((stored.artifact, stored.rights), (permissive.artifact.clone(), permissive.rights.clone()));
        let (_, share) = authorize(&mgr, shared.path(), &inst.install_id).unwrap();
        let journal = ModelDistributionCoordinator::read_journal(shared.path()).unwrap();
        assert_eq!(journal.shares[&share.share_id].state, SharingState::Active);
        assert!(journal.leases.contains_key(&format!("lease-seed-{}", share.share_id)));
        assert!(mgr.handles.lock().unwrap().is_empty());

        // A download-only package (restricted licence) is refused and leaves no share or seed lease.
        let restricted = tempfile::tempdir().unwrap();
        let download_only = commit_package(&mgr, restricted.path(), &offline_package("other"));
        assert!(matches!(authorize(&mgr, restricted.path(), &download_only.install_id), Err(CoordinatorError::RightsDenied(_))));
        assert_eq!(seed_records(restricted.path()), (0, 0));

        // An install with no stored permission is refused, although its compat sidecar names a permissive licence.
        let unrecorded = tempfile::tempdir().unwrap();
        let bare = commit_package(&mgr, unrecorded.path(), &permissive);
        fs::remove_dir_all(unrecorded.path().join("model-share/rights")).unwrap();
        assert!(unrecorded.path().join(format!("model-share/metainfo/{}.modeltorrent.json", bare.install_id)).is_file());
        assert!(matches!(authorize(&mgr, unrecorded.path(), &bare.install_id), Err(CoordinatorError::RightsDenied(_))));
        assert_eq!(seed_records(unrecorded.path()), (0, 0));
    }

    #[test]
    fn a_share_ends_at_its_byte_budget_or_its_time_limit_and_not_before() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = ShareRuntimeManager::default();
        let inst = commit_package(&mgr, tmp.path(), &offline_package("Apache-2.0"));
        let started = Utc::now();
        let (_, share) = authorize(&mgr, tmp.path(), &inst.install_id).unwrap();
        assert_eq!(share.byte_budget, SHARE_BYTE_BUDGET);
        let ttl = chrono::Duration::hours(SHARE_TTL_HOURS as i64);
        assert!(share.expires_at >= started + ttl && share.expires_at <= Utc::now() + ttl);

        let before_expiry = share.expires_at - chrono::Duration::seconds(1);
        assert_eq!(share.limit_reached(SHARE_BYTE_BUDGET - 1, before_expiry), None);
        let at_budget = share.limit_reached(SHARE_BYTE_BUDGET, started);
        let at_expiry = share.limit_reached(0, share.expires_at);
        assert!(at_budget.is_some() && at_expiry.is_some() && at_budget != at_expiry);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_a_share_ends_it_once_with_its_uploaded_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = Arc::new(ShareRuntimeManager::default());
        let inst = commit_package(&mgr, tmp.path(), &offline_package("Apache-2.0"));
        let (_, share) = authorize(&mgr, tmp.path(), &inst.install_id).unwrap();
        mgr.upsert_status(LiveTransferStatus { uploaded_bytes: 4_321, ..live_status(&share.share_id, "seed") });
        spawn_stuck_task(&mgr, &share.share_id, true);

        assert_eq!(mgr.stop_transfers(tmp.path(), Some(&share.share_id)).await, Ok(1));
        let ended = ModelDistributionCoordinator::read_journal(tmp.path()).unwrap().shares[&share.share_id].clone();
        assert_eq!((ended.state, ended.bytes_uploaded, ended.pause_reasons.len()), (SharingState::Stopped, 4_321, 1));
        assert_eq!(seed_records(tmp.path()), (1, 0));
        assert!(!mgr.with_coordinator(tmp.path(), |c| c.end_share(&share.share_id, 9, STOPPED_REASON)).unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_abandons_a_pending_request_and_reports_an_unconfirmed_exit_within_its_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = Arc::new(ShareRuntimeManager::default());
        for id in ["job-stuck", "job-confirms", "job-silent-a", "job-silent-b"] {
            mgr.upsert_status(live_status(id, "download-p2p"));
        }

        // A task stuck in a request that never answers stops at once and shows as stopped.
        let stuck = spawn_stuck_task(&mgr, "job-stuck", true);
        let t0 = std::time::Instant::now();
        assert_eq!(mgr.stop_transfers(tmp.path(), Some("job-stuck")).await, Ok(1));
        assert!(t0.elapsed() < Duration::from_secs(1), "stop waited {:?}", t0.elapsed());
        assert!(stuck.load(Ordering::SeqCst));
        let status = mgr.statuses.lock().unwrap()["job-stuck"].clone();
        assert_eq!((status.phase.as_str(), status.error), ("stopped", None));

        // Every target is told first and all share one bound: two tasks that never confirm cost one bound, not two.
        let confirms = spawn_stuck_task(&mgr, "job-confirms", true);
        let silent = [spawn_stuck_task(&mgr, "job-silent-a", false), spawn_stuck_task(&mgr, "job-silent-b", false)];
        let t0 = std::time::Instant::now();
        let refused = mgr.stop_transfers(tmp.path(), None).await.unwrap_err();
        let waited = t0.elapsed();
        assert!(waited >= STOP_CONFIRM_BOUND && waited < STOP_CONFIRM_BOUND + Duration::from_millis(500), "stop waited {waited:?}");
        assert!(confirms.load(Ordering::SeqCst) && silent.iter().all(|t| t.load(Ordering::SeqCst)));
        assert!(refused.contains("job-silent-a") && refused.contains("job-silent-b") && !refused.contains("job-confirms"));
        let statuses = mgr.statuses.lock().unwrap();
        assert_eq!(statuses["job-confirms"].phase, "stopped");
        assert!(["job-silent-a", "job-silent-b"].iter().all(|id| statuses[*id].phase == "failed" && statuses[*id].error.is_some()));
        assert!(mgr.handles.lock().unwrap().is_empty());
    }
}
