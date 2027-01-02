//! Persistent localhost-only `CloakDoor` (`127.0.0.1:8742`) gateway lifecycle,
//! shared `door-gateway-policy.json` persistence, Paranoid Mode evaluation & posture
//! snapshot/restore, bounded single-worker Tor cover traffic, and local grammar-constrained
//! prompt rewriter wiring.

use super::boundless_sessions::{CloudRouteChange, invalidate_boundless_in, next_allowed_route};

mod backups;
mod neural_pii;
use neural_pii::DesktopNeuralPii;
pub mod connected_apps;

use std::fs;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use cloak_core::control::Reason;
use cloak_core::fireworks::FireworksResidency;
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::memory_governor::WorkLeaseKind;
use cloak_core::memory_governor::{AcquireHeavyPlan, AuxiliaryRuntimeKind, HeavyModelKind};
use cloak_core::models::{
    default_models_dir, inspect_rewording_model, rewording_model, verify_rewording_model,
};
use cloak_core::pearl::{PearlPersistedState, PearlResidency, pearl_state_path};
use cloak_core::security_profile::{DoorRoute, PlatformKind, SecurityProfile};
use cloak_core::state::{
    ActivityEntryDto, CloakConfig, FreeMemory, ParanoidSavedPosture, ProofFreshness,
    SpendPolicyPatch,
};
use cloak_core::storage::{
    SecretStore, read_bounded_regular_file_if_present, reject_symlink_path, with_file_lock,
    write_owner_only_atomically,
};
#[cfg(unix)]
use cloak_core::storage::{default_data_dir, default_runtime_dir, unix_socket_owned_by_self};
#[cfg(unix)]
use cloak_core::tor::default_tor_unix_socket_path;
use cloak_core::tor::{TorManager, TorState, locate_tor_binary};
use cloak_core::{
    CoverLiveState, CoverSessionController, CoverTrafficPolicy, EncryptedCredentialStore,
    FirewallRewriteMode, FirewallRulePatch, NeuralSpanDetector, ParanoidReadinessInput,
    ParanoidStatusSnapshot, SpendLedger, TorSocksResolver, evaluate_paranoid_status,
    is_allowed_cover_url, zkapi_supported_on_platform,
};
use cloak_door::{
    BoxFuture, ChatTemplate, CloudRouteSettings, CompositeUpstreamAdapter, ContextBackend,
    CoverLog, DoorFailure, DoorServer, DoorState, LiveParanoidReadiness, LoopbackUpstreamAdapter,
    ManagedLlamaConfig, ManagedLlamaRuntime, Reworder, RewriteStop, StreamEvent, UpstreamAdapter,
    cover_fetch_wait, cover_idle_wait, fetch_cover_page, locate_llama_server, pick_cover_page,
    pick_cover_pages, rewrite,
};
pub use cloak_door::{CoverEntry, CoverLogClear};
use cloak_model_share::runtime::ShareRuntimeManager;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::domains::context_backend::DesktopContextBackend;
use crate::domains::local_runtime::engines::{estimate_model_ram_bytes, host_ram_gib};
use crate::domains::types::{
    ConnectedAppSpendLimits, ContextPermissionPromptDto, DoorRoutingMapSnapshot,
    DoorRoutingOutcome, LifecycleEvent, ProviderCooldownSnapshot, ServiceError, ServiceEventKind,
};
pub use crate::domains::types::{
    DOOR_GATEWAY_POLICY_FILE, DOOR_GATEWAY_POLICY_VERSION, DoorCoverSnapshot, DoorGatewayConfig,
    DoorGatewayPolicy, DoorGatewaySnapshot, DoorParanoidSnapshot, DoorRewriteSnapshot,
    MAX_DOOR_PORT, MIN_DOOR_PORT,
};
use crate::service::{
    DesktopService, ServiceInner, broadcast_workspace_update, profile_to_wire, wire_to_profile,
};

const POLICY_MAX_BYTES: u64 = 64 * 1024;
const PARANOID_STATE_FILE: &str = "door-paranoid-state.json";
const PARANOID_STATE_VERSION: u32 = 1;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const REWRITER_PROBE_TTL: Duration = Duration::from_secs(5);
const TOR_PROBE_TTL: Duration = Duration::from_secs(2);
const TOR_CONNECT_TIMEOUT: Duration = Duration::from_millis(100);
const COVER_WORKER_ID: &str = "gpui-host-cover";
const GATEWAY_CLOSED: &str = "CloakDoor gateway has been shut down.";
const UNLOCK_TO_ENABLE: &str = "Unlock Cloak before turning on Paranoid Mode.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParanoidPersistedState {
    #[serde(default = "default_paranoid_state_version")]
    version: u32,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    saved_posture: Option<ParanoidSavedPosture>,
    #[serde(default)]
    saved_save_history: Option<bool>,
}

const fn default_paranoid_state_version() -> u32 {
    PARANOID_STATE_VERSION
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum DoorLifecycleAction {
    HardSuspend(&'static str),
    DoorPaused(bool),
    ProfileChanged(SecurityProfile),
    OfflineChanged(bool),
    TorChanged(bool),
    Unlocked,
}

#[derive(Debug, Clone)]
struct RewriterProbe {
    checked_at: Option<Instant>,
    model_label: String,
    model_installed: bool,
    binary_available: bool,
}

impl RewriterProbe {
    fn pending() -> Self {
        let model_label = rewording_model()
            .map(|pin| pin.label)
            .unwrap_or_else(|_| "Pinned prompt rewriter".into());
        Self {
            checked_at: None,
            model_label,
            model_installed: false,
            binary_available: false,
        }
    }

    fn ready(&self) -> bool {
        self.model_installed && self.binary_available
    }

    fn is_fresh(&self) -> bool {
        self.checked_at
            .is_some_and(|t| t.elapsed() < REWRITER_PROBE_TTL)
    }
}

struct CachedTorProxy {
    raw: String,
    _resolver: TorSocksResolver,
    addr: SocketAddr,
}

struct TorProbeCache {
    generation: u64,
    checked_at: Instant,
    reachable: bool,
}

#[derive(Clone)]
struct MutableDoorState {
    enabled: bool,
    paused: bool,
    configured_port: u16,
    bound_port: Option<u16>,
    running: bool,
    suspended_by_lock: bool,
    suspend_reason: Option<String>,
    offline: bool,
    tor_available_flag: bool,
    security_profile: SecurityProfile,
    policy: DoorGatewayPolicy,
    rewrite_mode: FirewallRewriteMode,
    saved_save_history: Option<bool>,
    bind_error: Option<String>,
    action_error: Option<String>,
    policy_error: Option<String>,
}

struct DoorStateCell {
    data: MutableDoorState,
    server: Option<DoorServer>,
}

impl std::ops::Deref for DoorStateCell {
    type Target = MutableDoorState;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl std::ops::DerefMut for DoorStateCell {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data
    }
}

impl DoorStateCell {
    fn take_server(&mut self) -> Option<DoorServer> {
        self.data.running = false;
        self.data.bound_port = None;
        self.server.take()
    }
}

impl MutableDoorState {
    fn can_run(&self) -> bool {
        self.enabled && !self.paused && !self.offline && !self.suspended_by_lock
    }

    fn set_stopped(&mut self, error: Option<String>) {
        self.running = false;
        self.bound_port = None;
        self.bind_error = error;
    }

    fn set_posture(
        &mut self,
        profile: SecurityProfile,
        mode: FirewallRewriteMode,
        cover: bool,
        rewrite: bool,
    ) {
        self.security_profile = profile;
        self.rewrite_mode = mode;
        self.policy.cover_traffic = cover;
        self.policy.rewrite_enabled = rewrite;
    }
}

/// Lock ordering (strictly outer -> inner):
/// `paranoid_op_lock` -> `server_op_lock` -> `policy_io_lock` -> `state` ->
/// (`door_state`, `tor_cache`, `tor_probe`, `cover_task` -> `cover_ctrl`, `rewriter_probe`,
/// `paranoid_status_cache`, `fallback_local_url`); `cred_reload_lock` -> `credentials` and
/// `neural_pii` (`loaded` -> `NeuralPiiManager::inner`) are
/// independent and strictly leaf-only (never acquire `ServiceInner` or `state`).
/// Callers must never hold `ServiceInner` while acquiring `paranoid_op_lock`, `server_op_lock`,
/// `cred_reload_lock`, or `neural_pii.loaded`.
pub(crate) struct DoorGatewayRuntime {
    data_dir: PathBuf,
    readonly_host_dir: Option<PathBuf>,
    has_external_readonly_host: bool,
    fixture_mode: bool,
    runtime_handle: Handle,
    inner_weak: Weak<Mutex<ServiceInner>>,
    fallback_local_url: Arc<Mutex<Option<String>>>,
    credentials: Arc<Mutex<EncryptedCredentialStore>>,
    cred_reload_lock: Mutex<()>,
    pub(super) composite: Arc<CompositeUpstreamAdapter>,
    pub(super) door_state: DoorState,
    pub(super) context_backend: Arc<DesktopContextBackend>,
    neural_pii: Arc<DesktopNeuralPii>,
    surplus_gate: Arc<tokio::sync::Mutex<()>>,
    tempo_gate: Arc<tokio::sync::Mutex<()>>,
    requests_handled: Arc<AtomicU64>,
    generation: AtomicU64,
    server_gen: AtomicU64,
    cover_gen: AtomicU64,
    paranoid_enabled_atomic: AtomicBool,
    hard_suspended_atomic: AtomicBool,
    zkapi_client_attached: AtomicBool,
    tor_probe_inflight: AtomicBool,
    tor_start_inflight: AtomicBool,
    tor_gen: AtomicU64,
    rewriter_probe_inflight: AtomicBool,
    rewriter_probe_gen: AtomicU64,
    tor_manager: Arc<TorManager>,
    bootstrapped: AtomicBool,
    pub(super) pause_save_pending: AtomicBool,
    closed: AtomicBool,
    server_op_lock: Mutex<()>,
    paranoid_op_lock: Mutex<()>,
    policy_io_lock: Mutex<()>,
    state: Mutex<DoorStateCell>,
    cover_ctrl: Mutex<CoverSessionController>,
    cover_log: OnceLock<Arc<CoverLog>>,
    cover_nudge_tx: watch::Sender<u64>,
    zkapi_nudge_tx: watch::Sender<u64>,
    zkapi_cache: Mutex<zkapi::ZkApiRuntimeCache>,
    cover_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    tor_cache: Mutex<Option<CachedTorProxy>>,
    tor_probe: Mutex<Option<TorProbeCache>>,
    pub(super) local_model_start: tokio::sync::Mutex<()>,
    rewriter_worker: Arc<ManagedLlamaRuntime>,
    rewriter_start_lock: tokio::sync::Mutex<()>,
    rewriter_stop_tx: watch::Sender<u64>,
    rewriter_probe: Mutex<Option<RewriterProbe>>,
    mlx_lease: Mutex<Option<MlxLease>>,
    paranoid_status_cache: Mutex<Option<(ParanoidReadinessInput, ParanoidStatusSnapshot)>>,
}

type MlxLease = (
    u64,
    String,
    Option<Weak<cloak_door::LocalLoopbackClient>>,
    PathBuf,
);

fn mlx_lease_alive(l: &MlxLease) -> bool {
    l.2.as_ref().is_none_or(|w| w.strong_count() > 0) && l.3.exists()
}

/// RAII `MemoryGovernor` lease guard for managed heavy runtimes (`managed_llama`, `mlx_runtime`,
/// `rewriter_worker`). Clears uncommitted startup reservations on drop unless `mark_loaded()` ran.
pub(crate) struct LocalHeavyLeaseGuard {
    inner_weak: Weak<Mutex<ServiceInner>>,
    kind: HeavyModelKind,
    model_id: String,
    lease_id: u64,
    clear_on_drop: bool,
}

impl LocalHeavyLeaseGuard {
    pub(crate) fn mark_loaded(&mut self) {
        self.clear_on_drop = false;
    }
}

impl Drop for LocalHeavyLeaseGuard {
    fn drop(&mut self) {
        let Some(arc) = (self.lease_id > 0)
            .then(|| self.inner_weak.upgrade())
            .flatten()
        else {
            return;
        };
        let Ok(g) = arc.lock() else { return };
        if self.clear_on_drop {
            g.governor.clear_heavy_model(self.kind, &self.model_id);
        } else {
            g.governor.release_heavy_with_token(
                self.kind,
                &self.model_id,
                self.lease_id,
                Instant::now(),
            );
        }
    }
}

fn gateway_for_dir(
    data_dir: &Path,
    register: Option<&Arc<DoorGatewayRuntime>>,
) -> Option<Arc<DoorGatewayRuntime>> {
    type GatewayMap = Vec<(PathBuf, Weak<DoorGatewayRuntime>)>;
    static MAP: OnceLock<Mutex<GatewayMap>> = OnceLock::new();
    let key = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut map = lock_unpoison(MAP.get_or_init(|| Mutex::new(Vec::new())));
    map.retain(|(p, w)| w.strong_count() > 0 && (register.is_none() || *p != key));
    if let Some(rt) = register {
        map.push((key, Arc::downgrade(rt)));
        return None;
    }
    map.iter().find(|(p, _)| *p == key)?.1.upgrade()
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub(crate) mod mlx_gov {
    use super::*;

    pub(crate) fn acquire(
        data_dir: &Path,
        model_id: &str,
        bytes: u64,
    ) -> Result<Option<(LocalHeavyLeaseGuard, Option<u32>)>, String> {
        let Some(rt) = gateway_for_dir(data_dir, None) else {
            return Ok(None);
        };
        let guard =
            rt.acquire_heavy_lease_sync(HeavyModelKind::LocalChat, model_id, bytes, None)?;
        let ceiling = rt.inner_weak.upgrade().and_then(|arc| {
            let s = lock_unpoison(&arc).governor.snapshot();
            let used = s.total_estimated_bytes.saturating_sub(bytes);
            s.memory_budget_bytes
                .map(|b| (b.saturating_sub(used) >> 30).max(4) as u32)
        });
        Ok(Some((guard, ceiling)))
    }

    pub(crate) fn register(
        data_dir: &Path,
        model_id: String,
        client: Option<Weak<cloak_door::LocalLoopbackClient>>,
        tmp_dir: PathBuf,
    ) {
        let Some(rt) = gateway_for_dir(data_dir, None) else {
            return;
        };
        let g = {
            let mut slot = lock_unpoison(&rt.mlx_lease);
            let next = slot.as_ref().map_or(1, |l| l.0.wrapping_add(1).max(1));
            *slot = Some((next, model_id, client, tmp_dir));
            next
        };
        let weak = Arc::downgrade(&rt);
        rt.runtime_handle.spawn(async move {
            while let Some(rt) = {
                tokio::time::sleep(Duration::from_secs(2)).await;
                weak.upgrade()
            } {
                let alive = lock_unpoison(&rt.mlx_lease)
                    .as_ref()
                    .filter(|l| l.0 == g)
                    .map(mlx_lease_alive);
                if alive != Some(true) {
                    if alive == Some(false) {
                        rt.reconcile_dead_heavy_slots();
                    }
                    break;
                }
            }
        });
    }
}

impl Drop for DoorGatewayRuntime {
    fn drop(&mut self) {
        self.context_backend.detach();
        self.context_backend.cancel_pending_prompt();
    }
}

/// Owned slot inside `ServiceInner` so dropping the last `DesktopService` deterministically
/// unbinds `DoorServer`, halts cover traffic, and stops any local rewriter worker.
pub(crate) struct DoorGatewaySlot {
    rt: OnceLock<Arc<DoorGatewayRuntime>>,
}

impl DoorGatewaySlot {
    pub(crate) fn new_unattached() -> Self {
        Self {
            rt: OnceLock::new(),
        }
    }

    pub(crate) fn attach(&self, rt: Arc<DoorGatewayRuntime>) {
        let _ = self.rt.set(rt);
    }

    pub(crate) fn get(&self) -> Option<Arc<DoorGatewayRuntime>> {
        self.rt.get().cloned()
    }

    /// Lock-free check called from `lifecycle.rs` while holding `ServiceInner`.
    pub(crate) fn is_paranoid_enabled(&self) -> bool {
        self.rt
            .get()
            .is_some_and(|rt| rt.paranoid_enabled_atomic.load(Ordering::Acquire))
    }

    /// Lock-free check called from `lifecycle.rs` while holding `ServiceInner`.
    pub(crate) fn is_paranoid_locked_against(&self, profile: SecurityProfile) -> bool {
        profile != SecurityProfile::AnonCloud && self.is_paranoid_enabled()
    }

    /// Lock-free check called from lifecycle watchdogs while holding `ServiceInner`.
    pub(crate) fn is_hard_suspended(&self) -> bool {
        self.rt
            .get()
            .is_some_and(|rt| rt.hard_suspended_atomic.load(Ordering::Acquire))
    }
}

impl Drop for DoorGatewaySlot {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.get() {
            rt.shutdown_sync();
        }
    }
}

struct CountingDoorUpstream {
    inner: Arc<CompositeUpstreamAdapter>,
    requests_handled: Arc<AtomicU64>,
}

impl CountingDoorUpstream {
    fn count_request(&self) {
        self.requests_handled.fetch_add(1, Ordering::Relaxed);
    }
}

impl UpstreamAdapter for CountingDoorUpstream {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        // Do not increment here: `DoorState` calls `list_models(Local)` internally before every
        // chat completion, while external `GET /v1/models` already increments `app.requests`.
        self.inner.list_models(route)
    }

    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.count_request();
        self.inner.complete(route, openai_body, identity)
    }

    fn complete_stream<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        identity: &'a str,
        redaction_map: Option<cloak_core::RedactionMap>,
    ) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        self.count_request();
        self.inner
            .complete_stream(route, openai_body, identity, redaction_map)
    }

    fn complete_reserved<'a>(
        &'a self,
        route: DoorRoute,
        body: Vec<u8>,
        identity: &'a str,
        amount: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.count_request();
        self.inner.complete_reserved(route, body, identity, amount)
    }

    fn complete_stream_reserved<'a>(
        &'a self,
        route: DoorRoute,
        body: Vec<u8>,
        identity: &'a str,
        map: Option<cloak_core::RedactionMap>,
        amount: u64,
    ) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        self.count_request();
        self.inner
            .complete_stream_reserved(route, body, identity, map, amount)
    }

    fn warm_transport<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, ()> {
        self.inner.warm_transport(route)
    }

    fn teardown_cloud_transports(&self) {
        self.inner.teardown_cloud_transports();
    }

    fn embeddings<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.count_request();
        self.inner.embeddings(route, openai_body)
    }
}

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn load_gateway_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    name: &str,
    recovery: &str,
) -> (Option<T>, Option<String>) {
    let problem = match read_bounded_regular_file_if_present(path, POLICY_MAX_BYTES, name) {
        Ok(None) => return (None, None),
        Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(value) => return (Some(value), None),
            Err(err) => format!("Could not parse {name} ({err})"),
        },
        Err(err) => format!("Could not read {name} ({err})"),
    };
    (None, Some(format!("{problem}; {recovery}.")))
}

