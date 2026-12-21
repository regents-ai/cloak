//! Unified live runtime manager for OpenFace + ModelTorrent verified HTTPS pulls,
//! confined `cloak-share-worker` verified-first P2P downloads (`disable-upload`),
//! and separately authorized read-only swarm seeding with bounded stop confirmation.

use std::collections::{BTreeMap, BTreeSet};
use std::collections::btree_map::Entry;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use cloak_core::{
    ComputeArbiterInput, DEFAULT_MODEL_SEEDING_UPLOAD_BPS, MemoryPressureLevel,
    ModelTransferSource, SecurityProfile, check_model_transfer_allowed,
    evaluate_compute_arbitration, local_weight_search_roots,
    local_models_studio::{
        ExecutionProfile, ModelArtifact, PinnedArtifactStore, PinnedArtifactStoreData,
        inspect_local_gguf_file, inspect_local_mlx_dir, is_apple_silicon_host,
    },
};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use crate::bencode::ParsedTorrentV1;
use crate::coordinator::{
    ActiveShareRecord, CommittedInstallRecord, CoordinatorError, CoordinatorJournal, DataDirFsProbe,
    ModelDistributionCoordinator, REVOKED_BY_POLICY, SharingState,
};
use crate::fastfetch::{FastFetchProgress, FastFetchSources, download_files_fastfetch};
use crate::mcp::{SwarmDownloadProposal, list_swarm_proposals};
use crate::nostrface::{
    NostrFacePackageRequest, build_nostrface_verified_package_from_parts,
    build_nostrface_webseed_package_from_event, merged_trackers, validate_nostrface_api_url_with_tor,
};
use crate::openface::{
    ControlPlaneContext, OPENFACE_DEFAULT_TRACKERS, OpenFaceCatalogEntry, OpenFaceError,
    OpenFaceManifest, OpenFaceSecurityAudit, OpenFaceSelection, OpenFaceSourceRecord,
    OpenFaceVerifiedPackage, PACKING_VERSION_V1_1, PackingProfile,
    build_verified_package_from_parts, canonical_repo_name, check_control_plane_policy,
    collect_local_dir_for_packing_with_options, fetch_openface_verified_package_with_options,
    is_runnable_gguf_weight_path, mirror_url_is_tor_onion,
    pack_openface_hybrid_files_with_profile,
};
use crate::pirateface::{PirateFacePackageRequest, fetch_pirateface_verified_package};
use crate::sandbox::{WorkerSandboxPosture, probe_worker_sandbox_posture};
use crate::serverless::{NOSTRFACE_OFFICIAL_PUBKEY_HEX, NostrEventRaw, VerifiedNostrFaceEvent, verify_nostrface_event_struct};
use crate::snapshot::{SnapshotSyncResult, snapshot_local_status, verified_manifests_in_local_snapshot};
use crate::storage_interop::{
    CrossSeedIngestResult, CrossSeedMatchedFile, stage_cross_seed_package,
};
use crate::transport::{
    RqbitTransport, TorrentTransferStats, TransferMode, TransferSessionSpec, TransportCapabilities,
};
use crate::worker_ipc::{
    WorkerClientHandle, WorkerIpcError, WorkerIpcRequest, WorkerIpcResponse, WorkerLaunchConfig,
    launch_confined_worker, resolve_share_worker_binary,
};

const MAX_RETAINED_TERMINAL_STATUSES: usize = 24;

// Conservative preset baseline (1 MiB/s, 10 GiB, 24 h); default Polite preset is 5 MiB/s, 25 GiB, 72 h.
const SHARE_TTL_HOURS: u64 = 24;
const SHARE_BYTE_BUDGET: u64 = 10 << 30;
const HYBRID_P2P_WARMUP_SECS: u64 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadTransportMode {
    #[default]
    HttpsOnly,
    P2pConfined,
    AutoHybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SeedingPolicyPreset {
    Conservative,
    Polite,
    Contributor,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedingPolicyConfig {
    pub preset: SeedingPolicyPreset,
    pub upload_cap_bps: u64,
    pub byte_budget: u64,
    pub ttl_hours: u64,
    #[serde(default = "default_true_flag")]
    pub pause_on_battery: bool,
    #[serde(default = "default_true_flag")]
    pub pause_when_active: bool,
    #[serde(default)]
    pub auto_rescue_endangered: bool,
    #[serde(default = "default_storage_budget")]
    pub storage_budget_bytes: u64,
}

fn default_true_flag() -> bool { true }
fn default_storage_budget() -> u64 { 50 << 30 }

impl Default for SeedingPolicyConfig {
    fn default() -> Self {
        Self::for_preset(SeedingPolicyPreset::Polite)
    }
}

impl SeedingPolicyConfig {
    pub fn for_preset(preset: SeedingPolicyPreset) -> Self {
        match preset {
            SeedingPolicyPreset::Conservative => Self {
                preset,
                upload_cap_bps: 1 << 20,
                byte_budget: SHARE_BYTE_BUDGET,
                ttl_hours: SHARE_TTL_HOURS,
                pause_on_battery: true,
                pause_when_active: true,
                auto_rescue_endangered: false,
                storage_budget_bytes: 25 << 30,
            },
            SeedingPolicyPreset::Polite => Self {
                preset,
                upload_cap_bps: 5 << 20,
                byte_budget: 25 << 30,
                ttl_hours: 72,
                pause_on_battery: true,
                pause_when_active: true,
                auto_rescue_endangered: false,
                storage_budget_bytes: 50 << 30,
            },
            SeedingPolicyPreset::Contributor => Self {
                preset,
                upload_cap_bps: 20 << 20,
                byte_budget: 100 << 30,
                ttl_hours: 168,
                pause_on_battery: true,
                pause_when_active: false,
                auto_rescue_endangered: false,
                storage_budget_bytes: 150 << 30,
            },
            SeedingPolicyPreset::Custom => Self {
                preset,
                upload_cap_bps: DEFAULT_MODEL_SEEDING_UPLOAD_BPS,
                byte_budget: 25 << 30,
                ttl_hours: 72,
                pause_on_battery: true,
                pause_when_active: true,
                auto_rescue_endangered: false,
                storage_budget_bytes: 50 << 30,
            },
        }
    }

    pub fn normalized(mut self) -> Self {
        if self.preset != SeedingPolicyPreset::Custom {
            let base = Self::for_preset(self.preset);
            self.upload_cap_bps = base.upload_cap_bps;
            self.byte_budget = base.byte_budget;
            self.ttl_hours = base.ttl_hours;
        }
        self.upload_cap_bps = self.upload_cap_bps.clamp(64 * 1024, 256 * 1024 * 1024);
        self.byte_budget = self.byte_budget.clamp(512 << 20, 2 << 40);
        self.ttl_hours = self.ttl_hours.clamp(1, 24 * 30);
        self.storage_budget_bytes = self.storage_budget_bytes.clamp(1 << 30, 8 << 40);
        self
    }
}

fn seeding_policy_path(data_dir: &Path) -> PathBuf {
    data_dir.join("model-share/seeding-policy.json")
}

pub fn load_seeding_policy(data_dir: &Path) -> SeedingPolicyConfig {
    let path = seeding_policy_path(data_dir);
    fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<SeedingPolicyConfig>(&b).ok())
        .map(SeedingPolicyConfig::normalized)
        .unwrap_or_default()
}

pub fn save_seeding_policy(data_dir: &Path, cfg: SeedingPolicyConfig) -> Result<SeedingPolicyConfig, String> {
    let clean = cfg.normalized();
    let path = seeding_policy_path(data_dir);
    if let Some(parent) = path.parent() {
        cloak_core::storage::make_owner_only_dir(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
    cloak_core::storage::write_owner_only_atomically(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(clean)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptInstallForChatResult {
    pub install_id: String,
    pub format: String,
    pub runtime_path: String,
    pub activated: bool,
    pub artifact: ModelArtifact,
    pub store: PinnedArtifactStoreData,
}

/// 1-click Adopt & Run: inspects a committed, SHA-256-verified Cloak Swarm bundle inside
/// `runtime-views/<install_id>/` (GGUF or MLX), pins it into Cloak's `PinnedArtifactStore` with
/// verified provenance, and optionally sets it active for Local Chat & `:8742` coding agents.
pub fn adopt_install_for_local_chat(
    data_dir: &Path,
    install_id: &str,
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
    set_active: bool,
) -> Result<AdoptInstallForChatResult, String> {
    let journal = ModelDistributionCoordinator::read_journal(data_dir).map_err(|e| e.to_string())?;
    let inst = journal
        .installs
        .get(install_id.trim())
        .ok_or_else(|| format!("Committed bundle '{install_id}' was not found on this device."))?;
    let view_dir = &inst.runtime_view_dir;
    if !view_dir.is_dir() {
        return Err("Bundle runtime directory is missing. Re-install the bundle to restore it.".into());
    }

    let mut ggufs: Vec<(PathBuf, u64, String)> = Vec::new();
    let mut has_config_json = false;
    let mut has_safetensors = false;
    for f in &inst.files {
        let lower = f.path.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or(&lower);
        let full = view_dir.join(&f.path);
        let Ok(meta) = fs::symlink_metadata(&full) else { continue };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != f.size_bytes {
            continue;
        }
        if base == "config.json" {
            has_config_json = true;
        }
        if lower.ends_with(".safetensors") {
            has_safetensors = true;
        }
        if is_runnable_gguf_weight_path(&f.path) {
            ggufs.push((full, f.size_bytes, f.path.clone()));
        }
    }

    // Filter out incomplete split GGUF families so we never pin/activate a broken multi-shard model.
    let mut split_counts: BTreeMap<(String, usize), BTreeSet<usize>> = BTreeMap::new();
    for (_, _, rel) in &ggufs {
        if let Some((stem, idx, total)) = crate::openface::parse_gguf_shard_family(rel) {
            split_counts.entry((stem, total)).or_default().insert(idx);
        }
    }
    let complete_ggufs: Vec<(PathBuf, u64, String)> = ggufs
        .into_iter()
        .filter(|(_, _, rel)| match crate::openface::parse_gguf_shard_family(rel) {
            Some((stem, _, total)) => {
                total > 0
                    && split_counts
                        .get(&(stem, total))
                        .is_some_and(|s| s.len() == total && (1..=total).all(|i| s.contains(&i)))
            }
            None => true,
        })
        .collect();

    let (mut artifact, format, runtime_path) = if !complete_ggufs.is_empty() {
        let mut sorted = complete_ggufs;
        // Prefer shard 00001-of-NNNNN if split GGUF, otherwise largest runnable GGUF weight.
        sorted.sort_by(|a, b| {
            let a_first = crate::openface::parse_gguf_shard_family(&a.2).is_some_and(|(_, i, _)| i == 1);
            let b_first = crate::openface::parse_gguf_shard_family(&b.2).is_some_and(|(_, i, _)| i == 1);
            b_first.cmp(&a_first).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2))
        });
        let target = sorted[0].0.clone();
        let art = inspect_local_gguf_file(&target, host_ram_bytes, host_free_disk_bytes)
            .map_err(|e| e.to_string())?;
        (art, "gguf".to_string(), target.to_string_lossy().into_owned())
    } else if has_config_json && has_safetensors {
        let art = inspect_local_mlx_dir(view_dir, is_apple_silicon_host(), host_ram_bytes, host_free_disk_bytes)
            .map_err(|e| e.to_string())?;
        (art, "mlx".to_string(), view_dir.to_string_lossy().into_owned())
    } else {
        return Err("This bundle does not contain a runnable GGUF file or MLX safetensors snapshot for local chat.".into());
    };

    if let Some(repo) = inst.repo_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        artifact.display_name = repo.to_string();
    }
    artifact.files_verified = true;

    let mut store = PinnedArtifactStore::open(data_dir);
    let backend = cloak_core::model_matrix::backend_wire_name(cloak_core::models::detect_gpu_backend());
    let profile = ExecutionProfile::default_for_artifact(&artifact, "openface-swarm", backend);
    store
        .pin_side_by_side(artifact.clone(), profile)
        .map_err(|e| e.to_string())?;
    let mut activated = false;
    if set_active {
        store
            .set_active(Some(artifact.artifact_id.clone()))
            .map_err(|e| e.to_string())?;
        activated = true;
    }
    Ok(AdoptInstallForChatResult {
        install_id: inst.install_id.clone(),
        format,
        runtime_path,
        activated,
        artifact,
        store: store.data,
    })
}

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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_patterns: Vec<String>,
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

impl LiveTransferStatus {
    fn new(id: String, kind: &str, repo_id: String, phase: &str) -> Self {
        Self {
            id, kind: kind.into(), repo_id, install_id: None, selection: None,
            include_patterns: Vec::new(),
            infohash_v1: String::new(), infohash_v2: None, phase: phase.into(),
            downloaded_bytes: 0, uploaded_bytes: 0, total_bytes: 0, live_peers: 0,
            download_speed_bps: 0, upload_speed_bps: 0, upload_cap_bps: None,
            error: None, updated_at: Utc::now(),
        }
    }
}

async fn start_worker_session(
    handle: &mut WorkerClientHandle,
    job_id: &str,
    spec: TransferSessionSpec,
    stop: &mut watch::Receiver<bool>,
    cancel_msg: &str,
    unexpected_msg: &str,
) -> Result<(), String> {
    let start = WorkerIpcRequest::StartSession { nonce: handle.nonce().to_string(), job_id: job_id.to_string(), spec };
    match unless_stopped(stop, handle.send_request(&start)).await {
        None => Err(cancel_msg.into()),
        Some(Ok(WorkerIpcResponse::SessionStarted { .. })) => Ok(()),
        Some(Ok(WorkerIpcResponse::Error { code, message })) => Err(format!("{code}: {message}")),
        Some(Err(e)) => Err(e.to_string()),
        Some(Ok(_)) => Err(unexpected_msg.into()),
    }
}

enum WorkerPoll { Stopped, Tick(Option<TorrentTransferStats>), Error(String) }

async fn poll_worker_stats(
    handle: &mut WorkerClientHandle,
    req: &WorkerIpcRequest,
    interval: Duration,
    stop: &mut watch::Receiver<bool>,
) -> WorkerPoll {
    let tick = unless_stopped(stop, async {
        tokio::time::sleep(interval).await;
        handle.send_request(req).await
    });
    match tick.await {
        None => WorkerPoll::Stopped,
        Some(Ok(WorkerIpcResponse::Stats { stats })) => WorkerPoll::Tick(stats),
        Some(Ok(WorkerIpcResponse::Error { code, message })) => WorkerPoll::Error(format!("{code}: {message}")),
        Some(Err(e)) => WorkerPoll::Error(e.to_string()),
        Some(Ok(_)) => WorkerPoll::Tick(None),
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_probe: Option<DataDirFsProbe>,
    pub seeding_policy: SeedingPolicyConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_info: Option<SnapshotSyncResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_proposals: Vec<SwarmDownloadProposal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicySyncOutcome {
    pub policy_epoch: u64,
    pub revoked_jobs: Vec<String>,
    pub revoked_shares: Vec<String>,
    pub stopped_live: usize,
}

/// Request options for starting an OpenFace verified HTTPS or confined P2P download.
#[derive(Debug, Clone)]
pub struct OpenFaceDownloadRequest {
    pub data_dir: PathBuf,
    pub selection: OpenFaceSelection,
    pub include_patterns: Vec<String>,
    pub use_p2p: bool,
    pub transport_mode: Option<DownloadTransportMode>,
    pub allow_dht: bool,
    pub tor_socks_proxy: Option<String>,
    pub via_tor: bool,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub explicit_p2p_consent: bool,
}

/// Request options for starting a Pirate Face verified HTTPS or confined P2P download.
#[derive(Debug, Clone)]
pub struct PirateFaceDownloadRequest {
    pub data_dir: PathBuf,
    pub api_base: Option<String>,
    pub repo_id: String,
    pub quant: Option<String>,
    pub include_patterns: Vec<String>,
    pub license_hint: Option<String>,
    pub expected_revision: Option<String>,
    pub expected_infohash: Option<String>,
    pub expected_manifest_fingerprint: Option<String>,
    pub use_p2p: bool,
    pub transport_mode: Option<DownloadTransportMode>,
    pub allow_dht: bool,
    pub tor_socks_proxy: Option<String>,
    pub via_tor: bool,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub explicit_p2p_consent: bool,
}

// Only Rust callers can pass the verifier's typed result directly. Wire input needs
// the original signed event, since its derived inventory no longer contains the signature.
fn signed_nostrface_event<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<VerifiedNostrFaceEvent>, D::Error> {
    Option::<NostrEventRaw>::deserialize(deserializer)?.map(|raw| {
        verify_nostrface_event_struct(&raw, &[NOSTRFACE_OFFICIAL_PUBKEY_HEX], Utc::now().timestamp())
            .map_err(serde::de::Error::custom)
    }).transpose()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NostrFaceDownloadRequest {
    #[serde(default, deserialize_with = "signed_nostrface_event")]
    pub preverified_event: Option<VerifiedNostrFaceEvent>,
    pub data_dir: PathBuf,
    pub api_base: Option<String>,
    pub repo_id: String,
    pub include_patterns: Vec<String>,
    pub expected_revision: Option<String>,
    pub expected_infohash_v2: Option<String>,
    pub use_p2p: bool,
    pub transport_mode: Option<DownloadTransportMode>,
    pub allow_dht: bool,
    pub tor_socks_proxy: Option<String>,
    pub via_tor: bool,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub explicit_p2p_consent: bool,
}

struct MetadataStage {
    dir: PathBuf,
    worker: Option<WorkerClientHandle>,
}

impl MetadataStage {
    fn create(data_dir: &Path, id: Uuid) -> Result<Self, OpenFaceError> {
        let root = data_dir.join("model-share/staging");
        let dir = root.join(format!("magnet-{}", id.simple()));
        cloak_core::storage::reject_symlink_path(&root)
            .and_then(|()| fs::create_dir_all(&root))
            .and_then(|()| fs::create_dir(&dir))
            .map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let stage = Self { dir, worker: None };
        cloak_core::storage::make_owner_only_dir(&stage.dir).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        Ok(stage)
    }

    async fn resolve(
        &mut self,
        job_id: &str,
        event: &VerifiedNostrFaceEvent,
        allow_dht: bool,
        hybrid: bool,
    ) -> Result<Option<Vec<u8>>, OpenFaceError> {
        let worker_bin = resolve_share_worker_binary(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| OpenFaceError::Transfer("The confined download worker is unavailable.".into()))?;
        let handle = launch_confined_worker(WorkerLaunchConfig {
            worker_bin,
            job_id: job_id.into(),
            writable_staging_dir: Some(self.dir.clone()),
            readonly_seed_dir: None,
        }).await.map_err(|e| OpenFaceError::Transfer(e.to_string()))?;
        let result = self.worker.insert(handle).resolve_magnet_metadata(
            event.magnet_uri.clone(),
            merged_trackers(event, Vec::new()),
            allow_dht,
            if hybrid { HYBRID_P2P_WARMUP_SECS } else { 60 },
        ).await;
        match result {
            Ok((bytes, hash)) if hash.eq_ignore_ascii_case(&event.infohash_v1) => Ok(Some(bytes)),
            Ok(_) => Err(OpenFaceError::VerificationFailed("The magnet hash differs from the listing.".into())),
            Err(WorkerIpcError::MagnetTimeout) if hybrid => Ok(None),
            Err(e) => Err(OpenFaceError::Transfer(e.to_string())),
        }
    }
}

impl Drop for MetadataStage {
    fn drop(&mut self) {
        drop(self.worker.take());
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct VerifiedDownloadStart<'a> {
    transport_mode: Option<DownloadTransportMode>,
    use_p2p: bool,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    explicit_p2p_consent: bool,
    tor_routed: bool,
    dl_label: &'static str,
    cp_label: &'static str,
    repo_id: &'a str,
    infohash_v1: String,
    infohash_v2: Option<String>,
    selection: Option<OpenFaceSelection>,
    include_patterns: &'a [String],
}

struct PreparedDownloadStart {
    id: Uuid,
    eff_profile: SecurityProfile,
    eff_offline: bool,
    effective_mode: DownloadTransportMode,
    source: ModelTransferSource,
    sandbox_enforced: bool,
    status: LiveTransferStatus,
    signals: TaskSignals,
}

impl PreparedDownloadStart {
    fn control_plane<'a>(&self, tor_socks_proxy: Option<&'a str>, via_tor: bool) -> ControlPlaneContext<'a> {
        ControlPlaneContext {
            tor_socks_proxy,
            via_tor,
            profile: self.eff_profile,
            offline_session_enforced: self.eff_offline,
        }
    }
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
    /// Authoritative policy synced by the host; prevents stale transfer-start RPCs from regressing it.
    synced_policy: Mutex<Option<(SecurityProfile, bool)>>,
}

static GLOBAL_SHARE_RUNTIME: OnceLock<Arc<ShareRuntimeManager>> = OnceLock::new();

pub fn global_share_runtime() -> Arc<ShareRuntimeManager> {
    GLOBAL_SHARE_RUNTIME.get_or_init(|| Arc::new(ShareRuntimeManager::default())).clone()
}

pub fn available_volume_bytes(path: &Path) -> Option<u64> {
    let target = path.ancestors().find(|p| p.exists()).unwrap_or(path);
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(target.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0 {
            #[allow(clippy::unnecessary_cast)]
            return Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64));
        }
        None
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free_avail: u64 = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free_avail)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = target;
        None
    }
}

/// Best-effort cross-platform AC-power probe (`Some(false)` = running on battery, `Some(true)` = AC/desktop, `None` = unknown).
fn host_on_ac_power() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/bin/pmset").args(["-g", "batt"]).output().ok()?;
        if !out.status.success() { return None; }
        let txt = String::from_utf8_lossy(&out.stdout);
        if txt.contains("Battery Power") { Some(false) } else if txt.contains("AC Power") { Some(true) } else { None }
    }
    #[cfg(target_os = "linux")]
    {
        let entries = fs::read_dir("/sys/class/power_supply").ok()?;
        let mut saw_battery = false;
        let mut saw_ac_online = false;
        for entry in entries.flatten() {
            let p = entry.path();
            let ty = fs::read_to_string(p.join("type")).unwrap_or_default();
            let kind = ty.trim();
            if kind.eq_ignore_ascii_case("Mains") || kind.eq_ignore_ascii_case("USB") {
                if fs::read_to_string(p.join("online")).unwrap_or_default().trim() == "1" {
                    saw_ac_online = true;
                }
            } else if kind.eq_ignore_ascii_case("Battery") {
                saw_battery = true;
            }
        }
        if saw_ac_online { Some(true) } else if saw_battery { Some(false) } else { Some(true) }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut sps: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemPowerStatus(&mut sps) } == 0 {
            return None;
        }
        match sps.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        None
    }
}