fn load_policy_readonly(
    data_dir: &Path,
    fallback: &CloakConfig,
) -> (DoorGatewayPolicy, Option<String>) {
    let (policy, error) = load_gateway_json::<DoorGatewayPolicy>(
        &data_dir.join(DOOR_GATEWAY_POLICY_FILE),
        DOOR_GATEWAY_POLICY_FILE,
        "using safe defaults without overwriting",
    );
    let mut policy = match (policy, &error) {
        (Some(saved), _) => saved,
        (None, None) => {
            let fw = &fallback.firewall_snapshot;
            DoorGatewayPolicy {
                block_secrets: fw.block_secrets,
                mask_entities: fw.mask_entities,
                neural_pii_enabled: fallback.neural_pii,
                cover_traffic: fw.cover,
                rewrite_enabled: fw.rewrite_mode != FirewallRewriteMode::Off,
                ..DoorGatewayPolicy::default()
            }
        }
        (None, Some(_)) => DoorGatewayPolicy::default(),
    };
    if policy.version == 0 {
        policy.version = DOOR_GATEWAY_POLICY_VERSION;
    }
    (policy, error)
}

fn sanitize_policy_cloud_backups(policy: &mut DoorGatewayPolicy) -> bool {
    if let Some((_, plan)) = &policy.cloud_backups
        && !plan.is_valid()
    {
        policy.cloud_backups = None;
        return true;
    }
    false
}

#[derive(Default, Clone)]
struct PolicyFieldPatch {
    block_secrets: Option<bool>,
    mask_entities: Option<bool>,
    neural_pii_enabled: Option<bool>,
    cover_traffic: Option<bool>,
    rewrite_enabled: Option<bool>,
    cloud_backups: Option<(Option<Value>, Option<Value>)>,
    cloud_suspended: Option<bool>,
    preferred_cloud_route: Option<DoorRoute>,
    token_tor: Option<bool>,
}

impl PolicyFieldPatch {
    fn fields(&self) -> [(&'static str, Option<bool>); 7] {
        [
            ("block_secrets", self.block_secrets),
            ("mask_entities", self.mask_entities),
            ("neural_pii_enabled", self.neural_pii_enabled),
            ("cover_traffic", self.cover_traffic),
            ("rewrite_enabled", self.rewrite_enabled),
            ("cloud_suspended", self.cloud_suspended),
            ("token_tor", self.token_tor),
        ]
    }

    fn is_empty(&self) -> bool {
        self.fields().iter().all(|(_, value)| value.is_none())
            && self.cloud_backups.is_none()
            && self.preferred_cloud_route.is_none()
    }

    fn privacy(cover_traffic: bool, rewrite_enabled: bool) -> Self {
        Self {
            cover_traffic: Some(cover_traffic),
            rewrite_enabled: Some(rewrite_enabled),
            ..Self::default()
        }
    }
}

fn append_opt_err(dst: &mut Option<String>, next: String) {
    *dst = Some(match dst.take() {
        Some(prev) => format!("{prev} {next}"),
        None => next,
    });
}

fn with_locked_gateway_file<T>(
    path: &Path,
    name: &str,
    op: impl FnOnce() -> io::Result<T>,
) -> Result<T, String> {
    reject_symlink_path(path).map_err(|e| format!("Refused {name}: {e}"))?;
    with_file_lock(path, || {
        reject_symlink_path(path)?;
        op()
    })
    .map_err(|e| e.to_string())
}

fn write_locked_gateway_json<T: Serialize>(path: &Path, name: &str, val: &T) -> Result<(), String> {
    with_locked_gateway_file(path, name, || {
        let mut bytes = serde_json::to_vec_pretty(val)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        bytes.push(b'\n');
        write_owner_only_atomically(path, &bytes)
    })
}

/// Performs a symlink-checked, field-scoped atomic merge into `<data_dir>/door-gateway-policy.json`
/// (`0600` on Unix, owner-only DACL on Windows). Preserves any unknown keys owned by sibling lanes.
fn persist_policy_fields(
    data_dir: &Path,
    base: &DoorGatewayPolicy,
    patch: PolicyFieldPatch,
) -> Result<DoorGatewayPolicy, String> {
    let path = data_dir.join(DOOR_GATEWAY_POLICY_FILE);
    let bad = |msg: String| io::Error::new(ErrorKind::InvalidData, msg);
    with_locked_gateway_file(&path, DOOR_GATEWAY_POLICY_FILE, || {
        let mut obj: Map<String, Value> = match read_bounded_regular_file_if_present(
            &path,
            POLICY_MAX_BYTES,
            DOOR_GATEWAY_POLICY_FILE,
        ) {
            Ok(None) => serde_json::to_value(base)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default(),
            Ok(Some(bytes)) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Object(map)) => map,
                Ok(_) => {
                    return Err(bad(format!(
                        "{DOOR_GATEWAY_POLICY_FILE} is not a JSON object; refusing to overwrite."
                    )));
                }
                Err(e) => {
                    return Err(bad(format!(
                        "{DOOR_GATEWAY_POLICY_FILE} could not be parsed ({e}); refusing to overwrite."
                    )));
                }
            },
            Err(e) => {
                return Err(io::Error::other(format!(
                    "Could not inspect {DOOR_GATEWAY_POLICY_FILE} ({e}); refusing to overwrite."
                )));
            }
        };
        obj.insert("version".into(), json!(DOOR_GATEWAY_POLICY_VERSION));
        for (key, value) in patch.fields() {
            if let Some(value) = value {
                obj.insert(key.into(), Value::Bool(value));
            }
        }
        if let Some(route) = patch.preferred_cloud_route {
            obj.insert("preferred_cloud_route".into(), json!(route));
        }
        if let Some((expected, next)) = patch.cloud_backups {
            // Check the reviewed field under the same file lock as the write,
            // including when a session change requires undoing our own edit.
            if obj.get("cloud_backups").filter(|v| !v.is_null()) != expected.as_ref() {
                return Err(io::Error::other(
                    "App backups changed. Review the current order.",
                ));
            }
            match next {
                Some(val) => {
                    obj.insert("cloud_backups".into(), val);
                }
                None => {
                    obj.remove("cloud_backups");
                }
            }
        }
        let val = Value::Object(obj);
        let mut parsed: DoorGatewayPolicy = serde_json::from_value(val.clone())
            .map_err(|e| bad(format!("Invalid {DOOR_GATEWAY_POLICY_FILE} schema: {e}")))?;
        parsed.version = DOOR_GATEWAY_POLICY_VERSION;
        let mut bytes = serde_json::to_vec_pretty(&val)
            .map_err(|e| bad(format!("Could not encode {DOOR_GATEWAY_POLICY_FILE}: {e}")))?;
        bytes.push(b'\n');
        write_owner_only_atomically(&path, &bytes).map_err(|e| {
            io::Error::other(format!("Could not write {DOOR_GATEWAY_POLICY_FILE}: {e}"))
        })?;
        Ok(parsed)
    })
}

/// Only explicit desktop choices override the imported Cloak configuration.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreferences {
    pub free_memory: FreeMemory,
    pub proof_freshness: ProofFreshness,
    pub venice_all_tiers: bool,
    // Older settings leave billing to the imported Mac configuration.
    pub venice_pays: Option<cloak_core::VenicePays>,
}

impl ModelPreferences {
    fn apply(self, config: &mut CloakConfig) {
        config.free_memory = self.free_memory;
        config.proof_freshness = self.proof_freshness;
        config.venice_all_tiers = self.venice_all_tiers;
        if let Some(pays) = self.venice_pays {
            config.venice_pays = pays;
        }
    }
}

fn config_dirs<'a>(data_dir: &'a Path, host: Option<&'a Path>) -> impl Iterator<Item = &'a Path> {
    std::iter::once(data_dir).chain(host.filter(|dir| *dir != data_dir))
}