fn seeding_arbiter_for_policy(
    policy: &SeedingPolicyConfig,
    upload_cap_bps: Option<u64>,
    active_model_install: bool,
) -> cloak_core::ComputeArbiterDecision {
    let on_ac_power = if policy.pause_on_battery {
        host_on_ac_power().unwrap_or(true)
    } else {
        true
    };
    let foreground_human_active = policy.pause_when_active && active_model_install;
    evaluate_compute_arbitration(&ComputeArbiterInput {
        host_ram_bytes: 32 << 30,
        free_ram_bytes: 16 << 30,
        memory_pressure: MemoryPressureLevel::Normal,
        foreground_human_active,
        active_coding_turns: 0,
        active_paid_commitments: 0,
        nearest_commitment_deadline_secs: None,
        darkbloom_serving_active: false,
        yukon_sprint_active: false,
        on_ac_power,
        thermal_nominal: true,
        user_idle_secs: 300,
        min_idle_secs_for_yield: 180,
        metered_or_unknown_network: false,
        disk_pressure_high: false,
        requested_upload_cap_bps: upload_cap_bps,
        active_model_install,
    })
}

fn has_conflicting_active_download(
    map: &BTreeMap<String, LiveTransferStatus>,
    repo_id: &str,
    infohash_v1: &str,
    include_patterns: &[String],
) -> bool {
    let ih = infohash_v1.trim();
    map.values().any(|s| {
        s.kind != "seed"
            && is_active_phase(&s.phase)
            && ((!ih.is_empty() && s.infohash_v1.eq_ignore_ascii_case(ih))
                || (s.repo_id.eq_ignore_ascii_case(repo_id) && s.include_patterns == include_patterns))
    })
}