fn read_cfg_json<T: serde::de::DeserializeOwned>(path: PathBuf, max_bytes: u64) -> Option<T> {
    let label = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let bytes = read_bounded_regular_file_if_present(&path, max_bytes, label).ok()??;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn load_readonly_cloak_config(
    data_dir: &Path,
    readonly_host_dir: Option<&Path>,
) -> CloakConfig {
    let mut cfg = config_dirs(data_dir, readonly_host_dir)
        .find_map(crate::host_readonly::read_legacy_config)
        .unwrap_or_default();
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Settings {
        model_preferences: Option<ModelPreferences>,
    }
    if let Some(Settings {
        model_preferences: Some(models),
    }) = read_cfg_json(data_dir.join("settings-prefs.json"), 4 << 20)
    {
        models.apply(&mut cfg);
    }
    if let Some(pearl) = read_cfg_json::<PearlPersistedState>(pearl_state_path(data_dir), 4 << 20) {
        cfg.pearl_residency = pearl.profile.residency;
        cfg.pearl_custom_base_url = pearl.profile.custom_base_url;
        cfg.pearl_tor = pearl.profile.via_tor;
    }
    if let Some(state) = read_cfg_json::<cloak_core::BlackthornPersistedState>(
        cloak_core::blackthorn::blackthorn_state_path(data_dir),
        4 << 20,
    ) {
        cfg.blackthorn_connection_mode = state.config.connection_mode;
        if let Ok(port) = cloak_core::validate_blackthorn_port(state.config.bridge_port) {
            cfg.blackthorn_port = port;
        }
        cfg.blackthorn_tor = state.config.via_tor_attestation;
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FireworksStateFile {
        #[serde(default)]
        residency: FireworksResidency,
    }
    if let Some(fw) =
        read_cfg_json::<FireworksStateFile>(data_dir.join("fireworks_state.json"), 64 * 1024)
    {
        cfg.fireworks_residency = fw.residency;
    }
    zkapi::load_zkapi_care_overlay(data_dir, &mut cfg);
    if let Some(policy) = read_cfg_json::<DoorGatewayPolicy>(
        data_dir.join(DOOR_GATEWAY_POLICY_FILE),
        POLICY_MAX_BYTES,
    ) && let Some(token_tor) = policy.token_tor
    {
        cfg.firewall_snapshot.token_tor = token_tor;
    }
    cfg
}

fn open_credentials_non_mutating(data_dir: &Path, fixture_mode: bool) -> EncryptedCredentialStore {
    let cred_path = data_dir.join("credentials.enc");
    let locked = |reason: String| {
        EncryptedCredentialStore::open_locked(&cred_path, SecretStore::new(data_dir), reason)
    };
    if fixture_mode {
        return locked("Fixture pilot isolates host cloud credentials.".into());
    }
    if reject_symlink_path(&cred_path).is_err()
        || !fs::symlink_metadata(&cred_path).is_ok_and(|m| m.is_file() && !m.is_symlink())
    {
        return locked("No saved cloud credentials store yet.".into());
    }
    EncryptedCredentialStore::open(&cred_path, SecretStore::new(data_dir))
        .unwrap_or_else(|err| locked(format!("Cloud credentials vault is locked ({err}).")))
}

#[cfg(unix)]
fn is_non_symlink_unix_socket(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && unix_socket_owned_by_self(path)
        && fs::symlink_metadata(path)
            .ok()
            .is_some_and(|m| m.file_type().is_socket())
}

/// Discovers a candidate managed Tor SOCKS5 proxy (TCP env or Unix domain socket).
/// Unconditionally returns `None` when `tor_available == false` and never hardcodes port `9050`.
pub fn discover_managed_tor_endpoint_in(data_dir: &Path, tor_available: bool) -> Option<String> {
    discover_live_tor_proxy(data_dir, None, tor_available)
}

pub(crate) fn discover_live_tor_proxy(
    data_dir: &Path,
    readonly_host_dir: Option<&Path>,
    tor_available: bool,
) -> Option<String> {
    if !tor_available {
        return None;
    }
    if let Some(port) = std::env::var("CLOAK_TOR_SOCKS_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
    {
        return Some(format!("socks5h://127.0.0.1:{port}"));
    }
    #[cfg(unix)]
    {
        if let Some(unix) = std::env::var("CLOAK_TOR_SOCKS_UNIX").ok().and_then(|s| {
            let t = s.trim();
            let p = (!t.is_empty()).then(|| PathBuf::from(t))?;
            let abs = if p.is_absolute() {
                p
            } else {
                std::env::current_dir().ok()?.join(p)
            };
            is_non_symlink_unix_socket(&abs)
                .then(|| abs.to_str().map(str::to_owned))
                .flatten()
        }) {
            return Some(unix);
        }
        for dir in config_dirs(data_dir, readonly_host_dir) {
            let extra = (dir == default_data_dir())
                .then(|| default_tor_unix_socket_path(&default_runtime_dir()));
            if let Some(s) = [dir.join("run"), dir.to_path_buf(), dir.join("tor")]
                .iter()
                .map(|d| default_tor_unix_socket_path(d))
                .chain(extra)
                .find(|s| is_non_symlink_unix_socket(s))
                .and_then(|s| s.to_str().map(str::to_owned))
            {
                return Some(s);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (data_dir, readonly_host_dir);
    None
}

fn parse_loopback_socks_addr(url: &str, label: &str) -> Result<SocketAddr, String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("socks5h://")
        .or_else(|| trimmed.strip_prefix("socks5://"))
        .ok_or_else(|| format!("{label} proxy endpoint '{trimmed}' must use socks5 or socks5h."))?;
    let host_port = rest
        .split('/')
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    let addr = if let Ok(sa) = host_port.parse::<SocketAddr>() {
        sa
    } else if let Some((host, port_str)) = host_port.rsplit_once(':')
        && host.eq_ignore_ascii_case("localhost")
    {
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| {
                format!("{label} proxy endpoint '{host_port}' is missing a valid port.")
            })?;
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
    } else {
        return Err(format!(
            "{label} proxy endpoint '{host_port}' is not a valid loopback address."
        ));
    };
    (addr.ip().is_loopback() && addr.port() != 0)
        .then_some(addr)
        .ok_or_else(|| "Refused non-loopback Tor SOCKS5 proxy address.".into())
}

fn probe_tor_raw_reachable_sync(raw: &str) -> bool {
    #[cfg(unix)]
    {
        let t = raw.trim();
        let sock = t.strip_prefix("unix://").or_else(|| {
            ["socks5h://", "socks5://", ""]
                .into_iter()
                .find_map(|p| t.strip_prefix(p).filter(|s| s.starts_with('/')))
        });
        if let Some(sock_path) = sock {
            let p = Path::new(sock_path);
            return is_non_symlink_unix_socket(p) && UnixStream::connect(p).is_ok();
        }
    }
    parse_loopback_socks_addr(raw, "Tor")
        .is_ok_and(|addr| TcpStream::connect_timeout(&addr, TOR_CONNECT_TIMEOUT).is_ok())
}

pub(super) fn resolve_tor_socket_addr(
    proxy: &str,
    label: &str,
) -> Result<(TorSocksResolver, SocketAddr), String> {
    let resolver = TorSocksResolver::new(Some(proxy.to_owned()));
    let url = resolver.resolve_proxy_url("Managed Tor SOCKS5 proxy is not active.")?;
    let addr = parse_loopback_socks_addr(&url, label)?;
    Ok((resolver, addr))
}

fn probe_rewriter(data_dir: &Path, readonly_host_dir: Option<&Path>) -> RewriterProbe {
    let binary_available = locate_llama_server().is_some();
    let (model_label, model_installed) = match rewording_model() {
        Ok(pin) => {
            let installed = config_dirs(data_dir, readonly_host_dir)
                .any(|d| inspect_rewording_model(&default_models_dir(d), &pin).installed);
            (pin.label, installed)
        }
        Err(_) => ("Pinned prompt rewriter".into(), false),
    };
    RewriterProbe {
        checked_at: Some(Instant::now()),
        model_label,
        model_installed,
        binary_available,
    }
}

fn configured_rewrite_mode(enabled: bool, mode: FirewallRewriteMode) -> FirewallRewriteMode {
    match (enabled, mode) {
        (false, _) => FirewallRewriteMode::Off,
        (true, FirewallRewriteMode::Off) => FirewallRewriteMode::Review,
        (true, mode) => mode,
    }
}

fn profile_rewrite_mode(
    profile: SecurityProfile,
    mode: FirewallRewriteMode,
) -> FirewallRewriteMode {
    if mode == FirewallRewriteMode::Off && profile.enforces_prompt_rewriting() {
        FirewallRewriteMode::Review
    } else {
        mode
    }
}

fn apply_policy_to_config(c: &mut CloakConfig, policy: &DoorGatewayPolicy) {
    c.firewall_snapshot.block_secrets = policy.block_secrets;
    c.firewall_snapshot.mask_entities = policy.mask_entities;
    c.neural_pii = policy.neural_pii_enabled;
    if let Some(token_tor) = policy.token_tor {
        c.firewall_snapshot.token_tor = token_tor;
    }
}

fn apply_firewall_profile(
    cfg: &mut CloakConfig,
    profile: SecurityProfile,
    cover: bool,
    mode: FirewallRewriteMode,
) {
    let fw = &mut cfg.firewall_snapshot;
    fw.security_profile = profile;
    fw.cover = cover || profile.enforces_tor_and_cover();
    fw.rewrite_mode = profile_rewrite_mode(profile, mode);
    if profile.enforces_tor_and_cover() {
        fw.token_tor = true;
    }
    if !profile.allows_boundless_attribution() {
        fw.boundless_attribution = false;
    }
}

async fn shutdown_server(server: DoorServer) {
    let listener = server.abort_handle();
    if tokio::time::timeout(SHUTDOWN_TIMEOUT, server.shutdown())
        .await
        .is_err()
    {
        listener.abort();
        eprintln!("Connected Apps shutdown timed out after 2 seconds. Aborted the listener.");
    }
}

fn invalid_port_message() -> String {
    format!(
        "CloakDoor port must be between {MIN_DOOR_PORT} and {MAX_DOOR_PORT} (loopback 127.0.0.1 only)."
    )
}

struct DoorGatewayInit {
    data_dir: PathBuf,
    readonly_host_dir: Option<PathBuf>,
    fixture_mode: bool,
    runtime_handle: Handle,
    inner_weak: Weak<Mutex<ServiceInner>>,
    share_manager: Arc<ShareRuntimeManager>,
    swarm_proposals_epoch: Arc<AtomicU64>,
    initial_profile: SecurityProfile,
    initial_paused: bool,
    initial_offline: bool,
    initial_tor_available: bool,
}

impl DoorGatewayRuntime {
    pub(super) fn client_port(&self) -> u16 {
        let state = lock_unpoison(&self.state);
        state.bound_port.unwrap_or(state.configured_port)
    }

    pub(crate) fn is_readonly_or_closed(&self) -> bool {
        self.fixture_mode || self.has_external_readonly_host || self.closed.load(Ordering::Acquire)
    }

    fn cover_history(&self) -> &CoverLog {
        self.cover_log
            .get_or_init(|| Arc::new(CoverLog::open(self.data_dir.join("cover-log.jsonl"))))
    }

    fn new(init: DoorGatewayInit) -> Arc<Self> {
        let DoorGatewayInit {
            data_dir,
            readonly_host_dir,
            fixture_mode,
            runtime_handle,
            inner_weak,
            share_manager,
            swarm_proposals_epoch,
            initial_profile,
            initial_paused,
            initial_offline,
            initial_tor_available,
        } = init;
        let has_external_readonly_host = readonly_host_dir
            .as_deref()
            .is_some_and(|ro| ro != data_dir);
        let writable = !fixture_mode && !has_external_readonly_host;
        let mut cfg = load_readonly_cloak_config(&data_dir, readonly_host_dir.as_deref());
        let (mut policy, mut policy_error) = load_policy_readonly(&data_dir, &cfg);
        let (persisted_paranoid, paranoid_err) = load_gateway_json::<ParanoidPersistedState>(
            &data_dir.join(PARANOID_STATE_FILE),
            PARANOID_STATE_FILE,
            "keeping file intact",
        );
        if let Some(err) = paranoid_err {
            append_opt_err(&mut policy_error, err);
        }
        let configured_port = cfg.door_port.clamp(MIN_DOOR_PORT, MAX_DOOR_PORT);
        let configured_local_url = cfg.local_server_url.clone();
        cfg.door_port = configured_port;
        cfg.door_paused = initial_paused;
        cfg.offline_session_enforced = initial_offline;
        apply_policy_to_config(&mut cfg, &policy);
        // A newer choice supersedes a legacy cloud default. A saved picker value alone
        // must never turn a local or suspended profile into a cloud connection.
        if cfg.default_route.is_cloud()
            && !policy.cloud_suspended
            && let Some(route) = policy.preferred_cloud_route.filter(|r| r.is_cloud())
        {
            cfg.default_route = route;
        }
        if sanitize_policy_cloud_backups(&mut policy) {
            append_opt_err(
                &mut policy_error,
                format!(
                    "Ignored invalid cloud_backups in {DOOR_GATEWAY_POLICY_FILE} without overwriting."
                ),
            );
        } else if let Some((enabled, ref plan)) = policy.cloud_backups {
            cfg.smart_auto_failover = enabled;
            cfg.cloud_backup_plan = Some(plan.clone());
        }
        let mut rewrite_mode =
            configured_rewrite_mode(policy.rewrite_enabled, cfg.firewall_snapshot.rewrite_mode);
        apply_firewall_profile(
            &mut cfg,
            initial_profile,
            policy.cover_traffic,
            rewrite_mode,
        );
        let mut security_profile = initial_profile;
        // Before 0.12 the switch and restore target lived in config.json.
        // Keep using them until a newer choice exists, including after a restart.
        let saved_save_history = persisted_paranoid
            .as_ref()
            .and_then(|p| p.saved_save_history);
        if let Some(pstate) = persisted_paranoid {
            cfg.paranoid_mode_enabled = pstate.enabled;
            cfg.paranoid_saved_posture = pstate.saved_posture;
        }
        let paranoid_enabled = cfg.paranoid_mode_enabled;
        if paranoid_enabled {
            cfg.enforce_paranoid_locks();
            security_profile = SecurityProfile::AnonCloud;
            rewrite_mode = FirewallRewriteMode::Review;
            policy.cover_traffic = true;
            policy.rewrite_enabled = true;
        } else {
            cfg.paranoid_saved_posture = None;
        }

        let fallback_local_url = Arc::new(Mutex::new(configured_local_url));
        let fallback = Arc::clone(&fallback_local_url);
        let owner = inner_weak.clone();
        let local_adapter = LoopbackUpstreamAdapter::from_resolver(move || {
            use cloak_door::{LocalLoopbackClient, LocalServerError::NotConnected};

            let service = owner.upgrade().ok_or(NotConnected)?;
            let (managed, llama) = {
                let g = lock_unpoison(&service);
                let agent = &g.workspace_agent;
                (
                    agent.managed_mlx_endpoint.clone(),
                    Arc::clone(&agent.managed_llama),
                )
            };
            // A stopped authenticated engine must not fall through to a different server.
            if let Some(ep) = managed {
                return match ep.client {
                    Some(c) => c.0.upgrade().as_deref().cloned().ok_or(NotConnected),
                    None => LocalLoopbackClient::new(ep.base_url),
                };
            }
            let url = llama
                .base_url()
                .or_else(|| lock_unpoison(&fallback).clone())
                .or_else(|| std::env::var("CLOAK_LOCAL_SERVER_URL").ok())
                .ok_or(NotConnected)?;
            LocalLoopbackClient::new(url)
        });
        let creds = Arc::new(Mutex::new(open_credentials_non_mutating(
            &data_dir,
            fixture_mode,
        )));
        let route_settings = Arc::new(Mutex::new(CloudRouteSettings::from_config(&cfg)));
        let composite_tor_holder: Arc<Mutex<Weak<Self>>> = Arc::new(Mutex::new(Weak::new()));
        let tor_ref = Arc::clone(&composite_tor_holder);
        let surplus_gate = Arc::new(tokio::sync::Mutex::new(()));
        let tempo_gate = Arc::new(tokio::sync::Mutex::new(()));
        let mut composite_builder = CompositeUpstreamAdapter::new(
            Arc::new(local_adapter),
            Arc::clone(&creds),
            route_settings,
        )
        .with_data_dir(data_dir.clone())
        .with_surplus_gate(Arc::clone(&surplus_gate))
        .with_tempo_gate(Arc::clone(&tempo_gate))
        .with_cloak_tor(Arc::new(move || {
            let rt = lock_unpoison(&tor_ref).upgrade()?;
            let generation = rt.live_tor_generation(&lock_unpoison(&rt.state))?;
            rt.resolve_tor_addr(generation, &rt.discover_tor_proxy()?)
        }));
        if writable {
            composite_builder = composite_builder
                .with_tempo_deposit_path(Some(data_dir.join("tempo-deposit.json")));
        }
        let composite = Arc::new(composite_builder);
        let requests_handled = Arc::new(AtomicU64::new(0));
        let upstream = Arc::new(CountingDoorUpstream {
            inner: Arc::clone(&composite),
            requests_handled: Arc::clone(&requests_handled),
        });
        let spend_ledger = if writable {
            let (read_dir, write_dir) = (data_dir.clone(), data_dir.clone());
            composite.set_surplus_guard_hooks(
                Arc::new(move || {
                    crate::domains::workspace_agent::runtime::read_surplus_payment_guard(&read_dir)
                }),
                Arc::new(move |guard| {
                    crate::domains::workspace_agent::runtime::persist_surplus_payment_guard(
                        &write_dir, guard, None,
                    )
                }),
            );
            SpendLedger::start_desktop(&data_dir, 200)
        } else {
            SpendLedger::in_memory()
        };
        let mut door_state = DoorState::new(cfg, spend_ledger, upstream)
            .with_apps_path(data_dir.join("connected-apps.json"));
        if policy.cloud_suspended {
            door_state.set_connected_app_route(DoorRoute::Local);
        }
        if writable {
            door_state = door_state.with_boundless(Arc::clone(&composite));
        }
        let (cover_nudge_tx, zkapi_nudge_tx, rewriter_stop_tx) = (
            watch::channel(0u64).0,
            watch::channel(0u64).0,
            watch::channel(0u64).0,
        );

        #[cfg(unix)]
        let tor_manager = Arc::new(TorManager::new(&data_dir).with_unix_socket_dir(&data_dir));
        #[cfg(not(unix))]
        let tor_manager = Arc::new(TorManager::new(&data_dir));
        let context_backend = Arc::new(DesktopContextBackend::new(
            &data_dir,
            door_state.clone(),
            Arc::clone(&tor_manager),
            inner_weak.clone(),
            !writable,
            share_manager,
            swarm_proposals_epoch,
        ));
        door_state.set_context_backend(Arc::clone(&context_backend) as Arc<dyn ContextBackend>);
        let neural_pii = Arc::new(DesktopNeuralPii::new(
            data_dir.join("models").join("newmean-pii"),
        ));
        door_state.set_neural_pii(Arc::clone(&neural_pii) as Arc<dyn NeuralSpanDetector>);

        let rt = Arc::new(Self {
            data_dir,
            readonly_host_dir,
            has_external_readonly_host,
            fixture_mode,
            runtime_handle,
            inner_weak,
            fallback_local_url,
            credentials: creds,
            cred_reload_lock: Mutex::new(()),
            composite,
            door_state,
            context_backend,
            neural_pii,
            surplus_gate,
            tempo_gate,
            requests_handled,
            generation: AtomicU64::new(1),
            server_gen: AtomicU64::new(1),
            cover_gen: AtomicU64::new(0),
            paranoid_enabled_atomic: AtomicBool::new(paranoid_enabled),
            hard_suspended_atomic: AtomicBool::new(false),
            zkapi_client_attached: AtomicBool::new(false),
            tor_probe_inflight: AtomicBool::new(false),
            tor_start_inflight: AtomicBool::new(false),
            tor_gen: AtomicU64::new(0),
            rewriter_probe_inflight: AtomicBool::new(false),
            rewriter_probe_gen: AtomicU64::new(0),
            tor_manager,
            bootstrapped: AtomicBool::new(false),
            pause_save_pending: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            server_op_lock: Mutex::new(()),
            paranoid_op_lock: Mutex::new(()),
            policy_io_lock: Mutex::new(()),
            state: Mutex::new(DoorStateCell {
                data: MutableDoorState {
                    enabled: false,
                    paused: initial_paused,
                    configured_port,
                    bound_port: None,
                    running: false,
                    suspended_by_lock: false,
                    suspend_reason: None,
                    offline: initial_offline,
                    tor_available_flag: initial_tor_available,
                    security_profile,
                    policy,
                    rewrite_mode,
                    saved_save_history,
                    bind_error: None,
                    action_error: None,
                    policy_error,
                },
                server: None,
            }),
            cover_ctrl: Mutex::new(CoverSessionController::default()),
            cover_log: OnceLock::new(),
            cover_nudge_tx,
            zkapi_nudge_tx,
            zkapi_cache: Mutex::new(zkapi::ZkApiRuntimeCache::default()),
            cover_task: Mutex::new(None),
            tor_cache: Mutex::new(None),
            tor_probe: Mutex::new(None),
            local_model_start: tokio::sync::Mutex::new(()),
            rewriter_worker: Arc::new(ManagedLlamaRuntime::new()),
            rewriter_start_lock: tokio::sync::Mutex::new(()),
            rewriter_stop_tx,
            rewriter_probe: Mutex::new(None),
            mlx_lease: Mutex::new(None),
            paranoid_status_cache: Mutex::new(None),
        });
        gateway_for_dir(&rt.data_dir, Some(&rt));
        *lock_unpoison(&composite_tor_holder) = Arc::downgrade(&rt);
        rt.sync_guest_transports();
        let rw_weak = Arc::downgrade(&rt);
        let reworder: Reworder = Arc::new(move |texts: Vec<String>| {
            let weak = rw_weak.clone();
            Box::pin(async move {
                let rt = weak
                    .upgrade()
                    .ok_or_else(|| DoorFailure::from(RewriteStop::Stopped))?;
                rt.reword_texts_for_door(texts).await
            })
        });
        rt.door_state.set_reworder(reworder);
        // Door requests do not advance the ledger cursor. Wake the UI without passing request data.
        let mut activity = rt.door_state.watch_activity();
        let weak = Arc::downgrade(&rt);
        rt.runtime_handle.spawn(async move {
            while activity.changed().await.is_ok()
                && let Some(rt) = weak.upgrade()
            {
                rt.notify_ui();
            }
        });
        rt.trigger_rewriter_probe_async();
        rt
    }

    fn rewriter_suspended(&self) -> bool {
        let st = lock_unpoison(&self.state);
        self.closed.load(Ordering::Acquire)
            || st.offline
            || st.suspended_by_lock
            || st.paused
            || !st.security_profile.allows_any_cloud()
    }

    fn active_mlx_model_id(&self) -> Option<String> {
        let mut slot = lock_unpoison(&self.mlx_lease);
        if slot.as_ref().is_some_and(|l| !mlx_lease_alive(l)) {
            *slot = None;
        }
        slot.as_ref().map(|l| l.1.clone())
    }

    fn active_llama_id(g: &ServiceInner) -> Option<String> {
        let st = g.workspace_agent.managed_llama.status();
        st.running.then_some(st.model_id).flatten()
    }

    fn reconcile_dead_heavy_slots(&self) {
        let (rewriter_up, mlx_id) = (
            self.rewriter_worker.status().running,
            self.active_mlx_model_id(),
        );
        let Some(arc) = self.inner_weak.upgrade() else {
            return;
        };
        let g = lock_unpoison(&arc);
        let llama_id = Self::active_llama_id(&g);
        let mlx_ep_id = g
            .workspace_agent
            .managed_mlx_endpoint
            .as_ref()
            .and_then(|ep| ep.live_identity().map(|(s, _)| s));
        for slot in g.governor.snapshot().resident_heavy_slots {
            let dead = slot.in_flight == 0
                && match slot.kind {
                    HeavyModelKind::Rewriter => !rewriter_up,
                    HeavyModelKind::LocalChat => {
                        let id = Some(slot.model_id.as_str());
                        llama_id.as_deref() != id && mlx_id.as_deref() != id && mlx_ep_id != id
                    }
                };
            if dead {
                g.governor.clear_heavy_model(slot.kind, &slot.model_id);
            }
        }
    }

    fn touch_resident_heavy(
        &self,
        kind: HeavyModelKind,
        hint: Option<&str>,
    ) -> Option<LocalHeavyLeaseGuard> {
        let arc = self.inner_weak.upgrade()?;
        let mlx_id = (kind == HeavyModelKind::LocalChat)
            .then(|| self.active_mlx_model_id())
            .flatten();
        let g = lock_unpoison(&arc);
        let llama_id = (kind == HeavyModelKind::LocalChat)
            .then(|| Self::active_llama_id(&g))
            .flatten();
        let slots = g.governor.snapshot().resident_heavy_slots;
        let slot = [hint.map(str::to_owned), mlx_id, llama_id]
            .into_iter()
            .flatten()
            .find_map(|id| slots.iter().find(|s| s.kind == kind && s.model_id == id))?;
        let plan =
            g.governor
                .acquire_heavy(kind, &slot.model_id, slot.estimated_bytes, Instant::now());
        (plan.lease_id > 0).then(|| LocalHeavyLeaseGuard {
            inner_weak: self.inner_weak.clone(),
            kind,
            model_id: slot.model_id.clone(),
            lease_id: plan.lease_id,
            clear_on_drop: false,
        })
    }

    fn acquire_heavy_lease_sync(
        &self,
        kind: HeavyModelKind,
        model_id: &str,
        bytes: u64,
        svc: Option<&DesktopService>,
    ) -> Result<LocalHeavyLeaseGuard, String> {
        let arc = self
            .inner_weak
            .upgrade()
            .ok_or("Cloak desktop service stopped.")?;
        let acquire_once = || -> AcquireHeavyPlan {
            self.reconcile_dead_heavy_slots();
            lock_unpoison(&arc)
                .governor
                .acquire_heavy(kind, model_id, bytes, Instant::now())
        };
        let mut plan = acquire_once();
        let (mut em, mut ea, mut tokens) = (Vec::new(), Vec::new(), Vec::new());
        if plan.lease_id == 0 && plan.awaiting_work_preemption {
            #[cfg(feature = "pack-p2p-serving")]
            if plan.preempt_work_leases.contains(&WorkLeaseKind::Antseed) {
                let colony = lock_unpoison(&arc).antseed.colony.clone();
                self.run_on_rt_sync("cloak-gov-preempt", move |h| {
                    let _ = colony
                        .stop_and_confirm(h, "Paused to free memory for foreground local model.");
                });
            }
            (em, ea, tokens) = (
                plan.evict_model_reservations,
                plan.evict_auxiliary_reservations,
                plan.preempt_work_lease_tokens,
            );
            plan = acquire_once();
        }
        em.extend(plan.evict_model_reservations);
        ea.extend(plan.evict_auxiliary_reservations);
        tokens.extend(plan.preempt_work_lease_tokens);
        if plan.lease_id == 0 {
            let g = lock_unpoison(&arc);
            for t in &tokens {
                g.governor
                    .abort_work_lease_preemption(t.kind, Some(t.lease_id));
            }
            g.governor
                .restore_unconfirmed_evictions(&em, &ea, Instant::now());
            let gib = (bytes as f64) / (1u64 << 30) as f64;
            return Err(format!(
                "Not enough available memory to load this model (needs ~{gib:.1} GiB). \
                 Stop active workloads or choose a smaller model."
            ));
        }
        em.retain(|ev| match ev.kind {
            HeavyModelKind::Rewriter => {
                self.rewriter_stop_tx
                    .send_modify(|n| *n = n.wrapping_add(1));
                let _ = self.rewriter_worker.stop();
                false
            }
            HeavyModelKind::LocalChat => {
                let llama = Arc::clone(&lock_unpoison(&arc).workspace_agent.managed_llama);
                if llama.status().model_id.as_deref() == Some(ev.model_id.as_str()) {
                    let _ = llama.stop();
                    false
                } else {
                    self.active_mlx_model_id().as_deref() == Some(ev.model_id.as_str())
                }
            }
        });
        ea.retain(|ev| match ev.kind {
            AuxiliaryRuntimeKind::NeuralPii => {
                let _ = self.neural_pii.invalidate();
                false
            }
            AuxiliaryRuntimeKind::SupertonicVoice
                if svc.is_some_and(|s| s.voice_unload_if_idle(Duration::ZERO)) =>
            {
                false
            }
            AuxiliaryRuntimeKind::VisionProjector
            | AuxiliaryRuntimeKind::SupertonicVoice
            | AuxiliaryRuntimeKind::RagEmbedder
            | AuxiliaryRuntimeKind::DecisionModel
            | AuxiliaryRuntimeKind::SidecarProverWorker
            | AuxiliaryRuntimeKind::NotebookPython
            | AuxiliaryRuntimeKind::NotebookWasm => true,
        });
        if !em.is_empty() || !ea.is_empty() {
            let g = lock_unpoison(&arc);
            g.governor
                .restore_unconfirmed_evictions(&em, &ea, Instant::now());
            let snap = g.governor.snapshot();
            if snap
                .memory_budget_bytes
                .is_some_and(|b| snap.total_estimated_bytes > b)
            {
                g.governor.clear_heavy_model(kind, model_id);
                return Err(
                    "Stop the running local MLX/TensorFold server or other active runtime \
                     to free memory before loading this model."
                        .into(),
                );
            }
        }
        Ok(LocalHeavyLeaseGuard {
            inner_weak: self.inner_weak.clone(),
            kind,
            model_id: model_id.to_owned(),
            lease_id: plan.lease_id,
            clear_on_drop: true,
        })
    }

    fn rewriter_can_stay_warm(&self) -> bool {
        host_ram_gib() >= 32
            && self.door_state.config().free_memory.after() != Some(Duration::ZERO)
            && self.rewriter_worker.status().running
            && self.inner_weak.upgrade().is_some_and(|arc| {
                let s = lock_unpoison(&arc).governor.snapshot();
                s.memory_budget_bytes
                    .is_some_and(|b| b >= 24 << 30 && s.total_estimated_bytes <= b)
            })
    }

    async fn reword_texts_for_door(
        self: &Arc<Self>,
        texts: Vec<String>,
    ) -> Result<Vec<String>, DoorFailure> {
        // Subscribe before inspecting the model so a stop during discovery is visible too.
        let mut stop_rx = self.rewriter_stop_tx.subscribe();
        if self.rewriter_suspended() {
            return Err(RewriteStop::Stopped.into());
        }
        let cfg = self.door_state.config();
        let eff = cfg.effective_security_profile();
        let mandatory = cfg.paranoid_mode_enabled || eff.enforces_prompt_rewriting();
        let mode = lock_unpoison(&self.state).rewrite_mode;
        if !mandatory && mode == FirewallRewriteMode::Off {
            return Ok(texts);
        }
        let probe = if let Some(cached) = lock_unpoison(&self.rewriter_probe).clone()
            && cached.is_fresh()
        {
            cached
        } else {
            let data_dir = self.data_dir.clone();
            let ro_dir = self.readonly_host_dir.clone();
            let fresh =
                tokio::task::spawn_blocking(move || probe_rewriter(&data_dir, ro_dir.as_deref()))
                    .await
                    .map_err(|_| DoorFailure::from(RewriteStop::Stopped))?;
            *lock_unpoison(&self.rewriter_probe) = Some(fresh.clone());
            fresh
        };
        if stop_rx.has_changed().unwrap_or(true) || self.rewriter_suspended() {
            return Err(RewriteStop::Stopped.into());
        }
        if !probe.model_installed || !probe.binary_available {
            let mut err = DoorFailure::from(RewriteStop::Stopped);
            (err.code, err.message) = if !probe.model_installed {
                (
                    "rewording_model_missing",
                    format!(
                        "Prompt rewriting is on, but {} is not installed yet, so nothing was \
                         sent. Download it in Local Models, then try again.",
                        probe.model_label
                    ),
                )
            } else {
                (
                    "rewording_worker_missing",
                    "Prompt rewriting is on, but llama-server is not available on this device, \
                     so nothing was sent."
                        .into(),
                )
            };
            return Err(err);
        }
        let chars = rewrite::characters(&texts);
        let deadline = rewrite::deadline(chars);
        let lease_slot: Mutex<Option<LocalHeavyLeaseGuard>> = Mutex::new(None);
        let outcome = tokio::select! {
            biased;
            _ = stop_rx.changed() => Err(RewriteStop::Stopped),
            res = rewrite::reword(
                &texts,
                self.ensure_rewriter_worker(deadline, &lease_slot),
                deadline,
                std::future::pending(),
            ) => res,
        };
        drop(lock_unpoison(&lease_slot).take());
        if matches!(
            outcome,
            Err(RewriteStop::Cancelled | RewriteStop::TimedOut | RewriteStop::Stopped)
        ) && let Ok(_guard) = self.rewriter_start_lock.try_lock()
            && self.rewriter_worker.base_url().is_none()
        {
            let worker = Arc::clone(&self.rewriter_worker);
            let _ = tokio::task::spawn_blocking(move || {
                let _ = worker.stop();
            })
            .await;
            self.clear_rewriter_governor_slot();
        }
        outcome.map_err(DoorFailure::from)
    }

    async fn ensure_rewriter_worker(
        self: &Arc<Self>,
        startup: Duration,
        lease_slot: &Mutex<Option<LocalHeavyLeaseGuard>>,
    ) -> Option<String> {
        let _guard = self.rewriter_start_lock.lock().await;
        if self.rewriter_suspended() {
            return None;
        }
        if let Some(base) = self.rewriter_worker.base_url() {
            let mid = self.rewriter_worker.status().model_id;
            *lock_unpoison(lease_slot) =
                self.touch_resident_heavy(HeavyModelKind::Rewriter, mid.as_deref());
            return Some(base);
        }
        let pin = rewording_model().ok()?;
        let data_dir = self.data_dir.clone();
        let ro_dir = self.readonly_host_dir.clone();
        let spec = pin.clone();
        let (models_dir, weights, worker_bin, est_bytes) = tokio::task::spawn_blocking(move || {
            let worker_bin = locate_llama_server()?;
            for dir in config_dirs(&data_dir, ro_dir.as_deref()) {
                let mdir = default_models_dir(dir);
                if let Ok(w) = verify_rewording_model(&mdir, &spec) {
                    let est = estimate_model_ram_bytes(&w, 0, spec.total_bytes);
                    return Some((mdir, w, worker_bin, est));
                }
            }
            None
        })
        .await
        .ok()
        .flatten()?;
        let mut cfg = ManagedLlamaConfig::new(&pin.name, &pin.label, weights);
        cfg.binary_override = Some(worker_bin);
        cfg.ctx_size = pin.context_tokens;
        cfg.startup_timeout = startup;
        cfg.sleep_idle = self.door_state.config().free_memory.after();
        let tpl = pin.dir(&models_dir).join("chat_template.jinja");
        if tpl.is_file() {
            cfg.chat_template = Some(ChatTemplate {
                file: tpl,
                kwargs: pin.chat_template_kwargs,
            });
        }
        if self.rewriter_suspended() {
            return None;
        }
        let (rt, name) = (Arc::clone(self), pin.name.clone());
        let lease = tokio::task::spawn_blocking(move || {
            rt.acquire_heavy_lease_sync(HeavyModelKind::Rewriter, &name, est_bytes, None)
        })
        .await
        .ok()?
        .ok()?;
        *lock_unpoison(lease_slot) = Some(lease);
        if self.rewriter_suspended() {
            return None;
        }
        let base = self.rewriter_worker.start(cfg).await.ok()?.base_url?;
        if let Some(g) = lock_unpoison(lease_slot).as_mut() {
            g.mark_loaded();
        }
        Some(base)
    }

    fn clear_rewriter_governor_slot(&self) {
        if let Some(arc) = self.inner_weak.upgrade()
            && let Ok(g) = arc.lock()
        {
            g.governor.clear_heavy(Some(HeavyModelKind::Rewriter));
        }
    }

    fn stop_rewriter_worker(&self) {
        self.rewriter_stop_tx
            .send_modify(|n| *n = n.wrapping_add(1));
        let _ = self.rewriter_worker.stop();
        self.clear_rewriter_governor_slot();
    }

    fn invalidate_probes(&self) {
        *lock_unpoison(&self.tor_probe) = None;
        self.rewriter_probe_gen.fetch_add(1, Ordering::AcqRel);
        if let Some(cached) = lock_unpoison(&self.rewriter_probe).as_mut() {
            cached.checked_at = None;
        }
    }

    fn refresh_probes(&self) {
        self.invalidate_probes();
        let _ = self.refresh_tor_probe_sync();
    }

    fn trigger_rewriter_probe_async(self: &Arc<Self>) {
        if self.closed.load(Ordering::Acquire)
            || self.rewriter_probe_inflight.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let probe_gen = self.rewriter_probe_gen.load(Ordering::Acquire);
        let rt = Arc::clone(self);
        self.runtime_handle.spawn_blocking(move || {
            let (mut changed, mut superseded) = (false, false);
            {
                let _reset = crate::service::AtomicFlagResetGuard(&rt.rewriter_probe_inflight);
                if rt.closed.load(Ordering::Acquire) {
                    return;
                }
                let fresh = probe_rewriter(&rt.data_dir, rt.readonly_host_dir.as_deref());
                if rt.closed.load(Ordering::Acquire) {
                    return;
                }
                if rt.rewriter_probe_gen.load(Ordering::Acquire) != probe_gen {
                    superseded = true;
                } else {
                    let mut slot = lock_unpoison(&rt.rewriter_probe);
                    changed = slot.as_ref().is_none_or(|p| {
                        (p.model_installed, p.binary_available, &p.model_label)
                            != (
                                fresh.model_installed,
                                fresh.binary_available,
                                &fresh.model_label,
                            )
                    });
                    *slot = Some(fresh);
                }
            }
            if superseded {
                rt.trigger_rewriter_probe_async();
            } else if changed {
                rt.sync_door_config_and_readiness();
                rt.notify_ui();
            }
        });
    }

    fn rewriter_probe_snapshot(self: &Arc<Self>) -> RewriterProbe {
        let cached = lock_unpoison(&self.rewriter_probe).clone();
        if let Some(entry) = cached.as_ref()
            && entry.is_fresh()
        {
            return entry.clone();
        }
        self.trigger_rewriter_probe_async();
        cached.unwrap_or_else(RewriterProbe::pending)
    }

    fn live_tor_generation(&self, st: &MutableDoorState) -> Option<u64> {
        (st.tor_available_flag
            && !st.offline
            && !st.paused
            && !st.suspended_by_lock
            && st.security_profile.allows_any_cloud()
            && !self.closed.load(Ordering::Acquire))
        .then(|| self.tor_gen.load(Ordering::Acquire))
    }

    /// Returns whether readiness changed, or None if this result was superseded.
    fn record_tor_probe(&self, generation: u64, reachable: bool) -> Option<bool> {
        let st = lock_unpoison(&self.state);
        if self.live_tor_generation(&st) != Some(generation) {
            return None;
        }
        if !reachable {
            *lock_unpoison(&self.tor_cache) = None;
        }
        let mut cache = lock_unpoison(&self.tor_probe);
        let was = cache.as_ref().is_some_and(|c| c.reachable);
        *cache = Some(TorProbeCache {
            generation,
            checked_at: Instant::now(),
            reachable,
        });
        Some(was != reachable)
    }

    /// Discovers a genuinely live managed Tor SOCKS5 proxy (TCP or Unix socket).
    /// Unconditionally returns `None` when `tor_available == false` and NEVER hardcodes port `9050`.
    fn refresh_tor_probe_sync(&self) -> Option<(u64, String)> {
        let generation = self.live_tor_generation(&lock_unpoison(&self.state))?;
        let raw = self.discover_tor_proxy();
        let reachable = raw.as_deref().is_some_and(probe_tor_raw_reachable_sync);
        self.record_tor_probe(generation, reachable)?;
        raw.filter(|_| reachable).map(|addr| (generation, addr))
    }

    /// Never connect or scan sockets from the UI thread. Check TTL before probing.
    fn probe_tor_snapshot(self: &Arc<Self>, generation: Option<u64>) -> bool {
        let Some(generation) = generation else {
            return false;
        };
        let prev_reachable = {
            let st = lock_unpoison(&self.state);
            if self.live_tor_generation(&st) != Some(generation) {
                return false;
            }
            match lock_unpoison(&self.tor_probe)
                .as_ref()
                .filter(|e| e.generation == generation)
            {
                Some(entry) if entry.checked_at.elapsed() < TOR_PROBE_TTL => {
                    return entry.reachable;
                }
                Some(entry) => entry.reachable,
                None => false,
            }
        };
        if !self.tor_probe_inflight.swap(true, Ordering::AcqRel) {
            let rt = Arc::clone(self);
            self.runtime_handle.spawn_blocking(move || {
                let changed = {
                    let _reset = crate::service::AtomicFlagResetGuard(&rt.tor_probe_inflight);
                    rt.live_tor_generation(&lock_unpoison(&rt.state)) == Some(generation) && {
                        let ok = rt
                            .discover_tor_proxy()
                            .as_deref()
                            .is_some_and(probe_tor_raw_reachable_sync);
                        rt.record_tor_probe(generation, ok) == Some(true)
                    }
                };
                if changed {
                    rt.sync_door_config_and_readiness();
                    rt.notify_ui();
                }
            });
        }
        prev_reachable
    }

    fn resolve_tor_addr(&self, generation: u64, raw: &str) -> Option<SocketAddr> {
        {
            let st = lock_unpoison(&self.state);
            if self.live_tor_generation(&st) != Some(generation) {
                return None;
            }
            let cache = lock_unpoison(&self.tor_cache);
            if let Some(entry) = cache.as_ref()
                && entry.raw == raw
            {
                return Some(entry.addr);
            }
        }
        // The bridge must be started on Tokio. Keep socket work outside the state lock.
        let _enter = self.runtime_handle.enter();
        let result = resolve_tor_socket_addr(raw, "Tor");
        let st = lock_unpoison(&self.state);
        if self.live_tor_generation(&st) != Some(generation) {
            return None;
        }
        let mut cache = lock_unpoison(&self.tor_cache);
        *cache = result.ok().map(|(resolver, addr)| CachedTorProxy {
            raw: raw.to_owned(),
            _resolver: resolver,
            addr,
        });
        cache.as_ref().map(|c| c.addr)
    }

    fn discover_external_tor_proxy(&self) -> Option<String> {
        let found =
            discover_live_tor_proxy(&self.data_dir, self.readonly_host_dir.as_deref(), true)?;
        #[cfg(unix)]
        if default_tor_unix_socket_path(&self.data_dir).to_str() == Some(found.as_str())
            && UnixStream::connect(&found).is_err()
        {
            return None;
        }
        Some(found)
    }

    fn discover_tor_proxy(&self) -> Option<String> {
        let status = self.tor_manager.status();
        match status.state {
            TorState::Bootstrapped => {
                if let Some(addr) = status.socks_addr {
                    return Some(format!("socks5h://{addr}"));
                }
                #[cfg(unix)]
                if let Some(sock) = status.unix_socks_path
                    && is_non_symlink_unix_socket(Path::new(&sock))
                {
                    return Some(sock);
                }
                None
            }
            // Tor creates its socket before bootstrap finishes. Directory discovery
            // would mistake that socket for a ready external proxy.
            TorState::Starting => None,
            TorState::Stopped | TorState::Failed | TorState::Unavailable => {
                self.discover_external_tor_proxy()
            }
        }
    }

    fn should_run_managed_tor(&self) -> bool {
        if self.fixture_mode
            || self.has_external_readonly_host
            || self.closed.load(Ordering::Acquire)
        {
            return false;
        }
        let st = lock_unpoison(&self.state);
        st.can_run() && st.security_profile.allows_any_cloud() && st.tor_available_flag
    }

    fn reconcile_managed_tor_async(self: &Arc<Self>) {
        if self.should_run_managed_tor() {
            self.ensure_managed_tor_async();
        } else {
            self.stop_managed_tor_async();
        }
    }

    fn ensure_managed_tor_async(self: &Arc<Self>) {
        if !self.should_run_managed_tor()
            || self.tor_manager.status().state == TorState::Bootstrapped
            || self.discover_external_tor_proxy().is_some()
            || locate_tor_binary().is_none()
        {
            return;
        }
        if self.tor_start_inflight.swap(true, Ordering::AcqRel) {
            return;
        }
        // A duplicate start must not invalidate the bootstrap already in flight.
        let my_gen = self.next_tor_generation();
        let rt = Arc::clone(self);
        self.runtime_handle.spawn(async move {
            let started = {
                let _guard = crate::service::AtomicFlagResetGuard(&rt.tor_start_inflight);
                let (mgr, rt_chk) = (Arc::clone(&rt.tor_manager), Arc::clone(&rt));
                let ok = tokio::task::spawn_blocking(move || {
                    mgr.start(|_| {
                        (rt_chk.tor_gen.load(Ordering::Acquire) == my_gen
                            && rt_chk.should_run_managed_tor())
                        .then_some(())
                        .ok_or_else(|| (Reason::TorUnavailable, "Tor start superseded".into()))
                    })
                })
                .await
                .is_ok_and(|r| r.is_ok());
                let keep = ok
                    && rt.should_run_managed_tor()
                    && rt.tor_gen.load(Ordering::Acquire) == my_gen;
                if ok && !keep {
                    let mgr = Arc::clone(&rt.tor_manager);
                    let _ = tokio::task::spawn_blocking(move || mgr.stop()).await;
                }
                keep
            };
            if started {
                rt.invalidate_probes();
                let rt_probe = Arc::clone(&rt);
                let _ =
                    tokio::task::spawn_blocking(move || rt_probe.refresh_tor_probe_sync()).await;
                rt.sync_guest_transports();
                rt.sync_door_config_and_readiness();
                rt.notify_ui();
            } else if rt.tor_gen.load(Ordering::Acquire) != my_gen && rt.should_run_managed_tor() {
                rt.ensure_managed_tor_async();
            }
        });
    }

    fn stop_managed_tor_async(self: &Arc<Self>) {
        let my_gen = self.next_tor_generation();
        if self.fixture_mode || self.has_external_readonly_host {
            return;
        }
        let rt = Arc::clone(self);
        self.runtime_handle.spawn(async move {
            if rt.tor_gen.load(Ordering::Acquire) != my_gen || rt.should_run_managed_tor() {
                return;
            }
            let mgr = Arc::clone(&rt.tor_manager);
            let _ = tokio::task::spawn_blocking(move || mgr.stop()).await;
        });
    }

    fn next_tor_generation(&self) -> u64 {
        // Serialize invalidation with the final posture check and both cache writes.
        let _state = lock_unpoison(&self.state);
        *lock_unpoison(&self.tor_cache) = None;
        *lock_unpoison(&self.tor_probe) = None;
        self.tor_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn notify_ui(&self) {
        if let Some(arc) = self.inner_weak.upgrade() {
            if let Ok(mut g) = arc.lock() {
                broadcast_workspace_update(&mut g, None);
            }
            if Handle::try_current().is_ok()
                && let Ok(inner) = Arc::try_unwrap(arc)
            {
                let _ = std::thread::Builder::new()
                    .name("cloak-inner-drop".into())
                    .spawn(move || drop(inner));
            }
        }
    }

    fn bump_server_gens(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.server_gen.fetch_add(1, Ordering::SeqCst);
    }

    fn persist_paranoid_locked(
        &self,
        state: Option<&ParanoidPersistedState>,
    ) -> Result<(), String> {
        let _io = lock_unpoison(&self.policy_io_lock);
        let off = ParanoidPersistedState {
            version: PARANOID_STATE_VERSION,
            enabled: false,
            saved_posture: None,
            saved_save_history: None,
        };
        write_locked_gateway_json(
            &self.data_dir.join(PARANOID_STATE_FILE),
            PARANOID_STATE_FILE,
            state.unwrap_or(&off),
        )
        .map_err(|e| format!("Could not write {PARANOID_STATE_FILE}: {e}"))
    }

    fn save_policy_locked(&self, patch: PolicyFieldPatch) -> Result<(), String> {
        let _io = lock_unpoison(&self.policy_io_lock);
        self.save_policy_patch(patch)
    }

    // The caller holds policy_io_lock through error reporting.
    fn save_policy_patch(&self, patch: PolicyFieldPatch) -> Result<(), String> {
        let base = lock_unpoison(&self.state).policy.clone();
        let mut saved = persist_policy_fields(&self.data_dir, &base, patch)?;
        let _ = sanitize_policy_cloud_backups(&mut saved);
        let mut st = lock_unpoison(&self.state);
        st.policy = saved;
        st.policy_error = None;
        Ok(())
    }

    fn sync_door_config_and_readiness(&self) {
        let (cfg_clone, tor_ready) = {
            let st = lock_unpoison(&self.state);
            let tor_ready = self.live_tor_generation(&st).is_some_and(|g| {
                lock_unpoison(&self.tor_probe).as_ref().is_some_and(|c| {
                    c.generation == g && c.checked_at.elapsed() < TOR_PROBE_TTL && c.reachable
                })
            });
            let updated = self.door_state.update_config(|c| {
                c.door_port = st.configured_port;
                c.door_paused = st.paused;
                c.offline_session_enforced = st.offline;
                apply_policy_to_config(c, &st.policy);
                if c.paranoid_mode_enabled {
                    c.enforce_paranoid_locks();
                } else {
                    apply_firewall_profile(
                        c,
                        st.security_profile,
                        st.policy.cover_traffic,
                        st.rewrite_mode,
                    );
                }
            });
            (updated, tor_ready)
        };
        self.composite.sync_from_config(&cfg_clone);
        let cover_state = lock_unpoison(&self.cover_ctrl).state;
        let zkapi_ready = self.zkapi_client_attached.load(Ordering::Acquire);
        self.door_state
            .set_live_paranoid_readiness(LiveParanoidReadiness {
                tor_ready,
                cover_state: if !tor_ready && cover_state == CoverLiveState::Active {
                    CoverLiveState::PausedTorDown
                } else {
                    cover_state
                },
                zkapi_ready,
            });
    }

    fn want_cover_worker(&self) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let st = lock_unpoison(&self.state);
        if !st.can_run() {
            return false;
        }
        let cfg = self.door_state.config();
        let eff = cfg.effective_security_profile();
        eff.allows_any_cloud()
            && (cfg.paranoid_mode_enabled
                || eff.enforces_tor_and_cover()
                || st.policy.cover_traffic)
    }

    fn reconcile_cover_worker(self: &Arc<Self>, stop_end_session: bool) {
        if !self.want_cover_worker() {
            self.stop_cover_worker(stop_end_session);
        } else {
            let mut task = lock_unpoison(&self.cover_task);
            if task.as_ref().is_some_and(|handle| !handle.is_finished()) {
                self.cover_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
            } else {
                let generation = self.cover_gen.fetch_add(1, Ordering::SeqCst) + 1;
                lock_unpoison(&self.cover_ctrl).resume_protected_session();
                let worker = run_cover_worker(
                    Arc::clone(self),
                    generation,
                    self.cover_nudge_tx.subscribe(),
                );
                *task = Some(self.runtime_handle.spawn(worker));
            }
        }
        self.sync_door_config_and_readiness();
    }

    fn stop_cover_worker(&self, end_session: bool) {
        self.cover_gen.fetch_add(1, Ordering::SeqCst);
        self.cover_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
        if let Some(handle) = lock_unpoison(&self.cover_task).take() {
            handle.abort();
        }
        let mut ctrl = lock_unpoison(&self.cover_ctrl);
        if end_session {
            ctrl.end_protected_session();
        } else {
            ctrl.active_worker_id = None;
            if ctrl.state != CoverLiveState::PausedCapReached {
                ctrl.state = CoverLiveState::Off;
            }
        }
    }

    fn hard_suspend_door(self: &Arc<Self>) {
        self.neural_pii.invalidate();
        self.context_backend.cancel_pending_prompt();
        self.suspend_listener(true);
    }

    fn suspend_listener(self: &Arc<Self>, end_session: bool) {
        self.stop_cover_worker(end_session);
        self.stop_managed_tor_async();
        self.stop_rewriter_worker();
        self.sync_door_config_and_readiness();
        self.reconcile_server(false);
    }

    fn resume_listener(self: &Arc<Self>) {
        self.ensure_managed_tor_async();
        self.sync_door_config_and_readiness();
        self.reconcile_server(false);
        self.reconcile_cover_worker(false);
    }

    fn run_server_reconcile_sync(&self, force_restart: bool) {
        let _op = lock_unpoison(&self.server_op_lock);
        self.runtime_handle
            .block_on(self.reconcile_server_locked_async(force_restart));
    }

    fn run_on_rt_sync(&self, name: &str, f: impl FnOnce(&Handle) + Send + 'static) {
        match Handle::try_current() {
            Err(_) => f(&self.runtime_handle),
            Ok(cur)
                if cur.id() == self.runtime_handle.id()
                    && cur.runtime_flavor() == RuntimeFlavor::MultiThread =>
            {
                tokio::task::block_in_place(|| f(&self.runtime_handle));
            }
            Ok(_) => {
                let handle = self.runtime_handle.clone();
                let _ = std::thread::Builder::new()
                    .name(name.into())
                    .spawn(move || f(&handle))
                    .and_then(|h| h.join().map_err(|_| io::Error::other("rt panic")));
            }
        }
    }

    fn reconcile_server(self: &Arc<Self>, force_restart: bool) {
        if let Ok(cur) = Handle::try_current()
            && cur.id() == self.runtime_handle.id()
            && cur.runtime_flavor() != RuntimeFlavor::MultiThread
        {
            let rt = Arc::clone(self);
            let _ = std::thread::Builder::new()
                .name("cloak-door-reconcile".into())
                .spawn(move || {
                    rt.run_server_reconcile_sync(force_restart);
                    rt.notify_ui();
                });
            return;
        }
        let rt = Arc::clone(self);
        self.run_on_rt_sync("cloak-door-reconcile", move |_| {
            rt.run_server_reconcile_sync(force_restart);
        });
    }

    async fn reconcile_server_locked_async(&self, force_restart: bool) {
        let (target_gen, want_running, target_port, prev_server, same) = {
            let mut st = lock_unpoison(&self.state);
            let want = !self.closed.load(Ordering::Acquire) && st.can_run();
            let port = st.configured_port;
            let same = !force_restart && st.server.as_ref().is_some_and(|s| s.port() == port);
            let prev = (!want || !same).then(|| st.take_server()).flatten();
            (
                self.server_gen.load(Ordering::SeqCst),
                want,
                port,
                prev,
                same,
            )
        };
        if let Some(prev) = prev_server {
            shutdown_server(prev).await;
        }
        let valid_port = (MIN_DOOR_PORT..=MAX_DOOR_PORT).contains(&target_port);
        if !want_running || same || !valid_port {
            let mut st = lock_unpoison(&self.state);
            if self.server_gen.load(Ordering::SeqCst) == target_gen {
                if !want_running {
                    let err = st.can_run().then(|| st.bind_error.clone()).flatten();
                    st.set_stopped(err);
                } else if same {
                    (st.running, st.bound_port, st.bind_error) = (true, Some(target_port), None);
                } else {
                    st.set_stopped(Some(invalid_port_message()));
                }
            }
            return;
        }
        match DoorServer::bind(self.door_state.clone(), target_port).await {
            Ok(server) => {
                let bound = server.port();
                let stale = {
                    let mut st = lock_unpoison(&self.state);
                    if self.server_gen.load(Ordering::SeqCst) == target_gen
                        && !self.closed.load(Ordering::Acquire)
                        && st.can_run()
                        && st.configured_port == target_port
                    {
                        (st.running, st.bound_port, st.bind_error) = (true, Some(bound), None);
                        st.server.replace(server)
                    } else {
                        Some(server)
                    }
                };
                if let Some(old) = stale {
                    shutdown_server(old).await;
                }
            }
            Err(err) => {
                let msg = match err.kind() {
                    ErrorKind::AddrInUse => format!(
                        "Another app is using localhost:{target_port}. Close it and retry, or change the port."
                    ),
                    ErrorKind::PermissionDenied => format!(
                        "The system denied access to localhost:{target_port}. Check app permissions, then retry."
                    ),
                    _ => format!("Could not start CloakDoor on 127.0.0.1:{target_port}: {err}"),
                };
                let mut st = lock_unpoison(&self.state);
                if self.server_gen.load(Ordering::SeqCst) == target_gen {
                    st.set_stopped(Some(msg));
                }
            }
        }
    }

    fn shutdown_sync(&self) {
        // Finish publishing or rolling back a settings edit before relinquishing the host.
        {
            let _policy = lock_unpoison(&self.policy_io_lock);
            self.closed.store(true, Ordering::SeqCst);
        }
        self.context_backend.detach();
        self.context_backend.cancel_pending_prompt();
        self.detach_guest_transports();
        self.door_state.cancel_boundless_review();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.server_gen.fetch_add(1, Ordering::SeqCst);
        self.rewriter_probe_gen.fetch_add(1, Ordering::AcqRel);
        self.next_tor_generation();
        self.stop_cover_worker(true);
        let _ = self.tor_manager.stop();
        self.stop_rewriter_worker();
        self.neural_pii.invalidate();
        if let Some(srv) = lock_unpoison(&self.state).take_server() {
            self.run_on_rt_sync("cloak-door-shutdown", move |h| {
                h.block_on(shutdown_server(srv));
            });
        }
    }

    fn build_snapshot(
        self: &Arc<Self>,
        local_model_ready: bool,
        installed_model_label: Option<String>,
    ) -> DoorGatewaySnapshot {
        let (s, tor_gen) = {
            let st = lock_unpoison(&self.state);
            (st.data.clone(), self.live_tor_generation(&st))
        };
        let cfg = self.door_state.config();
        let eff_profile = cfg.effective_security_profile();
        let paranoid_enabled = cfg.paranoid_mode_enabled;
        let saved_profile = cfg
            .paranoid_saved_posture
            .as_ref()
            .map(|p| p.security_profile);
        let tor_ready = self.probe_tor_snapshot(tor_gen);
        let ctrl = lock_unpoison(&self.cover_ctrl).clone();
        let effective_cover_state = if !tor_ready && ctrl.state == CoverLiveState::Active {
            CoverLiveState::PausedTorDown
        } else {
            ctrl.state
        };
        let cover_required = paranoid_enabled || eff_profile.enforces_tor_and_cover();
        let cover_effective_enabled = !s.offline
            && !s.paused
            && eff_profile.allows_any_cloud()
            && (cover_required || s.policy.cover_traffic);
        let (cover_status_label, cover_detail) = if s.offline {
            (
                "Paused · Offline",
                "No background cover traffic runs while Offline Session is enforced.",
            )
        } else if !eff_profile.allows_any_cloud() {
            (
                "Off · Local only",
                "Cover traffic stays off while Local only is active.",
            )
        } else if s.paused {
            ("Paused", "Cover traffic pauses while CloakDoor is paused.")
        } else if !cover_effective_enabled {
            (
                "Off",
                "Enable cover traffic to periodically fetch public web pages over isolated Tor circuits.",
            )
        } else if !tor_ready {
            (
                "Tor required",
                "Waiting for a live Tor SOCKS5 proxy. Cloak never sends cover traffic over clearnet.",
            )
        } else {
            match effective_cover_state {
                CoverLiveState::Active => (
                    "Active over Tor",
                    "Fetching random allow-listed public pages over isolated Tor circuits with offline TLS roots.",
                ),
                CoverLiveState::PausedCapReached => (
                    "Paused · Cap reached",
                    "Session byte or request cap reached; resume or start a new session to continue.",
                ),
                CoverLiveState::PausedTorDown => (
                    "Paused · Tor disconnected",
                    "Tor disconnected; cover traffic resumes automatically once Tor reconnects.",
                ),
                CoverLiveState::PausedWorkerStopped => (
                    "Stopped",
                    "Cover worker is stopped. Start or resume CloakDoor to restart it.",
                ),
                CoverLiveState::StoppedSessionEnded => {
                    ("Session ended", "Protected cover session ended.")
                }
                CoverLiveState::Off if s.enabled => (
                    "Starting…",
                    "Tor SOCKS5 detected; starting single bounded cover-traffic worker.",
                ),
                CoverLiveState::Off => (
                    "Ready (listener off)",
                    "Start CloakDoor to begin bounded cover-traffic fetches over Tor.",
                ),
            }
        };

        let rprobe = self.rewriter_probe_snapshot();
        let rewriter_ready = rprobe.ready();
        let worker_running = self.rewriter_worker.status().running;
        let effective_rewrite_mode = if paranoid_enabled {
            FirewallRewriteMode::Review
        } else {
            profile_rewrite_mode(eff_profile, s.rewrite_mode)
        };
        let rewrite_enabled = effective_rewrite_mode != FirewallRewriteMode::Off;
        let mode_lbl = match effective_rewrite_mode {
            FirewallRewriteMode::Review => "Review",
            FirewallRewriteMode::Automatic => "Automatic",
            FirewallRewriteMode::Off => "Off",
        };
        let ml = &rprobe.model_label;
        let (rewrite_status_label, rewrite_detail) = if !rewrite_enabled {
            (
                "Off".into(),
                "Prompts are sent without local grammar-constrained rewording.".into(),
            )
        } else if !rprobe.model_installed {
            (
                "Model missing".into(),
                format!(
                    "{ml} ({mode_lbl}) is not installed yet. Cloud routes that require rewording will block until downloaded."
                ),
            )
        } else if !rprobe.binary_available {
            (
                "Worker missing".into(),
                format!(
                    "{ml} is installed, but llama-server was not found. Rewording-required routes will block."
                ),
            )
        } else if worker_running {
            (
                format!("Active · {mode_lbl}"),
                format!("{ml} worker is running on loopback."),
            )
        } else {
            (
                format!("Ready · {mode_lbl}"),
                format!(
                    "{ml} is installed on disk and verified on startup for outbound cloud prompts."
                ),
            )
        };

        let platform = PlatformKind::current();
        let zkapi_ready = zkapi_supported_on_platform(platform)
            && self.zkapi_client_attached.load(Ordering::Acquire);
        let paranoid_input = ParanoidReadinessInput {
            paranoid_enabled,
            security_profile: eff_profile,
            offline_session_enforced: s.offline,
            platform,
            local_model_ready,
            installed_model_label,
            host_ram_gb: host_ram_gib(),
            remote_route: if eff_profile.allows_zkapi() {
                DoorRoute::Zkapi
            } else {
                DoorRoute::Local
            },
            tor_ready,
            cover_required: cover_required || s.policy.cover_traffic,
            cover_state: effective_cover_state,
            zkapi_ready,
            rewriter_ready,
            budget_enforceable: cfg.spend_policy.enabled,
            remaining_budget_micro_usd: cfg.spend_policy.enabled.then(|| {
                self.door_state
                    .spend_snapshot()
                    .remaining_today_micro_usd(cfg.spend_policy.daily_limit_micro_usd)
            }),
            pending_question_review: false,
            caller_requested_remote: false,
        };
        let paranoid_status = {
            let mut cache = lock_unpoison(&self.paranoid_status_cache);
            if let Some((prev_in, prev_out)) = cache.as_ref()
                && *prev_in == paranoid_input
            {
                prev_out.clone()
            } else {
                let computed = evaluate_paranoid_status(&paranoid_input);
                *cache = Some((paranoid_input, computed.clone()));
                computed
            }
        };

        let (app_requests, act_reqs) = self.door_state.request_counts();
        let app_reqs = app_requests.values().copied().fold(0, u64::saturating_add);
        let requests_handled = self
            .requests_handled
            .load(Ordering::Relaxed)
            .max(app_reqs)
            .max(act_reqs);

        let cover_configured = s.policy.cover_traffic;

        DoorGatewaySnapshot {
            enabled: s.enabled,
            running: s.running,
            paused: s.paused,
            pause_save_pending: s.paused && self.pause_save_pending.load(Ordering::Acquire),
            suspended: s.suspended_by_lock,
            suspend_reason: s.suspend_reason,
            bound_port: s.bound_port,
            configured_port: s.configured_port,
            active_policy: s.policy,
            last_error: s.action_error.or(s.bind_error),
            policy_error: s.policy_error,
            requests_handled,
            app_requests,
            generation: self.generation.load(Ordering::Acquire),
            security_profile: s.security_profile,
            offline_session_enforced: s.offline,
            paranoid: DoorParanoidSnapshot {
                enabled: paranoid_enabled,
                saved_profile,
                local_model_ready,
                tor_ready,
                rewriter_ready,
                zkapi_ready,
                // Only the toggle result carries a notice. Later snapshots use live readiness.
                last_notice: None,
                status: paranoid_status,
            },
            cover_traffic: DoorCoverSnapshot {
                configured_enabled: cover_configured,
                required_by_policy: cover_required,
                effective_enabled: cover_effective_enabled,
                live_state: effective_cover_state,
                status_label: cover_status_label.into(),
                detail: cover_detail.into(),
                tor_available: tor_ready,
                total_requests: ctrl.total_requests,
                total_bytes: ctrl.total_bytes,
                failed_requests: ctrl.failed_requests,
                max_requests_per_session: ctrl.max_requests_per_session,
                max_bytes_per_session: ctrl.max_bytes_per_session,
            },
            rewrite: DoorRewriteSnapshot {
                enabled: rewrite_enabled,
                mode: effective_rewrite_mode,
                locked_by_paranoid: paranoid_enabled,
                model_label: rprobe.model_label,
                model_installed: rprobe.model_installed,
                binary_available: rprobe.binary_available,
                worker_running,
                ready: rewriter_ready,
                status_label: rewrite_status_label,
                detail: rewrite_detail,
            },
        }
    }
}

async fn wait_for_cover(nudge: &mut watch::Receiver<u64>, delay: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(delay) => true,
        result = nudge.changed() => result.is_ok(),
    }
}

async fn run_cover_worker(
    rt: Arc<DoorGatewayRuntime>,
    my_gen: u64,
    mut nudge_rx: watch::Receiver<u64>,
) {
    let pool: Vec<String> = CoverTrafficPolicy::embedded()
        .urls()
        .iter()
        .filter(|u| is_allowed_cover_url(u))
        .cloned()
        .collect();
    let mut pages = Vec::new();
    let mut last_state = lock_unpoison(&rt.cover_ctrl).state;
    loop {
        if rt.cover_gen.load(Ordering::SeqCst) != my_gen || !rt.want_cover_worker() {
            break;
        }
        let rt_probe = Arc::clone(&rt);
        let tor_resolved = tokio::task::spawn_blocking(move || {
            let (generation, raw) = rt_probe.refresh_tor_probe_sync()?;
            let addr = rt_probe.resolve_tor_addr(generation, &raw)?;
            Some((generation, addr))
        })
        .await
        .ok()
        .flatten();
        let (allowed, state) = {
            let mut ctrl = lock_unpoison(&rt.cover_ctrl);
            if tor_resolved.is_none() {
                pages.clear();
                ctrl.on_tor_disconnected();
                (false, ctrl.state)
            } else {
                let ok = ctrl.state != CoverLiveState::StoppedSessionEnded
                    && ctrl.acquire_worker(COVER_WORKER_ID).is_ok()
                    && !ctrl.is_cap_reached();
                (ok, ctrl.state)
            }
        };
        rt.sync_door_config_and_readiness();
        if state != last_state {
            last_state = state;
            rt.notify_ui();
        }
        let Some((tor_generation, tor_addr)) =
            tor_resolved.filter(|_| allowed && !pages.is_empty())
        else {
            if allowed {
                pages = pick_cover_pages(&pool);
            }
            if !wait_for_cover(&mut nudge_rx, cover_idle_wait()).await {
                break;
            }
            continue;
        };
        let Some(url) = pick_cover_page(&pages) else {
            break;
        };
        let entry = tokio::select! {
            biased;
            res = nudge_rx.changed() => if res.is_err() { break } else { continue },
            entry = fetch_cover_page(tor_addr, &url) => entry,
        };
        if rt.cover_gen.load(Ordering::SeqCst) != my_gen || !rt.want_cover_worker() {
            break;
        }
        let unreachable = entry.error.as_deref() == Some("unreachable");
        last_state = {
            let mut ctrl = lock_unpoison(&rt.cover_ctrl);
            let st = ctrl.record_fetch(entry.bytes, entry.error.is_some());
            if unreachable {
                ctrl.on_tor_disconnected();
                ctrl.state
            } else {
                st
            }
        };
        if unreachable {
            rt.record_tor_probe(tor_generation, false);
        }
        rt.sync_door_config_and_readiness();
        if !rt.has_external_readonly_host {
            let _ = rt.cover_history().append(entry);
        }
        rt.notify_ui();
        if !wait_for_cover(&mut nudge_rx, cover_fetch_wait()).await {
            break;
        }
    }
}

fn gateway_data_dir(g: &ServiceInner) -> &Path {
    g.db_path
        .parent()
        .unwrap_or(&g.workspace_agent.workspace_root)
}

impl ServiceInner {
    pub(crate) fn live_token_tor(&self) -> Option<bool> {
        self.door_gateway
            .get()
            .map(|rt| rt.door_state.config().firewall_snapshot.token_tor)
    }

    pub(crate) fn discover_managed_tor_endpoint(&self, tor_available: bool) -> Option<String> {
        if !tor_available {
            return None;
        }
        match self.door_gateway.get() {
            Some(rt) => rt.discover_tor_proxy(),
            None => discover_live_tor_proxy(
                gateway_data_dir(self),
                self.readonly_host_dir.as_deref(),
                tor_available,
            ),
        }
    }

    pub(crate) fn has_external_readonly_host(&self) -> bool {
        self.readonly_host_dir
            .as_deref()
            .is_some_and(|host| host != gateway_data_dir(self))
    }
}

pub enum ConnectedActivity {
    Request(ActivityEntryDto),
    Permission(cloak_core::PermissionAuditEntry),
}

impl DesktopService {
    fn door_gateway_opt(&self) -> Option<Arc<DoorGatewayRuntime>> {
        self.lock_inner().door_gateway.get()
    }

    pub(crate) fn door_spend_sink(&self) -> Option<DoorState> {
        self.door_gateway_opt().map(|rt| rt.door_state.clone())
    }

    pub(crate) fn door_context_backend(
        &self,
    ) -> Option<Arc<crate::domains::context_backend::DesktopContextBackend>> {
        self.door_gateway_opt()
            .map(|rt| Arc::clone(&rt.context_backend))
    }

    pub(crate) fn door_surplus_gate(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.door_gateway_opt()
            .map(|rt| Arc::clone(&rt.surplus_gate))
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())))
    }

    pub(crate) fn door_tempo_gate(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.door_gateway_opt()
            .map(|rt| Arc::clone(&rt.tempo_gate))
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())))
    }

    pub fn discover_managed_tor_endpoint(&self, tor_available: bool) -> Option<String> {
        if !tor_available {
            return None;
        }
        let (rt, data_dir, ro) = {
            let g = self.lock_inner();
            (
                g.door_gateway.get(),
                gateway_data_dir(&g).to_owned(),
                g.readonly_host_dir.clone(),
            )
        };
        match rt {
            Some(rt) => rt.discover_tor_proxy(),
            None => discover_live_tor_proxy(&data_dir, ro.as_deref(), tor_available),
        }
    }

    pub fn settings_firewall(&self) -> cloak_core::FirewallSettingsSnapshot {
        self.door_rt().door_state.config().firewall_snapshot.clone()
    }

    pub fn model_preferences(&self) -> ModelPreferences {
        let cfg = self.door_rt().door_state.config();
        ModelPreferences {
            free_memory: cfg.free_memory,
            proof_freshness: cfg.proof_freshness,
            venice_all_tiers: cfg.venice_all_tiers,
            venice_pays: Some(cfg.venice_pays),
        }
    }

    pub fn apply_model_preferences(&self, prefs: ModelPreferences) {
        let rt = self.door_rt();
        let cfg = rt.door_state.update_config(|cfg| prefs.apply(cfg));
        rt.composite.sync_from_config(&cfg);
    }

    pub fn cover_entries(&self) -> Vec<CoverEntry> {
        self.door_rt().cover_history().entries()
    }

    pub fn clear_cover_entries(&self, which: CoverLogClear) -> Result<(), String> {
        self.door_rt()
            .cover_history()
            .clear(which)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub(crate) fn live_token_tor(&self) -> Option<bool> {
        self.lock_inner().live_token_tor()
    }

    pub fn door_route_settings(&self) -> cloak_door::CloudRouteSettings {
        self.door_gateway_opt()
            .map(|rt| CloudRouteSettings::from_config(&rt.door_state.config()))
            .unwrap_or_default()
    }

    pub fn sync_pearl_profile(
        &self,
        residency: PearlResidency,
        custom_base_url: Option<String>,
        via_tor: bool,
    ) {
        if let Some(rt) = self.door_gateway_opt() {
            let cfg = rt.door_state.update_config(|cfg| {
                cfg.pearl_residency = residency;
                cfg.pearl_custom_base_url = custom_base_url;
                cfg.pearl_tor = via_tor;
            });
            rt.composite.sync_from_config(&cfg);
        }
    }

    pub fn set_fireworks_residency(&self, residency: FireworksResidency) -> Result<(), String> {
        write_locked_gateway_json(
            &self.data_dir().join("fireworks_state.json"),
            "fireworks_state.json",
            &json!({ "residency": residency }),
        )
        .map_err(|e| format!("Could not save Fireworks residency: {e}"))?;
        if let Some(rt) = self.door_gateway_opt() {
            let cfg = rt.door_state.update_config(|cfg| {
                cfg.fireworks_residency = residency;
            });
            rt.composite.sync_from_config(&cfg);
            rt.door_state
                .invalidate_models_cache(Some(DoorRoute::Fireworks));
        }
        Ok(())
    }

    pub(crate) fn init_door_gateway(&self) {
        let share_manager = self.model_share_manager();
        let swarm_proposals_epoch = self.model_share_proposals_epoch_counter();
        let init = {
            let g = self.lock_inner();
            DoorGatewayInit {
                data_dir: gateway_data_dir(&g).to_owned(),
                readonly_host_dir: g.readonly_host_dir.clone(),
                fixture_mode: g.fixture_mode,
                runtime_handle: self.runtime_bridge().handle(),
                inner_weak: Arc::downgrade(&self.inner),
                share_manager,
                swarm_proposals_epoch,
                initial_profile: wire_to_profile(&g.meta.security_profile),
                initial_paused: g.meta.apps_paused,
                initial_offline: g.meta.offline_session_enforced,
                initial_tor_available: g.meta.tor_available,
            }
        };
        let rt = DoorGatewayRuntime::new(init);
        let restored_paranoid = rt.paranoid_enabled_atomic.load(Ordering::Acquire);
        let mut g = self.lock_inner();
        g.door_gateway.attach(rt);
        if restored_paranoid {
            g.skycloak.quill = Default::default();
            g.workspace_agent.set_paranoid_history(true, Some(false));
            if wire_to_profile(&g.meta.security_profile) != SecurityProfile::AnonCloud {
                g.meta.security_profile = profile_to_wire(SecurityProfile::AnonCloud).to_owned();
                let _ = g.ledger.save_meta(&g.meta);
            }
        }
    }

    pub(super) fn door_rt(&self) -> Arc<DoorGatewayRuntime> {
        self.lock_inner()
            .door_gateway
            .get()
            .expect("door gateway initialized")
    }

    pub fn active_context_permission_prompt(&self) -> Option<ContextPermissionPromptDto> {
        self.door_context_backend()?.active_prompt()
    }

    pub fn respond_context_permission_prompt(
        &self,
        prompt_id: Uuid,
        allow: bool,
        duration: Option<cloak_core::PermissionDuration>,
    ) -> bool {
        self.door_context_backend()
            .is_some_and(|b| b.respond(prompt_id, allow, duration))
    }

    /// Returns `true` when an external, strictly read-only host directory (`ro != data_dir`) is attached.
    pub fn has_external_readonly_host(&self) -> bool {
        self.lock_inner().has_external_readonly_host()
    }

    pub(crate) async fn acquire_local_chat_governor_lease(
        &self,
        model_id: &str,
        weights_path: &Path,
        mmproj_path: Option<&Path>,
        ssd_streaming: bool,
    ) -> Result<LocalHeavyLeaseGuard, String> {
        let svc = self.clone();
        let (mid, w, mm) = (
            model_id.to_owned(),
            weights_path.to_path_buf(),
            mmproj_path.map(Path::to_path_buf),
        );
        tokio::task::spawn_blocking(move || {
            let mm_b = mm
                .as_deref()
                .and_then(|p| fs::metadata(p).ok())
                .map_or(0, |m| m.len());
            let est = estimate_model_ram_bytes(&w, mm_b, 0) / if ssd_streaming { 3 } else { 1 };
            svc.door_rt()
                .acquire_heavy_lease_sync(HeavyModelKind::LocalChat, &mid, est, Some(&svc))
        })
        .await
        .map_err(|_| "Local model memory admission stopped.".to_owned())?
    }

    pub(crate) fn touch_local_chat_governor_lease(
        &self,
        model_id_hint: Option<&str>,
    ) -> Option<LocalHeavyLeaseGuard> {
        self.door_rt()
            .touch_resident_heavy(HeavyModelKind::LocalChat, model_id_hint)
    }

    pub(crate) fn clear_local_chat_governor_slot(&self, model_id: &str) {
        self.lock_inner()
            .governor
            .clear_heavy_model(HeavyModelKind::LocalChat, model_id);
    }

    pub fn unload_local_models(&self) -> bool {
        let rt = self.door_rt();
        let model = Arc::clone(&self.lock_inner().workspace_agent.managed_llama);
        let st = model.status();
        let loaded = st.running || rt.rewriter_worker.status().running;
        rt.stop_rewriter_worker();
        model.stop();
        if let Some(id) = st.model_id.as_deref() {
            self.clear_local_chat_governor_slot(id);
        }
        rt.reconcile_dead_heavy_slots();
        let neural_unloaded = rt.neural_pii.invalidate();
        self.refresh_local_models_off_lock();
        self.voice_unload_if_idle(Duration::ZERO) || loaded || neural_unloaded
    }

    pub fn running_model_worker(&self) -> Option<String> {
        let worker = self.lock_inner().workspace_agent.managed_llama.status();
        worker
            .running
            .then(|| worker.model_name.unwrap_or(worker.summary))
    }

    fn local_model_readiness(&self) -> (bool, Option<String>) {
        let g = self.lock_inner();
        let llama_st = g.workspace_agent.managed_llama.status();
        let label = g
            .workspace_agent
            .cached_local_models
            .iter()
            .find(|m| m.installed && m.runnable_on_host)
            .map(|m| m.display_name.clone())
            .or_else(|| llama_st.running.then_some(llama_st.model_name).flatten());
        let ready =
            llama_st.running || !g.workspace_agent.missing_builtin_model() || label.is_some();
        (ready, label)
    }

    /// Use the same live Tor check as the status bar without gathering model and app details.
    pub fn door_tor_ready(&self) -> bool {
        let rt = self.door_rt();
        let generation = rt.live_tor_generation(&lock_unpoison(&rt.state));
        rt.probe_tor_snapshot(generation)
    }

    /// Returns a live snapshot of `CloakDoor`, Paranoid Mode, Tor cover traffic, and the prompt rewriter.
    pub fn door_gateway_snapshot(&self) -> DoorGatewaySnapshot {
        let rt = self.door_rt();
        let (local_ready, label) = self.local_model_readiness();
        rt.build_snapshot(local_ready, label)
    }

    fn activity_session(
        &self,
        expected_generation: u64,
    ) -> Result<std::sync::MutexGuard<'_, ServiceInner>, ServiceError> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(ServiceError::Locked(
                g.meta.lock_reason.clone().unwrap_or_default(),
            ));
        }
        if g.meta.service_generation != expected_generation {
            return Err(ServiceError::ExecutionBlocked(
                "The session changed.".into(),
            ));
        }
        Ok(g)
    }

    /// Deep links and other ledger writes need not update the session snapshot.
    pub fn activity_cursor(&self, expected_generation: u64) -> Result<u64, ServiceError> {
        Ok(self
            .activity_session(expected_generation)?
            .ledger
            .last_audit_seq()?)
    }

    pub fn door_recent_activity(
        &self,
        expected_generation: u64,
    ) -> Result<Vec<ActivityEntryDto>, ServiceError> {
        let g = self.activity_session(expected_generation)?;
        let rt = g.door_gateway.get().expect("door gateway initialized");
        Ok(rt.door_state.list_recent_activity())
    }

    pub fn list_unified_activity(
        &self,
        expected_generation: u64,
    ) -> Result<Vec<ConnectedActivity>, ServiceError> {
        use cloak_core::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
        use cloak_core::{PermissionAuditEntry, redact_diagnostic_text};
        use std::cmp::Reverse;

        let path = self.data_dir().join("permissions/audit.json");
        let audit: Vec<PermissionAuditEntry> = read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES)
            .map_err(|_| ServiceError::ExecutionBlocked("Cannot read activity.".into()))?
            .unwrap_or_default();
        let mut rows = Vec::new();
        for mut event in self.door_recent_activity(expected_generation)? {
            event.app_name = redact_diagnostic_text(&event.app_name);
            event.model = None;
            event.summary = format!("HTTP {} · {} ms", event.status_code, event.duration_ms);
            rows.push(ConnectedActivity::Request(event));
        }
        for mut event in audit {
            event.app_name = redact_diagnostic_text(&event.app_name);
            event.detail = redact_diagnostic_text(&event.detail);
            rows.push(ConnectedActivity::Permission(event));
        }
        let key = |r: &ConnectedActivity| match r {
            ConnectedActivity::Request(e) => (e.timestamp, ("door", e.id)),
            ConnectedActivity::Permission(e) => (e.timestamp, ("permission", e.id)),
        };
        let mut seen = std::collections::HashSet::new();
        rows.sort_by_key(|row| Reverse(key(row).0));
        rows.retain(|row| seen.insert(key(row).1));
        rows.truncate(120);
        Ok(rows)
    }

    pub fn ledger_activity(
        &self,
        expected_generation: u64,
    ) -> Result<Vec<(wallet_clear_sign_core::RedactedEventSummary, String)>, ServiceError> {
        let g = self.activity_session(expected_generation)?;
        Ok(g.ledger
            .map_audit_events(|event, time| (event, time.to_owned()))?)
    }

    /// Passive, zero-network read of active provider and per-model cooldowns from Door's
    /// `ProviderHealth` table. Strictly side-effect free.
    pub fn door_provider_cooldowns(&self) -> Vec<ProviderCooldownSnapshot> {
        if self.lock_inner().meta.locked {
            return Vec::new();
        }
        self.door_rt().door_state.provider_cooldowns()
    }

    /// Updates per-app daily, monthly, and per-request spend caps through Door's single
    /// revision-aware Connected Apps gateway without modifying routing, pause, or Local Only rules.
    pub fn set_connected_app_spend_limits(
        &self,
        generation: u64,
        app_id: Uuid,
        revision: Uuid,
        limits: ConnectedAppSpendLimits,
    ) -> Result<(), String> {
        limits.validate()?;
        let _dispatch = self.dispatch_invalidation_gate.lock().expect("gate");
        let rt = {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != generation {
                return Err("Session changed. Reopen the app rules.".into());
            }
            g.door_gateway.get().ok_or("App rules are unavailable.")?
        };
        if rt.is_readonly_or_closed() {
            return Err("App rules are read-only in this session.".into());
        }
        let (apps, read_err) = rt.door_state.file_app_states();
        if let Some(err) = read_err {
            return Err(format!("Could not read Connected Apps: {err}"));
        }
        let current = apps
            .into_iter()
            .find(|a| a.saved.id == app_id && a.revision == revision)
            .ok_or("App rules changed. Review the current settings.")?;
        let mut policy = current.effective.ok_or("This connection was removed.")?;
        policy.daily_limit_micro_usd = limits.daily_limit_micro_usd;
        policy.monthly_limit_micro_usd = limits.monthly_limit_micro_usd;
        policy.per_request_limit_micro_usd = limits.per_request_limit_micro_usd;
        let result = rt.door_state.edit_file_app(app_id, revision, Some(policy));
        let mut g = self.lock_inner();
        g.broadcast_current(ServiceEventKind::ConnectedAppsChanged);
        if result.is_ok() {
            broadcast_workspace_update(&mut g, None);
        }
        result
    }

    /// Side-effect-free live snapshot of Door's bounded 200-event routing & privacy telemetry,
    /// isolated blocked attempts, active cooldowns, and effective transport posture.
    /// Metadata only — never includes raw prompts, replies, or secrets.
    pub fn door_routing_map_snapshot(
        &self,
        expected_generation: u64,
    ) -> Result<DoorRoutingMapSnapshot, ServiceError> {
        let rt = self
            .activity_session(expected_generation)?
            .door_gateway
            .get()
            .expect("door gateway initialized");
        let cfg = rt.door_state.config();
        let active_cooldowns = rt.door_state.provider_cooldowns();
        let mut events = rt.door_state.list_routing_events();
        let redact = cloak_core::redact_diagnostic_text;
        let (mut total_answered, mut total_blocked, mut total_fallback_hops) = (0usize, 0, 0);
        let (mut total_masked_details, mut total_restored_details) = (0usize, 0usize);
        for ev in &mut events {
            ev.app_name = redact(&ev.app_name);
            ev.summary = redact(&ev.summary);
            ev.fallback_reason = ev.fallback_reason.as_deref().map(redact);
            ev.skipped_alternatives
                .iter_mut()
                .for_each(|s| s.reason = redact(&s.reason));
            match ev.outcome {
                DoorRoutingOutcome::Answered => total_answered += 1,
                DoorRoutingOutcome::Blocked => total_blocked += 1,
                DoorRoutingOutcome::Cancelled | DoorRoutingOutcome::Error => {}
            }
            total_fallback_hops += usize::from(ev.selected_route != ev.requested_route);
            total_masked_details = total_masked_details.saturating_add(ev.masked_count);
            total_restored_details = total_restored_details.saturating_add(ev.restored_count);
        }
        let blocked_events = events
            .iter()
            .filter(|ev| ev.outcome == DoorRoutingOutcome::Blocked)
            .cloned()
            .collect();
        Ok(DoorRoutingMapSnapshot {
            retained_count: events.len(),
            default_transport: cloak_door::effective_transport_for_route(&cfg, cfg.default_route),
            events,
            blocked_events,
            active_cooldowns,
            default_route: cfg.default_route,
            default_provider: cfg.default_route.provider_name().into(),
            security_profile: cfg.effective_security_profile(),
            offline_session_enforced: cfg.offline_session_enforced,
            door_paused: cfg.door_paused,
            smart_auto_failover: cfg.smart_auto_failover,
            retention_cap: cloak_door::MAX_ACTIVITY_ENTRIES,
            total_answered,
            total_blocked,
            total_fallback_hops,
            total_masked_details,
            total_restored_details,
            generated_at: Some(chrono::Utc::now()),
        })
    }

    /// Returns a cloned snapshot of the active `CloakDoor` spend policy.
    pub fn door_gateway_spend_policy(&self) -> cloak_core::spend_guard::SpendPolicy {
        self.door_rt().door_state.config().spend_policy.clone()
    }

    /// Install saved limits before the first window can edit them. Only the probes
    /// and listener startup belong on the background executor.
    pub fn prepare_door_gateway_bootstrap(
        &self,
        port: u16,
        spend_guard_enabled: bool,
        daily_cap_micro_usd: u64,
        monthly_cap_micro_usd: u64,
        per_call_cap_micro_usd: u64,
        rewrite_mode: FirewallRewriteMode,
    ) -> Option<impl FnOnce() + Send + 'static> {
        let rt = self.door_rt();
        if rt.closed.load(Ordering::Acquire) || rt.bootstrapped.swap(true, Ordering::SeqCst) {
            return None;
        }
        let start_gen = rt.generation.load(Ordering::SeqCst);
        let (fixture, paused, offline, locked) = {
            let g = self.lock_inner();
            (
                g.fixture_mode,
                g.meta.apps_paused,
                g.meta.offline_session_enforced,
                g.meta.locked,
            )
        };
        if fixture || self.has_external_readonly_host() {
            return None;
        }
        let safe_port = port.clamp(MIN_DOOR_PORT, MAX_DOOR_PORT);
        let policy_rewrite_enabled = lock_unpoison(&rt.state).policy.rewrite_enabled;
        let mode_to_sync = configured_rewrite_mode(policy_rewrite_enabled, rewrite_mode);
        {
            let mut st = lock_unpoison(&rt.state);
            st.configured_port = safe_port;
            if !rt.paranoid_enabled_atomic.load(Ordering::Acquire) {
                st.rewrite_mode = mode_to_sync;
            }
            if rt.generation.load(Ordering::SeqCst) == start_gen {
                (st.paused, st.offline, st.suspended_by_lock) = (paused, offline, locked);
                st.suspend_reason = locked.then(|| {
                    "CloakDoor is suspended while the session is locked. Unlock to start."
                        .to_owned()
                });
            }
            st.enabled = true;
            rt.bump_server_gens();
        }
        rt.door_state.update_config(|c| {
            c.apply_spend_policy_patch(SpendPolicyPatch {
                enabled: Some(spend_guard_enabled),
                daily_limit_micro_usd: Some(daily_cap_micro_usd),
                // Settings uses zero for an unset monthly limit. Preserve a literal
                // zero in an upgraded policy, where it means no spending.
                monthly_limit_micro_usd: Some(
                    (monthly_cap_micro_usd > 0
                        || c.spend_policy.monthly_limit_micro_usd == Some(0))
                    .then_some(monthly_cap_micro_usd),
                ),
                per_call_limit_micro_usd: Some(per_call_cap_micro_usd),
                ..Default::default()
            });
        });
        Some(move || {
            let _ = rt.refresh_tor_probe_sync();
            rt.sync_door_config_and_readiness();
            if lock_unpoison(&rt.state).can_run() {
                rt.ensure_managed_tor_async();
                rt.reconcile_server(false);
                rt.reconcile_cover_worker(false);
            }
            rt.notify_ui();
        })
    }

    fn door_action_error(
        &self,
        rt: &DoorGatewayRuntime,
        message: impl Into<String>,
    ) -> DoorGatewaySnapshot {
        lock_unpoison(&rt.state).action_error = Some(message.into());
        rt.notify_ui();
        self.door_gateway_snapshot()
    }

    fn door_policy_error(&self, rt: &DoorGatewayRuntime, error: String) -> DoorGatewaySnapshot {
        lock_unpoison(&rt.state).policy_error = Some(error.clone());
        self.door_action_error(rt, error)
    }

    /// Applies field-scoped configuration changes to `CloakDoor`, persisting any mutated policy
    /// fields into `<data_dir>/door-gateway-policy.json` (symlink-checked, atomic, `0600` on Unix)
    /// and reconciling the loopback `127.0.0.1` listener and Tor cover-traffic worker.
    pub fn door_gateway_apply_config(&self, cfg: DoorGatewayConfig) -> DoorGatewaySnapshot {
        self.apply_gateway_config(cfg, None)
    }

    fn apply_gateway_config(
        &self,
        mut cfg: DoorGatewayConfig,
        token_tor: Option<bool>,
    ) -> DoorGatewaySnapshot {
        let rt = self.door_rt();
        if rt.closed.load(Ordering::Acquire) {
            return self.door_action_error(&rt, GATEWAY_CLOSED);
        }
        if let Some(port) = cfg.port
            && !(MIN_DOOR_PORT..=MAX_DOOR_PORT).contains(&port)
        {
            return self.door_action_error(&rt, invalid_port_message());
        }
        let session_locked = self.lock_inner().meta.locked;
        let only_pause_or_stop = token_tor.is_none()
            && cfg.enabled != Some(true)
            && cfg.paused != Some(false)
            && DoorGatewayConfig {
                enabled: None,
                paused: None,
                ..cfg.clone()
            } == DoorGatewayConfig::default();
        if session_locked && !only_pause_or_stop {
            return self.door_action_error(
                &rt,
                "CloakDoor cannot be modified or started while the session is locked. Unlock first.",
            );
        }

        let desired_rewrite_mode = match (cfg.rewrite_mode, cfg.rewrite_enabled) {
            (Some(mode), _) => Some(mode),
            (None, Some(true)) => Some(configured_rewrite_mode(
                true,
                lock_unpoison(&rt.state).rewrite_mode,
            )),
            (None, Some(false)) => Some(FirewallRewriteMode::Off),
            (None, None) => None,
        };
        let policy_patch = PolicyFieldPatch {
            token_tor,
            block_secrets: cfg.block_secrets,
            mask_entities: cfg.mask_entities,
            neural_pii_enabled: cfg.neural_pii_enabled,
            cover_traffic: cfg.cover_traffic,
            rewrite_enabled: desired_rewrite_mode.map(|m| m != FirewallRewriteMode::Off),
            ..PolicyFieldPatch::default()
        };
        {
            let _paranoid_guard = lock_unpoison(&rt.paranoid_op_lock);
            let door_cfg = rt.door_state.config();
            let fw_patch = FirewallRulePatch {
                token_tor,
                block_secrets: cfg.block_secrets,
                mask_entities: cfg.mask_entities,
                neural_pii: cfg.neural_pii_enabled,
                cover: cfg.cover_traffic,
                rewrite_mode: desired_rewrite_mode,
                spend_guard_enabled: cfg.spend_guard_enabled,
                ..FirewallRulePatch::default()
            };
            if let Err(msg) = door_cfg.validate_firewall_patch(&fw_patch) {
                return self.door_action_error(&rt, msg);
            }
            let eff_profile = door_cfg.effective_security_profile();
            let tor_cover = eff_profile.enforces_tor_and_cover();
            if let Some(msg) = if token_tor.is_some()
                && (rt.is_readonly_or_closed() || door_cfg.offline_session_enforced)
            {
                Some("Cloud routing is unavailable in this session.")
            } else if tor_cover && token_tor == Some(false) {
                Some("Anonymous cloud requires Tor.")
            } else if tor_cover && cfg.cover_traffic == Some(false) {
                Some("Cover traffic stays on under Anonymous cloud (Tor).")
            } else if eff_profile.enforces_prompt_rewriting()
                && matches!(desired_rewrite_mode, Some(FirewallRewriteMode::Off))
            {
                Some("Prompt rewriting stays on under Anonymous cloud (Tor).")
            } else {
                None
            } {
                return self.door_action_error(&rt, msg);
            }
            if !policy_patch.is_empty()
                && let Err(err) = rt.save_policy_locked(policy_patch)
            {
                return self.door_policy_error(&rt, err);
            }
        }

        if token_tor.is_some() {
            rt.door_state.cancel_boundless_review();
            invalidate_boundless_in(&mut self.lock_inner());
        }
        if cfg.neural_pii_enabled == Some(false) {
            rt.neural_pii.invalidate();
        }

        // Spend-only edits never touch the listener or wait for its probes.
        if cfg.spend_guard_enabled.is_some() || cfg.daily_cap_micro_usd.is_some() {
            rt.door_state.update_config(|c| {
                c.apply_spend_policy_patch(SpendPolicyPatch {
                    enabled: cfg.spend_guard_enabled.take(),
                    daily_limit_micro_usd: cfg.daily_cap_micro_usd.take(),
                    ..Default::default()
                });
            });
            invalidate_boundless_in(&mut self.lock_inner());
            if cfg == DoorGatewayConfig::default() {
                rt.generation.fetch_add(1, Ordering::SeqCst);
                rt.notify_ui();
                return self.door_gateway_snapshot();
            }
        }

        let (paused_changed, need_server_reconcile) = {
            let mut st = lock_unpoison(&rt.state);
            if st.suspended_by_lock
                && (cfg.enabled == Some(true) || cfg.paused == Some(false) || cfg.restart)
            {
                drop(st);
                return self.door_action_error(
                    &rt,
                    "CloakDoor is suspended while the session is locked. Unlock first.",
                );
            }
            st.action_error = None;
            let paused_changed = cfg.paused.filter(|&p| p != st.paused);
            let need_server_reconcile = cfg.restart
                || cfg.enabled.is_some_and(|e| e != st.enabled)
                || (st.bind_error.is_some()
                    && (cfg.enabled == Some(true) || cfg.paused == Some(false)))
                || cfg
                    .port
                    .is_some_and(|p| p != st.configured_port || !st.running);
            st.enabled = cfg.enabled.unwrap_or(st.enabled);
            st.configured_port = cfg.port.unwrap_or(st.configured_port);
            st.rewrite_mode = desired_rewrite_mode.unwrap_or(st.rewrite_mode);
            if cfg.port.is_some() || cfg.restart {
                st.bind_error = None;
            }
            if need_server_reconcile {
                rt.bump_server_gens();
            } else {
                rt.generation.fetch_add(1, Ordering::SeqCst);
            }
            (paused_changed, need_server_reconcile)
        };

        // Lifecycle owns the pause flag, pending prompts, sessions and listener.
        // Never hold a gateway lock while dispatching a lifecycle event.
        if let Some(paused) = paused_changed {
            if self
                .handle_lifecycle_event(LifecycleEvent::DoorPaused(paused))
                .is_err()
                && (!paused || !rt.pause_save_pending.load(Ordering::Acquire))
            {
                return self.door_action_error(
                    &rt,
                    if paused {
                        "Could not pause apps. Try again."
                    } else {
                        "Apps remain paused. Try Resume again."
                    },
                );
            }
            return self.door_gateway_snapshot();
        }

        if cfg.enabled == Some(false) || desired_rewrite_mode == Some(FirewallRewriteMode::Off) {
            rt.stop_rewriter_worker();
        }
        rt.refresh_probes();
        if cfg.cover_traffic.is_some() {
            rt.sync_guest_transports();
        }
        rt.sync_door_config_and_readiness();
        if need_server_reconcile {
            rt.reconcile_server(cfg.restart);
        }
        rt.reconcile_cover_worker(false);
        rt.reconcile_managed_tor_async();
        rt.notify_ui();
        self.door_gateway_snapshot()
    }

    // Turning cloud off applies immediately. Turning it back on waits for the
    // preference to be saved, so a failed save never expands access.
    pub(super) fn change_connected_app_route(
        &self,
        change: CloudRouteChange,
    ) -> Result<(), ServiceError> {
        let rt = self.door_rt();
        let (result, staged) = {
            let _dispatch = self.dispatch_invalidation_gate.lock().expect("gate");
            let _io = lock_unpoison(&rt.policy_io_lock);
            let (default, suspended) = rt.door_state.connected_app_route();
            let previous = lock_unpoison(&rt.state)
                .policy
                .selected_route(default, suspended);
            let (route, stage) = {
                let mut g = self.lock_inner();
                let profile = wire_to_profile(&g.meta.security_profile);
                let route = match change {
                    CloudRouteChange::Enable(target) => {
                        target.filter(|r| r.is_cloud()).unwrap_or(previous)
                    }
                    CloudRouteChange::Disable => DoorRoute::Local,
                    CloudRouteChange::Select(route) => route,
                    CloudRouteChange::Cycle => next_allowed_route(previous, profile),
                };
                let stage = matches!(
                    change,
                    CloudRouteChange::Select(_) | CloudRouteChange::Cycle
                ) && (suspended || !default.is_cloud());
                let disallowed = g.meta.offline_session_enforced
                    || (!stage && g.meta.apps_paused)
                    || !profile.allows_route(route);
                if g.meta.locked || rt.is_readonly_or_closed() || (route.is_cloud() && disallowed) {
                    return Err(ServiceError::ExecutionBlocked(
                        "Review Connected Apps before switching.".into(),
                    ));
                }
                if route == DoorRoute::Local {
                    rt.door_state.set_connected_app_route(route);
                    invalidate_boundless_in(&mut g);
                }
                (route, stage)
            };
            let saved = rt.save_policy_patch(PolicyFieldPatch {
                cloud_suspended: (!stage).then_some(!route.is_cloud()),
                preferred_cloud_route: Some(if route.is_cloud() { route } else { previous }),
                ..Default::default()
            });
            let mut g = self.lock_inner();
            if saved.is_ok() && !stage && route.is_cloud() {
                rt.door_state.set_connected_app_route(route);
                if previous != route {
                    invalidate_boundless_in(&mut g);
                }
            }
            g.broadcast_current(ServiceEventKind::ConnectedAppsChanged);
            (saved, stage)
        };
        if !staged {
            rt.refresh_probes();
            rt.sync_door_config_and_readiness();
            rt.reconcile_managed_tor_async();
            rt.notify_ui();
        }
        result.map_err(|e| {
            ServiceError::ExecutionBlocked(format!("Could not save cloud routing. {e}"))
        })
    }

    /// Save through the same profile and policy path as other privacy settings.
    pub fn door_gateway_set_token_tor(&self, enabled: bool) -> Result<(), String> {
        let snap = self.apply_gateway_config(DoorGatewayConfig::default(), Some(enabled));
        if let Some(err) = snap.policy_error {
            return Err(err);
        }
        if snap.active_policy.token_tor != Some(enabled)
            || self.door_route_settings().token_tor != enabled
        {
            return Err(snap
                .last_error
                .unwrap_or_else(|| "Could not change Cloud transport.".into()));
        }
        Ok(())
    }

    /// Reopens `credentials.enc` off-lock and swaps it into `CloakDoor`'s shared
    /// `CompositeUpstreamAdapter` credential handle without restarting the active port bind.
    pub fn door_gateway_reload_credentials(&self) {
        self.lock_inner().boundless_verified = None;
        self.door_rt().door_state.cancel_boundless_review();
        self.door_gateway_refresh_store();
    }

    pub(super) fn door_gateway_refresh_store(&self) {
        let Some(rt) = ({
            let g = self.lock_inner();
            (!g.meta.locked).then(|| g.door_gateway.get()).flatten()
        }) else {
            return;
        };
        let _reload_guard = lock_unpoison(&rt.cred_reload_lock);
        if rt.closed.load(Ordering::Acquire) {
            return;
        }
        *lock_unpoison(&rt.credentials) =
            open_credentials_non_mutating(&rt.data_dir, rt.fixture_mode);
        rt.generation.fetch_add(1, Ordering::SeqCst);
        rt.notify_ui();
    }

    fn switch_chat_history(&self, rt: &DoorGatewayRuntime, enabled: bool, history: Option<bool>) {
        // Publish the mode and rotate editor scopes together, after outstanding saves finish.
        let mut g = self.lock_chat_history();
        if enabled {
            g.skycloak.quill = Default::default();
        }
        g.workspace_agent.set_paranoid_history(enabled, history);
        rt.paranoid_enabled_atomic.store(enabled, Ordering::Release);
        broadcast_workspace_update(&mut g, None);
    }

    /// Enables or disables 1-click Paranoid Mode via `CloakConfig::set_paranoid_mode` and
    /// `cloak_core::evaluate_paranoid_status`, saving the prior non-paranoid posture on enable
    /// and restoring it cleanly on disable.
    pub fn door_gateway_set_paranoid_mode(&self, enabled: bool) -> DoorGatewaySnapshot {
        let rt = self.door_rt();
        let _paranoid_guard = lock_unpoison(&rt.paranoid_op_lock);
        if rt.closed.load(Ordering::Acquire) {
            return self.door_action_error(&rt, GATEWAY_CLOSED);
        }
        let (already, session_locked, mut cur_profile) = {
            let g = self.lock_inner();
            (
                rt.paranoid_enabled_atomic.load(Ordering::Acquire),
                g.meta.locked,
                wire_to_profile(&g.meta.security_profile),
            )
        };
        if already == enabled {
            if !session_locked {
                rt.refresh_probes();
                rt.sync_door_config_and_readiness();
            }
            return self.door_gateway_snapshot();
        }
        if session_locked {
            return self.door_action_error(
                &rt,
                if enabled {
                    UNLOCK_TO_ENABLE
                } else {
                    "Unlock Cloak before turning off Paranoid Mode."
                },
            );
        }
        let (prev_cover, prev_rewrite_mode, prev_rewrite_enabled) = {
            let st = lock_unpoison(&rt.state);
            (
                st.policy.cover_traffic,
                st.rewrite_mode,
                st.policy.rewrite_enabled,
            )
        };

        let saved = if enabled {
            let _ = self.refresh_local_models_off_lock();
            // Re-check lock & posture after off-lock model discovery to close lock-transition races.
            let (locked_now, cur_save_history) = {
                let g = self.lock_inner();
                cur_profile = wire_to_profile(&g.meta.security_profile);
                (g.meta.locked, g.workspace_agent.save_history_enabled)
            };
            if locked_now {
                return self.door_action_error(&rt, UNLOCK_TO_ENABLE);
            }
            if rt.closed.load(Ordering::Acquire) {
                return self.door_action_error(&rt, GATEWAY_CLOSED);
            }
            // Save the proposed posture without publishing it to other windows before the write succeeds.
            let enable = |c: &mut CloakConfig| {
                c.firewall_snapshot.security_profile = cur_profile;
                c.firewall_snapshot.cover = prev_cover;
                c.firewall_snapshot.rewrite_mode = prev_rewrite_mode;
                c.set_paranoid_mode(true);
            };
            let mut proposed = rt.door_state.config();
            enable(&mut proposed);
            let persisted = ParanoidPersistedState {
                version: PARANOID_STATE_VERSION,
                enabled: true,
                saved_posture: proposed.paranoid_saved_posture,
                saved_save_history: Some(cur_save_history),
            };
            if let Err(err) = rt.persist_paranoid_locked(Some(&persisted)) {
                return self.door_policy_error(&rt, err);
            }
            self.switch_chat_history(&rt, true, Some(false));
            let (prev_cfg, applied_route) = {
                let mut st = lock_unpoison(&rt.state);
                let prev_cfg = rt.door_state.config();
                let applied = rt.door_state.update_config(enable);
                st.saved_save_history = Some(cur_save_history);
                st.set_posture(
                    SecurityProfile::AnonCloud,
                    FirewallRewriteMode::Review,
                    true,
                    true,
                );
                st.action_error = None;
                rt.generation.fetch_add(1, Ordering::SeqCst);
                (prev_cfg, applied.default_route)
            };
            if cur_profile != SecurityProfile::AnonCloud
                && let Err(err) = self.handle_lifecycle_event(
                    LifecycleEvent::SecurityProfileChanged(SecurityProfile::AnonCloud),
                )
            {
                let mut st = lock_unpoison(&rt.state);
                // Restore only Paranoid Mode's fields. Offline, pause and spend can change independently.
                rt.door_state.update_config(|c| {
                    c.paranoid_mode_enabled = prev_cfg.paranoid_mode_enabled;
                    c.paranoid_saved_posture = prev_cfg.paranoid_saved_posture;
                    if c.default_route == applied_route {
                        c.default_route = prev_cfg.default_route;
                    }
                    let before = prev_cfg.firewall_snapshot;
                    let fw = &mut c.firewall_snapshot;
                    fw.security_profile = before.security_profile;
                    fw.token_tor = before.token_tor;
                    fw.cover = before.cover;
                    fw.rewrite_mode = before.rewrite_mode;
                    fw.boundless_attribution = before.boundless_attribution;
                });
                st.saved_save_history = None;
                st.set_posture(
                    cur_profile,
                    prev_rewrite_mode,
                    prev_cover,
                    prev_rewrite_enabled,
                );
                st.action_error = Some(err.to_string());
                rt.generation.fetch_add(1, Ordering::SeqCst);
                drop(st);
                self.switch_chat_history(&rt, false, Some(cur_save_history));
                if let Err(cleanup_error) = rt.persist_paranoid_locked(None) {
                    lock_unpoison(&rt.state).policy_error = Some(cleanup_error);
                }
                rt.notify_ui();
                return self.door_gateway_snapshot();
            }
            self.external_mcp_teardown_all();
            rt.save_policy_locked(PolicyFieldPatch::privacy(true, true))
        } else {
            let saved_profile = rt
                .door_state
                .config()
                .paranoid_saved_posture
                .as_ref()
                .map_or(SecurityProfile::LocalOnly, |p| p.security_profile);
            if let Err(err) = rt.persist_paranoid_locked(None) {
                return self.door_action_error(&rt, err);
            }
            let fw = rt
                .door_state
                .update_config(|c| c.set_paranoid_mode(false))
                .firewall_snapshot;
            let rewrite_on = fw.rewrite_mode != FirewallRewriteMode::Off;
            let restored_history = {
                let mut st = lock_unpoison(&rt.state);
                st.set_posture(saved_profile, fw.rewrite_mode, fw.cover, rewrite_on);
                st.action_error = None;
                rt.generation.fetch_add(1, Ordering::SeqCst);
                st.saved_save_history.take()
            };
            let saved = rt.save_policy_locked(PolicyFieldPatch::privacy(fw.cover, rewrite_on));
            self.switch_chat_history(&rt, false, restored_history);
            if cur_profile != saved_profile
                && let Err(err) = self
                    .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(saved_profile))
            {
                lock_unpoison(&rt.state).action_error = Some(err.to_string());
            }
            saved
        };
        if let Err(err) = saved {
            lock_unpoison(&rt.state).policy_error = Some(err);
        }

        rt.refresh_probes();
        rt.sync_door_config_and_readiness();
        rt.reconcile_cover_worker(false);
        if enabled {
            rt.ensure_managed_tor_async();
        }
        let mut snap = self.door_gateway_snapshot();
        if snap.last_error.is_none() && snap.policy_error.is_none() {
            snap.paranoid.last_notice = Some(if enabled {
                let s = &snap.paranoid.status;
                s.missing_prerequisite
                    .clone()
                    .unwrap_or_else(|| s.live_readiness.clone())
            } else {
                format!(
                    "Paranoid Mode is off. Restored {}.",
                    snap.security_profile.short_title()
                )
            });
        }
        rt.notify_ui();
        snap
    }

    /// Explicitly shuts down the persistent `CloakDoor` listener, cover-traffic worker, and rewriter worker.
    pub fn door_gateway_shutdown(&self) {
        self.stop_blackthorn_bridge();
        self.door_rt().shutdown_sync();
    }

    pub(crate) fn door_gateway_handle_lifecycle(&self, action: DoorLifecycleAction) {
        let rt = self.door_rt();
        if matches!(
            action,
            DoorLifecycleAction::HardSuspend(_) | DoorLifecycleAction::DoorPaused(true)
        ) || self.lock_inner().meta.locked
        {
            rt.context_backend.cancel_pending_prompt();
        }
        let action = match action {
            DoorLifecycleAction::ProfileChanged(profile) if self.lock_inner().meta.locked => {
                lock_unpoison(&rt.state).security_profile = profile;
                DoorLifecycleAction::HardSuspend("Unlock Cloak to resume Connected Apps.")
            }
            action => action,
        };
        let mut sync_cover = false;
        match action {
            DoorLifecycleAction::HardSuspend(reason) => {
                rt.hard_suspended_atomic.store(true, Ordering::Release);
                let mut st = lock_unpoison(&rt.state);
                st.suspended_by_lock = true;
                st.suspend_reason = st.enabled.then(|| reason.to_owned());
                st.bind_error = None;
                rt.bump_server_gens();
                drop(st);
                rt.hard_suspend_door();
                rt.reconcile_dead_heavy_slots();
            }
            DoorLifecycleAction::DoorPaused(paused) => {
                let mut st = lock_unpoison(&rt.state);
                (st.paused, st.action_error) = (paused, None);
                rt.bump_server_gens();
                drop(st);
                if paused {
                    rt.suspend_listener(false);
                } else {
                    rt.resume_listener();
                }
            }
            DoorLifecycleAction::ProfileChanged(profile) => {
                lock_unpoison(&rt.state).security_profile = profile;
                if profile.allows_any_cloud() {
                    rt.ensure_managed_tor_async();
                } else {
                    rt.stop_managed_tor_async();
                    if rt.rewriter_can_stay_warm() {
                        rt.rewriter_stop_tx.send_modify(|n| *n = n.wrapping_add(1));
                    } else {
                        rt.stop_rewriter_worker();
                    }
                    rt.neural_pii.invalidate();
                }
                sync_cover = true;
            }
            DoorLifecycleAction::OfflineChanged(offline) => {
                lock_unpoison(&rt.state).offline = offline;
                rt.bump_server_gens();
                if offline {
                    rt.hard_suspend_door();
                } else {
                    rt.refresh_probes();
                    rt.resume_listener();
                }
            }
            DoorLifecycleAction::TorChanged(available) => {
                lock_unpoison(&rt.state).tor_available_flag = available;
                if available {
                    rt.refresh_probes();
                    rt.ensure_managed_tor_async();
                } else {
                    rt.stop_managed_tor_async();
                }
                rt.cover_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
                sync_cover = true;
            }
            DoorLifecycleAction::Unlocked => {
                rt.hard_suspended_atomic.store(false, Ordering::Release);
                let mut st = lock_unpoison(&rt.state);
                let was = std::mem::take(&mut st.suspended_by_lock);
                st.suspend_reason = None;
                if was {
                    st.action_error = None;
                    rt.bump_server_gens();
                }
                let resume = was && st.can_run();
                drop(st);
                if resume {
                    rt.refresh_probes();
                    rt.resume_listener();
                }
            }
        }
        if sync_cover {
            rt.sync_door_config_and_readiness();
            rt.reconcile_cover_worker(false);
        }
        rt.on_zkapi_lifecycle_change();
        rt.door_state.cancel_boundless_review();
        rt.notify_ui();
    }

    pub(crate) fn sync_door_gateway_from_meta(&self) {
        let (profile, paused, offline, tor, ro_dir) = {
            let g = self.lock_inner();
            (
                wire_to_profile(&g.meta.security_profile),
                g.meta.apps_paused,
                g.meta.offline_session_enforced,
                g.meta.tor_available,
                g.readonly_host_dir.clone(),
            )
        };
        let rt = self.door_rt();
        {
            let mut st = lock_unpoison(&rt.state);
            if !rt.paranoid_enabled_atomic.load(Ordering::Acquire) {
                st.security_profile = profile;
            }
            st.paused = paused;
            st.offline = offline;
            st.tor_available_flag = tor;
            if let Some(ro) = ro_dir.as_deref() {
                let host_cfg = load_readonly_cloak_config(&rt.data_dir, Some(ro));
                if host_cfg.door_port >= MIN_DOOR_PORT {
                    st.configured_port = host_cfg.door_port;
                }
                *lock_unpoison(&rt.fallback_local_url) = host_cfg.local_server_url;
            }
        }
        rt.sync_guest_transports();
        rt.sync_door_config_and_readiness();
        if !rt.door_state.config().neural_pii {
            rt.neural_pii.invalidate();
        }
    }
}

mod boundless;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod sealed_guest;
mod zkapi;
pub use boundless::{BoundlessModel, BoundlessPrice};
pub use cloak_door::server::{BoundlessReview, BoundlessReviewStep, BoundlessTaskSession};
pub use cloak_door::{PayQuote, WithdrawalFeeEstimate, ZkApiState, ZkApiWallet};
pub use zkapi::{
    ZkApiDepositSnapshot, ZkApiWithdrawOutcome, ZkApiWithdrawalQuoteView, format_eth_wei,
    format_zkapi_expiry_date, quote_expires_at_unix_secs,
};