/// Record each stopped share and download job exit confirmation in the coordinator journal.
fn settle_stopped(coord: &mut ModelDistributionCoordinator, report: &StopReport, reason: &str) -> Result<Vec<String>, CoordinatorError> {
    let mut ended = Vec::new();
    for (id, uploaded, confirmed) in &report.targets {
        let outcome = if *confirmed { Ok(reason) } else { Err(UNCONFIRMED_STOP) };
        if coord.journal.shares.contains_key(id) && coord.record_share_stop(id, *uploaded, outcome)? {
            ended.push(id.clone());
        } else if coord.journal.jobs.contains_key(id) {
            let _ = coord.record_job_stop(id, *confirmed, if *confirmed { reason } else { UNCONFIRMED_STOP })?;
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
                "download-hybrid" => { https = true; p2p_dl = true; }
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
        let fs_probe = self.coordinators.try_lock().ok().and_then(|o| o.get(data_dir).map(|c| c.fs_probe().clone()));
        let worker_binary_available = resolve_share_worker_binary(std::env::current_exe().ok().as_deref()).is_some();
        let seeding_policy = load_seeding_policy(data_dir);
        let snapshot_info = snapshot_local_status(data_dir);
        let pending_proposals: Vec<SwarmDownloadProposal> = list_swarm_proposals(data_dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.status == "pending")
            .collect();
        Ok(ShareRuntimeSnapshot {
            posture: probe_worker_sandbox_posture(),
            capabilities: RqbitTransport::capabilities(),
            coordinator: journal,
            live_transfers,
            worker_binary_available,
            seed_blocks,
            fs_probe,
            seeding_policy,
            snapshot_info,
            pending_proposals,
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

    fn enforce_policy_for_start(
        &self,
        caller_profile: SecurityProfile,
        caller_offline: bool,
        source: ModelTransferSource,
        label: &str,
    ) -> Result<(SecurityProfile, bool), String> {
        check_model_transfer_allowed(caller_profile, caller_offline, source, label)?;
        if let Some((synced_profile, synced_offline)) = *self.synced_policy.lock().unwrap_or_else(|e| e.into_inner()) {
            check_model_transfer_allowed(synced_profile, synced_offline, source, label)?;
            return Ok((synced_profile, synced_offline));
        }
        Ok((caller_profile, caller_offline))
    }

    /// Commits an opt-in D10-safe CoW-isolated cross-seed match (`clonefile`/`FICLONE`/atomic copy)
    /// into Cloak's verified bundle store with zero network I/O and strict permissive-SPDX gating.
    pub fn ingest_cross_seed_repo(
        &self,
        data_dir: &Path,
        infohash_v2: &str,
        matched_files: &[CrossSeedMatchedFile],
    ) -> Result<CrossSeedIngestResult, OpenFaceError> {
        let id = Uuid::new_v4();
        let tmp_stage = data_dir
            .join("model-share/staging")
            .join(format!("crossseed-tmp-{}", id.simple()));
        let staged = stage_cross_seed_package(data_dir, &tmp_stage, infohash_v2, matched_files);
        let (pkg, cow_clones, atomic_copies) = match staged {
            Ok(ok) => ok,
            Err(err) => {
                let _ = fs::remove_dir_all(&tmp_stage);
                return Err(err);
            }
        };

        let commit_res = self.with_coordinator(data_dir, |coord| {
            let plan = coord.plan_install(
                &pkg.artifact,
                &pkg.binding,
                Some(&pkg.rights),
                pkg.audited.trust_badge,
                None,
                true,
            )?;
            let avail = available_volume_bytes(data_dir)
                .unwrap_or(plan.required_reservation_bytes.saturating_add(1 << 30));
            let idem = format!("crossseed-{}-{}", pkg.audited.infohash_v1, id.simple());
            let job = coord.start_install_job_with_id(
                id,
                &idem,
                &plan,
                ModelTransferSource::LocalImport,
                avail,
                true,
                3600,
            )?;
            // Promote our isolated CoW staging tree into `job.staging_dir` on the same volume.
            let _ = fs::remove_dir_all(&job.staging_dir);
            if let Err(e) = fs::rename(&tmp_stage, &job.staging_dir) {
                let _ = coord.cancel_job(&job.job_id);
                let _ = coord.discard_staging(&job.job_id);
                return Err(CoordinatorError::StorageIo(e.to_string()));
            }
            if let Err(e) = coord.store_share_permission(&pkg.artifact, &pkg.rights) {
                let _ = coord.cancel_job(&job.job_id);
                let _ = coord.discard_staging(&job.job_id);
                return Err(e);
            }
            let inst = match coord.commit_staged_job(
                &job.job_id,
                &pkg.artifact,
                &pkg.binding,
                &pkg.torrent_bytes,
                None,
            ) {
                Ok(inst) => inst,
                Err(e) => {
                    let _ = coord.cancel_job(&job.job_id);
                    let _ = coord.discard_staging(&job.job_id);
                    return Err(e);
                }
            };
            coord.set_install_metadata(
                &inst.install_id,
                Some(pkg.audited.repo_id.clone()),
                pkg.audited.license.clone(),
            )?;
            Ok(inst)
        });
        let _ = fs::remove_dir_all(&tmp_stage);
        let inst = commit_res.map_err(|e| OpenFaceError::Transfer(e.to_string()))?;
        Ok(CrossSeedIngestResult {
            install_id: inst.install_id,
            repo_id: pkg.audited.repo_id,
            revision: pkg.audited.revision,
            infohash_v1: pkg.audited.infohash_v1,
            files_ingested: inst.files.len(),
            total_bytes: inst.total_bytes,
            cow_clones,
            atomic_copies,
            seeding_eligible: pkg.audited.seeding_eligible,
        })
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
        self.start_openface_download_with_options(OpenFaceDownloadRequest {
            data_dir,
            selection,
            include_patterns: Vec::new(),
            use_p2p,
            transport_mode: None,
            allow_dht,
            tor_socks_proxy: None,
            via_tor: false,
            profile,
            offline_session_enforced,
            explicit_p2p_consent,
        })
        .await
    }

    fn begin_verified_download(
        self: &Arc<Self>,
        start: VerifiedDownloadStart<'_>,
    ) -> Result<PreparedDownloadStart, OpenFaceError> {
        let mode = start.transport_mode.unwrap_or(if start.use_p2p {
            DownloadTransportMode::P2pConfined
        } else {
            DownloadTransportMode::HttpsOnly
        });
        let wants_p2p = matches!(mode, DownloadTransportMode::P2pConfined | DownloadTransportMode::AutoHybrid);
        let source = if wants_p2p {
            ModelTransferSource::P2pDownload
        } else {
            ModelTransferSource::HttpsProvisioning
        };
        let (eff_profile, eff_offline) = self
            .enforce_policy_for_start(start.profile, start.offline_session_enforced, source, start.dl_label)
            .map_err(OpenFaceError::PolicyDenied)?;
        check_control_plane_policy(eff_profile, eff_offline, start.tor_routed, start.cp_label)?;
        if wants_p2p && !start.explicit_p2p_consent {
            return Err(OpenFaceError::PolicyDenied(
                "Explicit user consent is required before joining a public P2P swarm.".into(),
            ));
        }
        let posture = probe_worker_sandbox_posture();
        let effective_mode = match mode {
            DownloadTransportMode::P2pConfined if !posture.p2p_allowed() => {
                return Err(OpenFaceError::PolicyDenied(posture.detail));
            }
            DownloadTransportMode::AutoHybrid if !posture.p2p_allowed() => DownloadTransportMode::HttpsOnly,
            other => other,
        };
        let id = Uuid::new_v4();
        let kind_str = match effective_mode {
            DownloadTransportMode::HttpsOnly => "download-https",
            DownloadTransportMode::P2pConfined => "download-p2p",
            DownloadTransportMode::AutoHybrid => "download-hybrid",
        };
        let mut status = LiveTransferStatus::new(format!("job-{id}"), kind_str, start.repo_id.to_string(), "checking");
        status.infohash_v1 = start.infohash_v1;
        status.infohash_v2 = start.infohash_v2;
        status.selection = start.selection;
        status.include_patterns = start.include_patterns.to_vec();
        let (handle, signals) = live_signals();
        {
            let mut map = self.statuses.lock().unwrap_or_else(|e| e.into_inner());
            if has_conflicting_active_download(&map, start.repo_id, &status.infohash_v1, start.include_patterns) {
                return Err(OpenFaceError::Transfer(format!(
                    "A download for '{}' is already in progress.",
                    start.repo_id
                )));
            }
            self.handles.lock().unwrap_or_else(|e| e.into_inner()).insert(status.id.clone(), handle);
            Self::insert_status(&mut map, status.clone());
        }
        Ok(PreparedDownloadStart {
            id,
            eff_profile,
            eff_offline,
            effective_mode,
            source,
            sandbox_enforced: posture.p2p_allowed(),
            status,
            signals,
        })
    }

    /// Starts a verified HTTPS or opt-in confined P2P download for an OpenFace repo with optional
    /// selective quant `--include` patterns and Tor `.onion` control-plane routing.
    pub async fn start_openface_download_with_options(
        self: &Arc<Self>,
        req: OpenFaceDownloadRequest,
    ) -> Result<LiveTransferStatus, OpenFaceError> {
        let tor_routed = req.via_tor || mirror_url_is_tor_onion(Some(&req.selection.mirror_url));
        let s = self.begin_verified_download(VerifiedDownloadStart {
            transport_mode: req.transport_mode,
            use_p2p: req.use_p2p,
            profile: req.profile,
            offline_session_enforced: req.offline_session_enforced,
            explicit_p2p_consent: req.explicit_p2p_consent,
            tor_routed,
            dl_label: "OpenFace model download",
            cp_label: "OpenFace catalog & package access",
            repo_id: &req.selection.repo_id,
            infohash_v1: req.selection.infohash_v1.clone(),
            infohash_v2: Some(req.selection.infohash_v2.clone()),
            selection: Some(req.selection.clone()),
            include_patterns: &req.include_patterns,
        })?;
        let lookup = fetch_openface_verified_package_with_options(
            &req.selection,
            &req.include_patterns,
            s.eff_profile,
            s.eff_offline,
            req.tor_socks_proxy.as_deref(),
            tor_routed,
        );
        self.launch_prepared_download(&req.data_dir, s, "openface", req.allow_dht, async {
            lookup.await.map(|(pkg, record)| (pkg, Some(record), true))
        }).await
    }

    /// Starts a verified HTTPS or opt-in confined P2P download for a Pirate Face Spotlight / repo
    /// listing with optional quant ID and selective `--include` patterns.
    pub async fn start_pirateface_download(
        self: &Arc<Self>,
        req: PirateFaceDownloadRequest,
    ) -> Result<LiveTransferStatus, OpenFaceError> {
        let infohash_v1 = req.expected_infohash.as_deref().unwrap_or_default().trim().to_owned();
        let s = self.begin_verified_download(VerifiedDownloadStart {
            transport_mode: req.transport_mode,
            use_p2p: req.use_p2p,
            profile: req.profile,
            offline_session_enforced: req.offline_session_enforced,
            explicit_p2p_consent: req.explicit_p2p_consent,
            tor_routed: req.via_tor,
            dl_label: "Pirate Face model download",
            cp_label: "Pirate Face repo lookup",
            repo_id: &req.repo_id,
            infohash_v1,
            infohash_v2: None,
            selection: None,
            include_patterns: &req.include_patterns,
        })?;
        let lookup = fetch_pirateface_verified_package(
            PirateFacePackageRequest {
                data_dir: Some(&req.data_dir),
                api_base: req.api_base.as_deref(),
                repo_id: &req.repo_id,
                quant: req.quant.as_deref(),
                include_patterns: &req.include_patterns,
                license_hint: req.license_hint.as_deref(),
                expected_revision: req.expected_revision.as_deref(),
                expected_infohash: req.expected_infohash.as_deref(),
                expected_manifest_fingerprint: req.expected_manifest_fingerprint.as_deref(),
            },
            s.control_plane(req.tor_socks_proxy.as_deref(), req.via_tor),
        );
        self.launch_prepared_download(&req.data_dir, s, "pirateface", req.allow_dht, async {
            lookup.await.map(|(pkg, hf)| (pkg, None, hf))
        }).await
    }

    pub async fn start_nostrface_download(
        self: &Arc<Self>,
        req: NostrFaceDownloadRequest,
    ) -> Result<LiveTransferStatus, OpenFaceError> {
        let via_tor = req.via_tor || mirror_url_is_tor_onion(req.api_base.as_deref());
        let mut s = self.begin_verified_download(VerifiedDownloadStart {
            transport_mode: req.transport_mode,
            use_p2p: req.use_p2p,
            profile: req.profile,
            offline_session_enforced: req.offline_session_enforced,
            explicit_p2p_consent: req.explicit_p2p_consent,
            tor_routed: via_tor,
            dl_label: "NostrFace model download",
            cp_label: "NostrFace catalog access",
            repo_id: &req.repo_id,
            infohash_v1: String::new(),
            infohash_v2: req.expected_infohash_v2.clone(),
            selection: None,
            include_patterns: &req.include_patterns,
        })?;
        let lookup = NostrFacePackageRequest {
            data_dir: Some(&req.data_dir),
            api_base: req.api_base.as_deref(),
            openface_mirror: None,
            repo_id: &req.repo_id,
            include_patterns: &req.include_patterns,
            expected_revision: req.expected_revision.as_deref(),
            expected_infohash_v2: req.expected_infohash_v2.as_deref(),
            control_plane: s.control_plane(req.tor_socks_proxy.as_deref(), via_tor),
        };
        let mode = s.effective_mode;
        let mut stage = None;
        let prepare = async {
            let base = validate_nostrface_api_url_with_tor(lookup.api_base, via_tor)?;
            let listing = lookup.resolve_listing(req.preverified_event, &base).await?;
            let event = &listing.event;
            listing.validate_for_download()?;
            let hf_backed = listing.https_available();
            let manifests = verified_manifests_in_local_snapshot(&req.data_dir);
            let bytes = match lookup.canonical_torrent(event).await {
                Ok(bytes) => Some(bytes),
                Err(OpenFaceError::Network(_)) if mode == DownloadTransportMode::HttpsOnly => None,
                Err(OpenFaceError::Network(_)) => {
                    // Apply the coordinator's P2P trust rule before any peer discovery.
                    if !event.trusted_official_indexer && event.witness(&manifests).is_none() {
                        return Err(OpenFaceError::PolicyDenied("This listing lacks a trusted signature for P2P.".into()));
                    }
                    let hybrid = mode == DownloadTransportMode::AutoHybrid && hf_backed;
                    let stage = stage.insert(MetadataStage::create(&req.data_dir, s.id)?);
                    stage.resolve(&s.status.id, event, req.allow_dht, hybrid).await?
                }
                Err(e) => return Err(e),
            };
            let mut pkg = match bytes {
                Some(bytes) => build_nostrface_verified_package_from_parts(
                    &base, event, bytes, &req.include_patterns, &manifests,
                )?,
                None => build_nostrface_webseed_package_from_event(&base, event, &req.include_patterns, &manifests)?,
            };
            listing.apply_health(&mut pkg);
            Ok((pkg, None, hf_backed))
        };
        let prepared = unless_stopped(&mut s.signals.stop, prepare).await.unwrap_or(Err(OpenFaceError::Stopped));
        if let Some(handle) = stage.as_mut().and_then(|stage| stage.worker.take())
            && handle.stop_bounded().await.is_err()
        {
            let _ = s.signals.exited.send(false);
            if self.release_handle(&s.status.id) {
                self.statuses.lock().unwrap_or_else(|e| e.into_inner()).remove(&s.status.id);
            }
            return Err(OpenFaceError::Transfer(UNCONFIRMED_STOP.into()));
        }
        drop(stage);
        self.launch_prepared_download(&req.data_dir, s, "nostrface", req.allow_dht, async { prepared }).await
    }

    fn prepare_verified_install_job(
        &self,
        data_dir: &Path,
        prefix: &str,
        s: &PreparedDownloadStart,
        pkg: &OpenFaceVerifiedPackage,
    ) -> Result<crate::coordinator::TransferJobRecord, OpenFaceError> {
        self.with_coordinator(data_dir, |coord| {
            if *s.signals.stop.borrow() {
                return Err(CoordinatorError::PolicyRevoked(STOPPED_REASON.into()));
            }
            let (profile, offline) = self.enforce_policy_for_start(s.eff_profile, s.eff_offline, s.source, "Swarm model download")
                .map_err(CoordinatorError::PolicyRevoked)?;
            coord.sync_policy(profile, offline)?;
            let badge = pkg.audited.trust_badge;
            let plan = coord.plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), badge, None, s.sandbox_enforced)?;
            let available = available_volume_bytes(data_dir).unwrap_or(plan.required_reservation_bytes.saturating_add(1 << 30));
            let transport = if s.effective_mode == DownloadTransportMode::HttpsOnly { "https" } else { "p2p" };
            let key = format!("{prefix}-{}-{transport}-{}", pkg.audited.infohash_v1, s.id.simple());
            coord.start_install_job_with_id(s.id, &key, &plan, s.source, available, s.sandbox_enforced, 4 * 3600)
        }).map_err(|e| OpenFaceError::Transfer(e.to_string()))
    }

    async fn launch_prepared_download(
        self: &Arc<Self>,
        data_dir: &Path,
        mut s: PreparedDownloadStart,
        prefix: &str,
        allow_dht: bool,
        lookup: impl Future<Output = Result<(OpenFaceVerifiedPackage, Option<OpenFaceSourceRecord>, bool), OpenFaceError>>,
    ) -> Result<LiveTransferStatus, OpenFaceError> {
        let prepared = unless_stopped(&mut s.signals.stop, lookup).await
            .unwrap_or(Err(OpenFaceError::Stopped))
            .and_then(|(pkg, record, hf_backed)| {
                if s.effective_mode == DownloadTransportMode::AutoHybrid && !pkg.entry.has_torrent_blob {
                    s.effective_mode = DownloadTransportMode::HttpsOnly;
                    s.source = ModelTransferSource::HttpsProvisioning;
                    s.status.kind = "download-https".into();
                }
                if s.effective_mode == DownloadTransportMode::HttpsOnly && !hf_backed {
                    return Err(OpenFaceError::Transfer(
                        "This listing has no HTTPS source. Choose confined P2P download.".into(),
                    ));
                }
                let job = self.prepare_verified_install_job(data_dir, prefix, &s, &pkg)?;
                Ok((pkg, record, job, hf_backed))
            });
        let data_dir = data_dir.to_owned();
        let PreparedDownloadStart { mut status, signals, effective_mode: mode, .. } = s;
        let (pkg, record, job, hf_backed) = match prepared {
            Ok(ready) => ready,
            Err(error) => {
                let _ = signals.exited.send(true);
                if self.release_handle(&status.id) {
                    self.statuses.lock().unwrap_or_else(|e| e.into_inner()).remove(&status.id);
                }
                return Err(error);
            }
        };
        let selected_bytes: u64 = pkg
            .artifact
            .files
            .iter()
            .filter_map(|f| f.size_decimal.parse::<u64>().ok())
            .sum();
        status.phase = "downloading".into();
        status.infohash_v1 = pkg.audited.infohash_v1.clone();
        status.infohash_v2 = (!pkg.audited.infohash_v2.is_empty()).then(|| pkg.audited.infohash_v2.clone());
        status.total_bytes = if selected_bytes > 0 { selected_bytes } else { pkg.audited.total_size_bytes };
        self.update_status(&status.id, |current| {
            if current.phase == "checking" { *current = status.clone(); }
        });

        let mgr = self.clone();
        let job_id = job.job_id.clone();
        let staging_dir = job.staging_dir.clone();
        // Standalone Nostr events may have no health report even after a peer supplied metadata.
        let try_peers = prefix == "nostrface" || pkg.audited.seeder_count > 0 || !hf_backed;
        tokio::spawn(async move {
            let TaskSignals { mut stop, exited } = signals;
            let mut worker = None;
            let transfer = if *stop.borrow() {
                Err(STOPPED_REASON.into())
            } else {
                match mode {
                    DownloadTransportMode::HttpsOnly => {
                        mgr.run_https_download_task(&data_dir, &job_id, &staging_dir, &pkg, &mut stop).await
                    }
                    DownloadTransportMode::P2pConfined => {
                        mgr.run_p2p_download_task(&job_id, &staging_dir, &pkg, (allow_dht, None), &mut stop, &mut worker).await
                    }
                    DownloadTransportMode::AutoHybrid => {
                        let p2p_try = if try_peers {
                            let warmup = hf_backed.then(|| Duration::from_secs(HYBRID_P2P_WARMUP_SECS));
                            mgr.run_p2p_download_task(&job_id, &staging_dir, &pkg, (allow_dht, warmup), &mut stop, &mut worker).await
                        } else {
                            Err("no active seeders reported; switching to parallel HTTPS WebSeed".into())
                        };
                        match p2p_try {
                            Ok(()) => Ok(()),
                            Err(e) if *stop.borrow() || !hf_backed => Err(e),
                            Err(_) => {
                                // Cleanly confirm P2P worker exit before falling back to multi-socket fastfetch HTTPS.
                                if let Some(w) = worker.take() {
                                    if w.stop_bounded().await.is_err() {
                                        return {
                                            let _ = exited.send(false);
                                            let owned = mgr.release_handle(&job_id);
                                            let _ = mgr.with_coordinator(&data_dir, |c| {
                                                c.record_job_stop(&job_id, false, UNCONFIRMED_STOP)
                                            });
                                            if owned {
                                                mgr.update_status(&job_id, |s| {
                                                    s.phase = "failed".into();
                                                    s.error = Some(UNCONFIRMED_STOP.into());
                                                    s.download_speed_bps = 0;
                                                    s.live_peers = 0;
                                                });
                                            }
                                        };
                                    }
                                }
                                mgr.update_status(&job_id, |s| {
                                    s.kind = "download-https".into();
                                    s.downloaded_bytes = 0;
                                    s.live_peers = 0;
                                    s.download_speed_bps = 0;
                                });
                                mgr.run_https_download_task(&data_dir, &job_id, &staging_dir, &pkg, &mut stop).await
                            }
                        }
                    }
                }
            };
            let confirmed = match worker {
                Some(w) => w.stop_bounded().await.is_ok(),
                None => true,
            };
            let _ = exited.send(confirmed);
            let owned = mgr.release_handle(&job_id);
            let outcome = match transfer {
                _ if !confirmed => Err(UNCONFIRMED_STOP.to_string()),
                Err(e) => Err(e),
                Ok(()) if !owned => Err("download cancelled".to_string()),
                Ok(()) => {
                    mgr.update_status(&job_id, |s| s.phase = "verifying".into());
                    let persist_record = match &record {
                        Some(rec) => {
                            let path = data_dir.join("model-share/metainfo").join(format!("{job_id}.openface.json"));
                            serde_json::to_vec(rec)
                                .map_err(|e| e.to_string())
                                .and_then(|bytes| cloak_core::storage::write_owner_only_atomically(&path, &bytes).map_err(|e| e.to_string()))
                        }
                        None => Ok(()),
                    };
                    persist_record.and_then(|()| mgr.commit_verified_package(&data_dir, &job_id, &pkg))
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
                    let _ = mgr.with_coordinator(&data_dir, |c| c.record_job_stop(&job_id, confirmed, &err));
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

    /// Downloads every file over multi-socket parallel Range HTTPS (`fastfetch`) into the job's
    /// staging directory with live EWMA speed reporting, resumable `.part` + bitmap tracking,
    /// instant cancellation, and mandatory SHA-256 verification.
    async fn run_https_download_task(
        self: &Arc<Self>,
        data_dir: &Path,
        job_id: &str,
        staging_dir: &Path,
        pkg: &OpenFaceVerifiedPackage,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        let manifest = &pkg.entry.manifest;
        let webseeds: Vec<_> = manifest.webseeds.iter()
            .filter_map(|raw| crate::fastfetch::validate_fastfetch_url(raw, false).ok())
            .filter(|url| url.scheme() == "https" && url.query().is_none() && url.fragment().is_none())
            .map(|url| url.to_string())
            .collect();
        let base_url = if pkg.rights.reviewer == "nostrface" && !manifest.upstream_url.starts_with("https://huggingface.co/") {
            webseeds.first().ok_or("This listing has no usable HTTPS download source.")?.as_str()
        } else {
            manifest.https_base()
        };
        let selected_paths: BTreeSet<&str> = pkg.artifact.files.iter().map(|f| f.path.as_str()).collect();
        let specs: Vec<_> = manifest
            .files
            .iter()
            .filter(|f| selected_paths.contains(f.path.as_str()))
            .map(|f| manifest.file_spec(f))
            .collect();
        let reuse = local_weight_search_roots(&data_dir.join("models"));
        let job_id_owned = job_id.to_string();
        let mgr_ref = self.clone();
        download_files_fastfetch(
            staging_dir,
            &specs,
            FastFetchSources {
                base_url,
                extra_webseed_bases: &webseeds,
                reuse_roots: &reuse,
            },
            stop,
            false,
            move |p: FastFetchProgress| {
                mgr_ref.update_status(&job_id_owned, |s| {
                    s.downloaded_bytes = p.downloaded_bytes;
                    s.total_bytes = p.total_bytes.max(s.total_bytes);
                    s.download_speed_bps = p.speed_bps;
                });
            },
        )
        .await
        .map_err(|e| match e {
            OpenFaceError::Stopped => "download cancelled".into(),
            other => other.to_string(),
        })
    }

    /// Downloads through a confined worker (`disable-upload`). The worker goes into `worker` the moment it
    /// launches, so the caller always stops it, whatever this returns.
    async fn run_p2p_download_task(
        &self,
        job_id: &str,
        staging_dir: &Path,
        pkg: &OpenFaceVerifiedPackage,
        (allow_dht, hybrid_warmup_timeout): (bool, Option<Duration>),
        stop: &mut watch::Receiver<bool>,
        worker: &mut Option<WorkerClientHandle>,
    ) -> Result<(), String> {
        if !pkg.entry.has_torrent_blob || pkg.torrent_bytes.is_empty() {
            return Err("Canonical BitTorrent metadata is unavailable for this listing; use verified HTTPS download.".into());
        }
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
            only_files: pkg.selected_file_indices.clone(),
        };
        start_worker_session(handle, job_id, spec, stop, "download cancelled", "unexpected worker response starting download").await?;

        let stats = WorkerIpcRequest::Stats { nonce: handle.nonce().to_string(), job_id: job_id.to_string() };
        let started_at = tokio::time::Instant::now();
        loop {
            match poll_worker_stats(handle, &stats, Duration::from_millis(500), stop).await {
                WorkerPoll::Stopped => return Err("download cancelled".into()),
                WorkerPoll::Error(e) => return Err(e),
                WorkerPoll::Tick(Some(st)) => {
                    self.update_status(job_id, |s| {
                        s.downloaded_bytes = st.downloaded_bytes;
                        s.uploaded_bytes = st.uploaded_bytes;
                        s.total_bytes = st.total_bytes.max(s.total_bytes);
                        s.live_peers = st.live_peers;
                        s.download_speed_bps = st.download_speed_bps;
                    });
                    if st.finished { return Ok(()); }
                    if let Some(limit) = hybrid_warmup_timeout
                        && started_at.elapsed() >= limit
                        && st.downloaded_bytes == 0
                        && st.live_peers == 0
                    {
                        return Err("No P2P peers responded within hybrid warmup window; falling back to parallel HTTPS.".into());
                    }
                }
                WorkerPoll::Tick(None) => {}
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
        let _ = self.enforce_policy_for_start(profile, offline_session_enforced, ModelTransferSource::P2pSeeding, "OpenFace/ModelTorrent swarm seeding")?;
        if !explicit_seed_consent {
            return Err("Explicit user consent is required before seeding model weights.".into());
        }
        let posture = probe_worker_sandbox_posture();
        if !posture.p2p_allowed() {
            return Err(format!("SandboxUnavailable: {}", posture.detail));
        }

        let worker_bin = resolve_share_worker_binary(std::env::current_exe().ok().as_deref())
            .ok_or_else(|| "cloak-share-worker binary not found".to_string())?;
        let (inst, share, verified_paths) = self
            .authorize_share(&data_dir, &install_id, upload_cap_bps, posture.sandbox_enforced, profile, offline_session_enforced)
            .map_err(|e| e.to_string())?;
        let mut status = LiveTransferStatus::new(
            share.share_id.clone(),
            "seed",
            inst.repo_id.clone().unwrap_or_else(|| inst.install_id.clone()),
            "starting",
        );
        status.install_id = Some(inst.install_id.clone());
        status.downloaded_bytes = inst.total_bytes;
        status.total_bytes = inst.total_bytes;
        status.upload_cap_bps = Some(share.upload_cap_bps);
        // Stop and policy changes must reach a seed even while its helper is starting.
        let (handle, mut signals) = live_signals();
        self.handles.lock().unwrap_or_else(|e| e.into_inner()).insert(share.share_id.clone(), handle);
        self.upsert_status(status.clone());
        let (worker, parsed) = match Self::launch_seed_worker(&data_dir, worker_bin, &inst, &share, &verified_paths, allow_dht, &mut signals.stop).await {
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
    ) -> Result<(CommittedInstallRecord, ActiveShareRecord, BTreeSet<String>), CoordinatorError> {
        let policy = load_seeding_policy(data_dir);
        let cap = upload_cap_bps.unwrap_or(policy.upload_cap_bps).clamp(64 * 1024, 256 * 1024 * 1024);
        let active_dl = self.has_active_download();
        let arbiter = seeding_arbiter_for_policy(&policy, Some(cap), active_dl);
        self.with_coordinator(data_dir, |coord| {
            let (ap, ao) = self
                .enforce_policy_for_start(profile, offline_session_enforced, ModelTransferSource::P2pSeeding, "OpenFace/ModelTorrent swarm seeding")
                .map_err(CoordinatorError::PolicyRevoked)?;
            coord.sync_policy(ap, ao)?;
            let inst = coord.journal.installs.get(install_id).cloned()
                .ok_or_else(|| CoordinatorError::NotFound(format!("committed install '{install_id}'")))?;
            let permission = coord.load_share_permission(&inst)?;
            let verified_paths: BTreeSet<String> = permission.artifact.files.iter().map(|f| f.path.clone()).collect();
            let share = coord.start_share(
                install_id,
                &permission.artifact,
                &permission.rights,
                None,
                &arbiter,
                sandbox_enforced,
                Some(cap),
                policy.byte_budget,
                policy.ttl_hours,
            )?;
            Ok((inst, share, verified_paths))
        })
    }

    /// Launches a read-only confined worker seeding `inst` under `share`'s id and upload cap.
    /// Return any running worker to the caller so it can confirm the exit before recording a stop.
    async fn launch_seed_worker(
        data_dir: &Path,
        worker_bin: PathBuf,
        inst: &CommittedInstallRecord,
        share: &ActiveShareRecord,
        verified_paths: &BTreeSet<String>,
        allow_dht: bool,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(WorkerClientHandle, ParsedTorrentV1), (String, Option<Box<WorkerClientHandle>>)> {
        let torrent_bytes = fs::read(&inst.metainfo_path).map_err(|e| (format!("missing metainfo: {e}"), None))?;
        let parsed = crate::bencode::parse_v1_torrent_bytes(&torrent_bytes).map_err(|e| (e.to_string(), None))?;
        let share_id = &share.share_id;
        let launch = launch_confined_worker(WorkerLaunchConfig {
            worker_bin,
            job_id: share_id.clone(),
            writable_staging_dir: None,
            readonly_seed_dir: Some(inst.payload_dir.clone()),
        });
        let mut handle = match unless_stopped(stop, launch).await {
            Some(Ok(h)) => h,
            Some(Err(e)) => return Err((e.to_string(), None)),
            None => return Err(("Sharing cancelled.".into(), None)),
        };

        let trackers = if !parsed.announce_urls.is_empty() {
            parsed.announce_urls.clone()
        } else {
            OPENFACE_DEFAULT_TRACKERS.iter().map(|s| (*s).to_string()).collect()
        };
        let real_count = parsed.real_files().len();
        let only_files = if verified_paths.len() < real_count {
            Some(
                parsed
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| !f.is_padding && verified_paths.contains(&f.relative_path))
                    .map(|(idx, _)| idx)
                    .collect(),
            )
        } else {
            None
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
            only_files,
        };
        // Policy may have revoked the journal entry between authorization and registration.
        if !share_is_active(data_dir, share_id) {
            return Err((REVOKED_BY_POLICY.into(), Some(Box::new(handle))));
        }
        match start_worker_session(&mut handle, share_id, spec, stop, "Sharing cancelled.", "unexpected worker response starting seed").await {
            Ok(()) => Ok((handle, parsed)),
            Err(failure) => Err((failure, Some(Box::new(handle)))),
        }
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

    fn has_active_download(&self) -> bool {
        self.statuses.lock().is_ok_and(|m| {
            m.values().any(|s| s.kind != "seed" && is_active_phase(&s.phase))
        })
    }

    /// Polls the worker every 2 s until a stop (`None`), a limit, battery/activity pause, a revocation or a worker failure.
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
        let mut power_ticks = 0u8;
        loop {
            match poll_worker_stats(worker, &stats, Duration::from_secs(2), stop).await {
                WorkerPoll::Stopped => return (uploaded, None),
                WorkerPoll::Error(e) => return (uploaded, Some(SeedEnd::Failed(e))),
                WorkerPoll::Tick(Some(st)) => {
                    uploaded = st.uploaded_bytes;
                    self.update_status(&share.share_id, |s| {
                        s.uploaded_bytes = st.uploaded_bytes;
                        s.live_peers = st.live_peers;
                        s.upload_speed_bps = st.upload_speed_bps;
                    });
                }
                WorkerPoll::Tick(None) => {}
            }
            if let Some(reason) = share.limit_reached(uploaded, Utc::now()) {
                return (uploaded, Some(SeedEnd::Limit(reason)));
            }
            if !share_is_active(data_dir, &share.share_id) {
                return (uploaded, Some(SeedEnd::Revoked));
            }
            // Enforce live seeding policy toggles (`pause_when_active` every tick, `pause_on_battery` every ~10s).
            let live_policy = load_seeding_policy(data_dir);
            if live_policy.pause_when_active && self.has_active_download() {
                return (uploaded, Some(SeedEnd::Limit("Paused seeding while a model download is active.")));
            }
            power_ticks = power_ticks.wrapping_add(1);
            if live_policy.pause_on_battery && power_ticks % 5 == 0 && host_on_ac_power() == Some(false) {
                return (uploaded, Some(SeedEnd::Limit("Paused seeding because this device switched to battery power.")));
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
        let report = collect_local_dir_for_packing_with_options(
            source_dir,
            PackingProfile::V1_1,
            true,
        )
        .map_err(|e| e.to_string())?;
        let collected = report.files;
        if collected.is_empty() { return Err("source directory has no packable files".into()); }
        let slug = canonical_repo_name(repo_id, revision_sha);
        let trackers: Vec<String> = OPENFACE_DEFAULT_TRACKERS.iter().map(|s| (*s).to_string()).collect();
        let packed = pack_openface_hybrid_files_with_profile(
            &slug,
            &collected,
            PackingProfile::V1_1,
            None,
            &trackers,
            &[],
        )
        .map_err(|e| e.to_string())?;

        let manifest = OpenFaceManifest {
            schema_version: crate::openface::OPENFACE_SCHEMA_VERSION.into(),
            packing_version: PACKING_VERSION_V1_1.into(),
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
        let commit_res = (|| -> Result<CommittedInstallRecord, String> {
            for (rel, src_path, _) in &collected {
                let dst = job.staging_dir.join(rel);
                if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
                fs::copy(src_path, &dst).map_err(|e| e.to_string())?;
            }
            self.commit_verified_package(data_dir, &job.job_id, &pkg)
        })();
        if commit_res.is_err() {
            let _ = self.with_coordinator(data_dir, |c| {
                let _ = c.cancel_job(&job.job_id);
                let _ = c.discard_staging(&job.job_id);
                Ok(())
            });
        }
        commit_res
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
        *self.synced_policy.lock().unwrap_or_else(|e| e.into_inner()) = Some((profile, offline_session_enforced));
        let disallow_https = offline_session_enforced || !matches!(profile, SecurityProfile::PrivateCloud);
        let disallow_p2p = offline_session_enforced || !matches!(profile, SecurityProfile::PrivateCloud);
        let to_revoke: Vec<String> = self.statuses.lock().map(|m| {
            m.values()
                .filter(|s| is_active_phase(&s.phase) && match s.kind.as_str() {
                    "download-https" => disallow_https,
                    "download-p2p" | "seed" => disallow_p2p,
                    "download-hybrid" => disallow_https || disallow_p2p,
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
            include_patterns: Vec::new(),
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
            selection: None, install_id: None, include_patterns: Vec::new(), infohash_v1: "a".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 100, uploaded_bytes: 0, total_bytes: 1000, live_peers: 0,
            download_speed_bps: 50, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        mgr.upsert_status(LiveTransferStatus {
            id: "job-p2p".into(), kind: "download-p2p".into(), repo_id: "org/p2p".into(),
            selection: None, install_id: None, include_patterns: Vec::new(), infohash_v1: "b".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 200, uploaded_bytes: 0, total_bytes: 2000, live_peers: 3,
            download_speed_bps: 100, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        mgr.upsert_status(LiveTransferStatus {
            id: "job-done".into(), kind: "download-https".into(), repo_id: "org/done".into(),
            selection: None, install_id: Some("inst-done".into()), include_patterns: Vec::new(), infohash_v1: "c".repeat(40), infohash_v2: None, phase: "completed".into(),
            downloaded_bytes: 500, uploaded_bytes: 0, total_bytes: 500, live_peers: 0,
            download_speed_bps: 0, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        let told_https = spawn_stuck_task(&mgr, "job-https", true);
        let told_p2p = spawn_stuck_task(&mgr, "job-p2p", true);
        assert_eq!(mgr.telemetry_flags(), (true, true, false));

        // Strict Local only (zero external egress, 05fdec51) stops BOTH live P2P and HTTPS downloads immediately.
        let stopped_local = mgr.sync_policy(tmp.path(), SecurityProfile::LocalOnly, false).await.unwrap().stopped_live;
        assert_eq!(stopped_local, 2);
        assert!(told_p2p.load(Ordering::SeqCst));
        assert!(told_https.load(Ordering::SeqCst));
        assert_eq!(mgr.telemetry_flags(), (false, false, false));

        // Re-register an active HTTPS job under PrivateCloud and verify AnonCloud also stops HTTPS immediately.
        mgr.sync_policy(tmp.path(), SecurityProfile::PrivateCloud, false).await.unwrap();
        mgr.upsert_status(LiveTransferStatus {
            id: "job-https-2".into(), kind: "download-https".into(), repo_id: "org/https2".into(),
            selection: None, install_id: None, include_patterns: Vec::new(), infohash_v1: "d".repeat(40), infohash_v2: None, phase: "downloading".into(),
            downloaded_bytes: 100, uploaded_bytes: 0, total_bytes: 1000, live_peers: 0,
            download_speed_bps: 50, upload_speed_bps: 0, upload_cap_bps: None, error: None, updated_at: Utc::now(),
        });
        let told_https2 = spawn_stuck_task(&mgr, "job-https-2", true);
        let stopped_anon = mgr.sync_policy(tmp.path(), SecurityProfile::AnonCloud, false).await.unwrap().stopped_live;
        assert_eq!(stopped_anon, 1);
        assert!(told_https2.load(Ordering::SeqCst));
        assert_eq!(mgr.telemetry_flags(), (false, false, false));
        let statuses = mgr.statuses.lock().unwrap();
        assert_eq!(statuses["job-https"].phase, "stopped");
        assert_eq!(statuses["job-https"].error, None);
        assert_eq!(statuses["job-https-2"].phase, "stopped");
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
            selection: None, install_id: None, include_patterns: Vec::new(), infohash_v1: "b".repeat(40), infohash_v2: None, phase: "downloading".into(),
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
            .map(|(inst, share, _)| (inst, share))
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
        let default_policy = SeedingPolicyConfig::default();
        assert_eq!(share.byte_budget, default_policy.byte_budget);
        let ttl = chrono::Duration::hours(default_policy.ttl_hours as i64);
        assert!(share.expires_at >= started + ttl && share.expires_at <= Utc::now() + ttl);

        let before_expiry = share.expires_at - chrono::Duration::seconds(1);
        assert_eq!(share.limit_reached(default_policy.byte_budget - 1, before_expiry), None);
        let at_budget = share.limit_reached(default_policy.byte_budget, started);
        let at_expiry = share.limit_reached(0, share.expires_at);
        assert!(at_budget.is_some() && at_expiry.is_some() && at_budget != at_expiry);

        // Conservative preset enforces the 10 GiB / 24 h baseline once the first share ends.
        let _ = mgr.with_coordinator(tmp.path(), |c| c.end_share(&share.share_id, 0, "test")).unwrap();
        let _ = save_seeding_policy(tmp.path(), SeedingPolicyConfig::for_preset(SeedingPolicyPreset::Conservative)).unwrap();
        let (_, conservative) = authorize(&mgr, tmp.path(), &inst.install_id).unwrap();
        assert_eq!(conservative.byte_budget, SHARE_BYTE_BUDGET);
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
