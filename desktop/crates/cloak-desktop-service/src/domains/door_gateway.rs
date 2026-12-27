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
use cloak_core::models::{
    default_models_dir, detect_system_memory_gib, inspect_rewording_model, rewording_model,
    verify_rewording_model,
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
    server: Option<DoorServer>,
}

impl MutableDoorState {
    fn can_run(&self) -> bool {
        self.enabled && !self.paused && !self.offline && !self.suspended_by_lock
    }

    fn take_server(&mut self) -> Option<DoorServer> {
        self.running = false;
        self.bound_port = None;
        self.server.take()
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
    state: Mutex<MutableDoorState>,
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
    paranoid_status_cache: Mutex<Option<(ParanoidReadinessInput, ParanoidStatusSnapshot)>>,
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

fn cached_host_ram_gib() -> u64 {
    static RAM: OnceLock<u64> = OnceLock::new();
    *RAM.get_or_init(|| detect_system_memory_gib().unwrap_or(16))
}

fn policy_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DOOR_GATEWAY_POLICY_FILE)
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

fn policy_from_config(cfg: &CloakConfig) -> DoorGatewayPolicy {
    let fw = &cfg.firewall_snapshot;
    DoorGatewayPolicy {
        block_secrets: fw.block_secrets,
        mask_entities: fw.mask_entities,
        neural_pii_enabled: cfg.neural_pii,
        cover_traffic: fw.cover,
        rewrite_enabled: fw.rewrite_mode != FirewallRewriteMode::Off,
        ..DoorGatewayPolicy::default()
    }
}

fn load_policy_readonly(
    data_dir: &Path,
    fallback: &CloakConfig,
) -> (DoorGatewayPolicy, Option<String>) {
    let (policy, error) = load_gateway_json::<DoorGatewayPolicy>(
        &policy_path(data_dir),
        DOOR_GATEWAY_POLICY_FILE,
        "using safe defaults without overwriting",
    );
    let mut policy = match (policy, &error) {
        (Some(saved), _) => saved,
        (None, None) => policy_from_config(fallback),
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

fn paranoid_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PARANOID_STATE_FILE)
}

fn load_paranoid_state(data_dir: &Path) -> (Option<ParanoidPersistedState>, Option<String>) {
    load_gateway_json(
        &paranoid_state_path(data_dir),
        PARANOID_STATE_FILE,
        "keeping file intact",
    )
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

fn persist_paranoid_state(data_dir: &Path, state: &ParanoidPersistedState) -> Result<(), String> {
    let path = paranoid_state_path(data_dir);
    with_locked_gateway_file(&path, PARANOID_STATE_FILE, || {
        let mut bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        bytes.push(b'\n');
        write_owner_only_atomically(&path, &bytes)
    })
    .map_err(|e| format!("Could not write {PARANOID_STATE_FILE}: {e}"))
}

fn persist_paranoid_off(data_dir: &Path) -> Result<(), String> {
    // Absence means the owner hasn't made a choice since upgrading from 0.11.
    persist_paranoid_state(
        data_dir,
        &ParanoidPersistedState {
            version: PARANOID_STATE_VERSION,
            enabled: false,
            saved_posture: None,
            saved_save_history: None,
        },
    )
}

/// Performs a symlink-checked, field-scoped atomic merge into `<data_dir>/door-gateway-policy.json`
/// (`0600` on Unix, owner-only DACL on Windows). Preserves any unknown keys owned by sibling lanes.
fn persist_policy_fields(
    data_dir: &Path,
    base: &DoorGatewayPolicy,
    patch: PolicyFieldPatch,
) -> Result<DoorGatewayPolicy, String> {
    let path = policy_path(data_dir);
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
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        format!(
                            "{DOOR_GATEWAY_POLICY_FILE} is not a JSON object; refusing to overwrite."
                        ),
                    ));
                }
                Err(err) => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        format!(
                            "{DOOR_GATEWAY_POLICY_FILE} could not be parsed ({err}); refusing to overwrite."
                        ),
                    ));
                }
            },
            Err(err) => {
                return Err(io::Error::other(format!(
                    "Could not inspect {DOOR_GATEWAY_POLICY_FILE} ({err}); refusing to overwrite."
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
        let mut parsed: DoorGatewayPolicy = serde_json::from_value(val.clone()).map_err(|e| {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("Invalid {DOOR_GATEWAY_POLICY_FILE} schema: {e}"),
            )
        })?;
        parsed.version = DOOR_GATEWAY_POLICY_VERSION;
        let mut bytes = serde_json::to_vec_pretty(&val).map_err(|e| {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("Could not encode {DOOR_GATEWAY_POLICY_FILE}: {e}"),
            )
        })?;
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

fn read_bounded_json_opt<T: serde::de::DeserializeOwned>(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Option<T> {
    let bytes = read_bounded_regular_file_if_present(path, max_bytes, label).ok()??;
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
    }) = read_bounded_json_opt(
        &data_dir.join("settings-prefs.json"),
        4 << 20,
        "settings-prefs.json",
    ) {
        models.apply(&mut cfg);
    }
    if let Some(pearl) = read_bounded_json_opt::<PearlPersistedState>(
        &pearl_state_path(data_dir),
        4 << 20,
        "pearl_state.json",
    ) {
        cfg.pearl_residency = pearl.profile.residency;
        cfg.pearl_custom_base_url = pearl.profile.custom_base_url;
        cfg.pearl_tor = pearl.profile.via_tor;
    }
    if let Some(state) = read_bounded_json_opt::<cloak_core::BlackthornPersistedState>(
        &cloak_core::blackthorn::blackthorn_state_path(data_dir),
        4 << 20,
        "blackthorn.json",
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
    if let Some(fw) = read_bounded_json_opt::<FireworksStateFile>(
        &data_dir.join("fireworks_state.json"),
        64 * 1024,
        "fireworks_state.json",
    ) {
        cfg.fireworks_residency = fw.residency;
    }
    zkapi::load_zkapi_care_overlay(data_dir, &mut cfg);
    if let Some(policy) = read_bounded_json_opt::<DoorGatewayPolicy>(
        &policy_path(data_dir),
        POLICY_MAX_BYTES,
        DOOR_GATEWAY_POLICY_FILE,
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

#[cfg(unix)]
fn extract_unix_socket_path(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    trimmed.strip_prefix("unix://").or_else(|| {
        ["socks5h://", "socks5://", ""]
            .into_iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix).filter(|s| s.starts_with('/')))
    })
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
        if let Some(unix) = std::env::var("CLOAK_TOR_SOCKS_UNIX")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .and_then(|s| {
                let p = PathBuf::from(&s);
                let abs = if p.is_absolute() {
                    p
                } else {
                    std::env::current_dir().ok()?.join(p)
                };
                is_non_symlink_unix_socket(&abs)
                    .then(|| abs.to_str().map(str::to_owned))
                    .flatten()
            })
        {
            return Some(unix);
        }
        for dir in config_dirs(data_dir, readonly_host_dir) {
            let mut candidates = vec![
                default_tor_unix_socket_path(&dir.join("run")),
                default_tor_unix_socket_path(dir),
                default_tor_unix_socket_path(&dir.join("tor")),
            ];
            if dir == default_data_dir() {
                candidates.push(default_tor_unix_socket_path(&default_runtime_dir()));
            }
            for sock in candidates {
                if is_non_symlink_unix_socket(&sock)
                    && let Some(s) = sock.to_str()
                {
                    return Some(s.to_owned());
                }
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
    let authority = rest.split('/').next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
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
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err("Refused non-loopback Tor SOCKS5 proxy address.".into());
    }
    Ok(addr)
}

fn probe_tor_raw_reachable_sync(raw: &str) -> bool {
    #[cfg(unix)]
    if let Some(sock_path) = extract_unix_socket_path(raw) {
        let p = Path::new(sock_path);
        return is_non_symlink_unix_socket(p) && UnixStream::connect(p).is_ok();
    }
    let Ok(addr) = parse_loopback_socks_addr(raw, "Tor") else {
        return false;
    };
    TcpStream::connect_timeout(&addr, TOR_CONNECT_TIMEOUT).is_ok()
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

fn rewrite_mode_label(mode: FirewallRewriteMode) -> &'static str {
    match mode {
        FirewallRewriteMode::Review => "Review",
        FirewallRewriteMode::Automatic => "Automatic",
        FirewallRewriteMode::Off => "Off",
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

fn format_bind_error(port: u16, err: &std::io::Error) -> String {
    match err.kind() {
        ErrorKind::AddrInUse => format!(
            "Another app is using localhost:{port}. Close it and retry, or change the port."
        ),
        ErrorKind::PermissionDenied => format!(
            "The system denied access to localhost:{port}. Check app permissions, then retry."
        ),
        _ => format!("Could not start CloakDoor on 127.0.0.1:{port}: {err}"),
    }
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
        let mut cfg = load_readonly_cloak_config(&data_dir, readonly_host_dir.as_deref());
        let (mut policy, mut policy_error) = load_policy_readonly(&data_dir, &cfg);
        let (persisted_paranoid, paranoid_err) = load_paranoid_state(&data_dir);
        if let Some(err) = paranoid_err {
            append_opt_err(&mut policy_error, err);
        }
        let configured_port = cfg.door_port.clamp(MIN_DOOR_PORT, MAX_DOOR_PORT);
        let configured_local_url = cfg.local_server_url.clone();
        cfg.door_port = configured_port;
        cfg.door_paused = initial_paused;
        cfg.offline_session_enforced = initial_offline;
        cfg.firewall_snapshot.block_secrets = policy.block_secrets;
        cfg.firewall_snapshot.mask_entities = policy.mask_entities;
        cfg.neural_pii = policy.neural_pii_enabled;
        if let Some(token_tor) = policy.token_tor {
            cfg.firewall_snapshot.token_tor = token_tor;
        }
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
            rt.resolve_live_tor_addr()
        }));
        if !fixture_mode && !has_external_readonly_host {
            composite_builder = composite_builder
                .with_tempo_deposit_path(Some(data_dir.join("tempo-deposit.json")));
        }
        let composite = Arc::new(composite_builder);
        if !fixture_mode && !has_external_readonly_host {
            let guard_read_dir = data_dir.clone();
            let guard_write_dir = data_dir.clone();
            composite.set_surplus_guard_hooks(
                Arc::new(move || {
                    crate::domains::workspace_agent::runtime::read_surplus_payment_guard(
                        &guard_read_dir,
                    )
                }),
                Arc::new(move |guard| {
                    crate::domains::workspace_agent::runtime::persist_surplus_payment_guard(
                        &guard_write_dir,
                        guard,
                        None,
                    )
                }),
            );
        }
        let requests_handled = Arc::new(AtomicU64::new(0));
        let upstream = Arc::new(CountingDoorUpstream {
            inner: Arc::clone(&composite),
            requests_handled: Arc::clone(&requests_handled),
        });
        let apps_path = data_dir.join("connected-apps.json");
        let spend_ledger = if fixture_mode || has_external_readonly_host {
            SpendLedger::in_memory()
        } else {
            SpendLedger::start_desktop(&data_dir, 200)
        };
        let mut door_state = DoorState::new(cfg, spend_ledger, upstream).with_apps_path(apps_path);
        if policy.cloud_suspended {
            door_state.set_connected_app_route(DoorRoute::Local);
        }
        if !fixture_mode && !has_external_readonly_host {
            door_state = door_state.with_boundless(Arc::clone(&composite));
        }
        let (cover_nudge_tx, _) = watch::channel(0u64);
        let (zkapi_nudge_tx, _) = watch::channel(0u64);
        let (rewriter_stop_tx, _) = watch::channel(0u64);

        #[cfg(unix)]
        let tor_manager = Arc::new(TorManager::new(&data_dir).with_unix_socket_dir(&data_dir));
        #[cfg(not(unix))]
        let tor_manager = Arc::new(TorManager::new(&data_dir));
        let context_backend = Arc::new(DesktopContextBackend::new(
            &data_dir,
            door_state.clone(),
            Arc::clone(&tor_manager),
            inner_weak.clone(),
            fixture_mode || has_external_readonly_host,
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
            state: Mutex::new(MutableDoorState {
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
            paranoid_status_cache: Mutex::new(None),
        });
        *lock_unpoison(&composite_tor_holder) = Arc::downgrade(&rt);
        rt.sync_guest_transports();
        rt.install_reworder();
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

    fn install_reworder(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let reworder: Reworder = Arc::new(move |texts: Vec<String>| {
            let weak = weak.clone();
            Box::pin(async move {
                let rt = weak
                    .upgrade()
                    .ok_or_else(|| DoorFailure::from(RewriteStop::Stopped))?;
                rt.reword_texts_for_door(texts).await
            })
        });
        self.door_state.set_reworder(reworder);
    }

    fn rewriter_suspended(&self) -> bool {
        let st = lock_unpoison(&self.state);
        self.closed.load(Ordering::Acquire) || st.offline || st.suspended_by_lock || st.paused
    }

    async fn reword_texts_for_door(&self, texts: Vec<String>) -> Result<Vec<String>, DoorFailure> {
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
        let rewriter_err = |code, message| {
            let mut err = DoorFailure::from(RewriteStop::Stopped);
            err.code = code;
            err.message = message;
            err
        };
        if !probe.model_installed {
            return Err(rewriter_err(
                "rewording_model_missing",
                format!(
                    "Prompt rewriting is on, but {} is not installed yet, so nothing was sent. \
                     Download it in Local Models, then try again.",
                    probe.model_label
                ),
            ));
        }
        if !probe.binary_available {
            return Err(rewriter_err(
                "rewording_worker_missing",
                "Prompt rewriting is on, but llama-server is not available on this device, so nothing was sent.".into(),
            ));
        }
        let chars = rewrite::characters(&texts);
        let deadline = rewrite::deadline(chars);
        let outcome = tokio::select! {
            biased;
            _ = stop_rx.changed() => Err(RewriteStop::Stopped),
            res = rewrite::reword(&texts, self.ensure_rewriter_worker(deadline), deadline, std::future::pending()) => res,
        };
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
        }
        outcome.map_err(DoorFailure::from)
    }

    async fn ensure_rewriter_worker(&self, startup: Duration) -> Option<String> {
        let _guard = self.rewriter_start_lock.lock().await;
        if self.rewriter_suspended() {
            return None;
        }
        if let Some(base) = self.rewriter_worker.base_url() {
            return Some(base);
        }
        let pin = rewording_model().ok()?;
        let data_dir = self.data_dir.clone();
        let ro_dir = self.readonly_host_dir.clone();
        let spec = pin.clone();
        let (models_dir, weights, worker_bin) = tokio::task::spawn_blocking(move || {
            let worker_bin = locate_llama_server()?;
            for dir in config_dirs(&data_dir, ro_dir.as_deref()) {
                let mdir = default_models_dir(dir);
                if let Ok(w) = verify_rewording_model(&mdir, &spec) {
                    return Some((mdir, w, worker_bin));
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
        self.rewriter_worker.start(cfg).await.ok()?.base_url
    }

    fn stop_rewriter_worker(&self) {
        self.rewriter_stop_tx
            .send_modify(|n| *n = n.wrapping_add(1));
        let _ = self.rewriter_worker.stop();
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
                if !rt.closed.load(Ordering::Acquire) {
                    let fresh = probe_rewriter(&rt.data_dir, rt.readonly_host_dir.as_deref());
                    if !rt.closed.load(Ordering::Acquire) {
                        if rt.rewriter_probe_gen.load(Ordering::Acquire) != probe_gen {
                            superseded = true;
                        } else {
                            let mut slot = lock_unpoison(&rt.rewriter_probe);
                            changed = slot.as_ref().is_none_or(|p| {
                                p.model_installed != fresh.model_installed
                                    || p.binary_available != fresh.binary_available
                                    || p.model_label != fresh.model_label
                            });
                            *slot = Some(fresh);
                        }
                    }
                }
            }
            if superseded && !rt.closed.load(Ordering::Acquire) {
                rt.trigger_rewriter_probe_async();
            } else if changed && !rt.closed.load(Ordering::Acquire) {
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

    fn cached_tor_reachable(&self, st: &MutableDoorState) -> bool {
        let Some(generation) = self.live_tor_generation(st) else {
            return false;
        };
        lock_unpoison(&self.tor_probe).as_ref().is_some_and(|c| {
            c.generation == generation && c.checked_at.elapsed() < TOR_PROBE_TTL && c.reachable
        })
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
            let cache = lock_unpoison(&self.tor_probe);
            if let Some(entry) = cache.as_ref()
                && entry.generation == generation
            {
                if entry.checked_at.elapsed() < TOR_PROBE_TTL {
                    return entry.reachable;
                }
                entry.reachable
            } else {
                false
            }
        };
        if !self.tor_probe_inflight.swap(true, Ordering::AcqRel) {
            let rt = Arc::clone(self);
            self.runtime_handle.spawn_blocking(move || {
                let changed = {
                    let _reset = crate::service::AtomicFlagResetGuard(&rt.tor_probe_inflight);
                    let current = rt.live_tor_generation(&lock_unpoison(&rt.state));
                    if current == Some(generation) {
                        let raw = rt.discover_tor_proxy();
                        let reachable = raw.as_deref().is_some_and(probe_tor_raw_reachable_sync);
                        rt.record_tor_probe(generation, reachable) == Some(true)
                    } else {
                        false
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

    fn resolve_live_tor_addr(&self) -> Option<SocketAddr> {
        let generation = self.live_tor_generation(&lock_unpoison(&self.state))?;
        let raw = self.discover_tor_proxy()?;
        self.resolve_tor_addr(generation, &raw)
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
                let found = discover_live_tor_proxy(
                    &self.data_dir,
                    self.readonly_host_dir.as_deref(),
                    true,
                )?;
                #[cfg(unix)]
                if default_tor_unix_socket_path(&self.data_dir).to_str() == Some(found.as_str())
                    && UnixStream::connect(&found).is_err()
                {
                    return None;
                }
                Some(found)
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

    fn has_external_tor_proxy(&self) -> bool {
        let Some(found) =
            discover_live_tor_proxy(&self.data_dir, self.readonly_host_dir.as_deref(), true)
        else {
            return false;
        };
        #[cfg(unix)]
        if default_tor_unix_socket_path(&self.data_dir).to_str() == Some(found.as_str()) {
            // Ignore our own possibly stale socket file when our TorManager is stopped/failed.
            return UnixStream::connect(&found).is_ok();
        }
        #[cfg(not(unix))]
        let _ = found;
        true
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
            || self.has_external_tor_proxy()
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
                let mgr = Arc::clone(&rt.tor_manager);
                let rt_chk = Arc::clone(&rt);
                let ok = tokio::task::spawn_blocking(move || {
                    mgr.start(|_| {
                        if rt_chk.tor_gen.load(Ordering::Acquire) == my_gen
                            && rt_chk.should_run_managed_tor()
                        {
                            Ok(())
                        } else {
                            Err((Reason::TorUnavailable, "Tor start superseded".into()))
                        }
                    })
                })
                .await
                .ok()
                .is_some_and(|r| r.is_ok());
                if !rt.should_run_managed_tor() || rt.tor_gen.load(Ordering::Acquire) != my_gen {
                    if ok {
                        let mgr = Arc::clone(&rt.tor_manager);
                        let _ = tokio::task::spawn_blocking(move || mgr.stop()).await;
                    }
                    false
                } else {
                    ok
                }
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
            let tor_ready = self.cached_tor_reachable(&st);
            let updated = self.door_state.update_config(|c| {
                c.door_port = st.configured_port;
                c.door_paused = st.paused;
                c.offline_session_enforced = st.offline;
                c.firewall_snapshot.block_secrets = st.policy.block_secrets;
                c.firewall_snapshot.mask_entities = st.policy.mask_entities;
                c.neural_pii = st.policy.neural_pii_enabled;
                if let Some(token_tor) = st.policy.token_tor {
                    c.firewall_snapshot.token_tor = token_tor;
                }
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

    fn reconcile_server(self: &Arc<Self>, force_restart: bool) {
        match Handle::try_current() {
            Err(_) => self.run_server_reconcile_sync(force_restart),
            Ok(cur) if cur.id() == self.runtime_handle.id() => {
                if cur.runtime_flavor() == RuntimeFlavor::MultiThread {
                    tokio::task::block_in_place(|| self.run_server_reconcile_sync(force_restart));
                } else {
                    let rt = Arc::clone(self);
                    let _ = std::thread::Builder::new()
                        .name("cloak-door-reconcile".into())
                        .spawn(move || {
                            rt.run_server_reconcile_sync(force_restart);
                            rt.notify_ui();
                        });
                }
            }
            Ok(_) => {
                // External Tokio runtime: wait on a plain OS thread driving `self.runtime_handle`
                // so callers synchronously observe the post-bind/post-stop snapshot without
                // nesting `block_on` on the caller's runtime.
                let rt = Arc::clone(self);
                let _ = std::thread::Builder::new()
                    .name("cloak-door-reconcile".into())
                    .spawn(move || rt.run_server_reconcile_sync(force_restart))
                    .and_then(|h| h.join().map_err(|_| io::Error::other("reconcile panic")));
            }
        }
    }

    async fn reconcile_server_locked_async(&self, force_restart: bool) {
        let (target_gen, want_running, target_port, prev_server, already_bound_same) = {
            let mut st = lock_unpoison(&self.state);
            let target_gen = self.server_gen.load(Ordering::SeqCst);
            let want_running = !self.closed.load(Ordering::Acquire) && st.can_run();
            let target_port = st.configured_port;
            let already_bound_same = !force_restart
                && st
                    .server
                    .as_ref()
                    .is_some_and(|srv| srv.port() == target_port);
            let prev_server = if !want_running || !already_bound_same {
                st.take_server()
            } else {
                None
            };
            (
                target_gen,
                want_running,
                target_port,
                prev_server,
                already_bound_same,
            )
        };

        if let Some(prev) = prev_server {
            shutdown_server(prev).await;
        }

        if !want_running
            || already_bound_same
            || !(MIN_DOOR_PORT..=MAX_DOOR_PORT).contains(&target_port)
        {
            let mut st = lock_unpoison(&self.state);
            if self.server_gen.load(Ordering::SeqCst) == target_gen {
                if !want_running {
                    st.running = false;
                    st.bound_port = None;
                    if !st.can_run() {
                        st.bind_error = None;
                    }
                } else if already_bound_same {
                    st.running = true;
                    st.bound_port = Some(target_port);
                    st.bind_error = None;
                } else {
                    st.running = false;
                    st.bound_port = None;
                    st.bind_error = Some(invalid_port_message());
                }
            }
            return;
        }

        let bind_res = DoorServer::bind(self.door_state.clone(), target_port).await;
        match bind_res {
            Ok(server) => {
                let bound = server.port();
                let stale_server = {
                    let mut st = lock_unpoison(&self.state);
                    let still_current = self.server_gen.load(Ordering::SeqCst) == target_gen
                        && !self.closed.load(Ordering::Acquire)
                        && st.can_run()
                        && st.configured_port == target_port;
                    if still_current {
                        st.running = true;
                        st.bound_port = Some(bound);
                        st.bind_error = None;
                        st.server.replace(server)
                    } else {
                        Some(server)
                    }
                };
                if let Some(old) = stale_server {
                    shutdown_server(old).await;
                }
            }
            Err(err) => {
                let msg = format_bind_error(target_port, &err);
                let mut st = lock_unpoison(&self.state);
                if self.server_gen.load(Ordering::SeqCst) == target_gen {
                    st.running = false;
                    st.bound_port = None;
                    st.bind_error = Some(msg);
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
        let prev = lock_unpoison(&self.state).take_server();
        if let Some(srv) = prev {
            match Handle::try_current() {
                Err(_) => self.runtime_handle.block_on(shutdown_server(srv)),
                Ok(cur)
                    if cur.id() == self.runtime_handle.id()
                        && cur.runtime_flavor() == RuntimeFlavor::MultiThread =>
                {
                    tokio::task::block_in_place(|| {
                        self.runtime_handle.block_on(shutdown_server(srv))
                    });
                }
                Ok(_) => {
                    let handle = self.runtime_handle.clone();
                    let _ = std::thread::Builder::new()
                        .name("cloak-door-shutdown".into())
                        .spawn(move || handle.block_on(shutdown_server(srv)))
                        .and_then(|h| h.join().map_err(|_| io::Error::other("shutdown panic")));
                }
            }
        }
    }

    fn build_snapshot(
        self: &Arc<Self>,
        local_model_ready: bool,
        installed_model_label: Option<String>,
    ) -> DoorGatewaySnapshot {
        let (
            enabled,
            paused,
            running,
            suspended,
            suspend_reason,
            bound_port,
            configured_port,
            policy,
            rewrite_mode,
            last_error,
            policy_error,
            offline,
            tor_generation,
            security_profile,
        ) = {
            let st = lock_unpoison(&self.state);
            (
                st.enabled,
                st.paused,
                st.running,
                st.suspended_by_lock,
                st.suspend_reason.clone(),
                st.bound_port,
                st.configured_port,
                st.policy.clone(),
                st.rewrite_mode,
                st.action_error.clone().or_else(|| st.bind_error.clone()),
                st.policy_error.clone(),
                st.offline,
                self.live_tor_generation(&st),
                st.security_profile,
            )
        };
        let cfg = self.door_state.config();
        let eff_profile = cfg.effective_security_profile();
        let paranoid_enabled = cfg.paranoid_mode_enabled;
        let saved_profile = cfg
            .paranoid_saved_posture
            .as_ref()
            .map(|p| p.security_profile);
        let tor_ready = self.probe_tor_snapshot(tor_generation);
        let ctrl = lock_unpoison(&self.cover_ctrl).clone();
        let effective_cover_state = if !tor_ready && ctrl.state == CoverLiveState::Active {
            CoverLiveState::PausedTorDown
        } else {
            ctrl.state
        };
        let cover_required = paranoid_enabled || eff_profile.enforces_tor_and_cover();
        let cover_effective_enabled = !offline
            && !paused
            && eff_profile.allows_any_cloud()
            && (cover_required || policy.cover_traffic);
        let (cover_status_label, cover_detail) = if offline {
            (
                "Paused · Offline",
                "No background cover traffic runs while Offline Session is enforced.",
            )
        } else if !eff_profile.allows_any_cloud() {
            (
                "Off · Local only",
                "Cover traffic stays off while Local only is active.",
            )
        } else if paused {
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
                CoverLiveState::Off if enabled => (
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
            profile_rewrite_mode(eff_profile, rewrite_mode)
        };
        let rewrite_enabled = effective_rewrite_mode != FirewallRewriteMode::Off;
        let (rewrite_status_label, rewrite_detail) = if !rewrite_enabled {
            (
                "Off".to_owned(),
                "Prompts are sent without local grammar-constrained rewording.".to_owned(),
            )
        } else if !rprobe.model_installed {
            (
                "Model missing".to_owned(),
                format!(
                    "{} ({}) is not installed yet. Cloud routes that require rewording will block until downloaded.",
                    rprobe.model_label,
                    rewrite_mode_label(effective_rewrite_mode),
                ),
            )
        } else if !rprobe.binary_available {
            (
                "Worker missing".to_owned(),
                format!(
                    "{} is installed, but llama-server was not found. Rewording-required routes will block.",
                    rprobe.model_label,
                ),
            )
        } else if worker_running {
            (
                format!("Active · {}", rewrite_mode_label(effective_rewrite_mode)),
                format!("{} worker is running on loopback.", rprobe.model_label),
            )
        } else {
            (
                format!("Ready · {}", rewrite_mode_label(effective_rewrite_mode)),
                format!(
                    "{} is installed on disk and verified on startup for outbound cloud prompts.",
                    rprobe.model_label
                ),
            )
        };

        let platform = PlatformKind::current();
        let zkapi_ready = zkapi_supported_on_platform(platform)
            && self.zkapi_client_attached.load(Ordering::Acquire);
        let paranoid_input = ParanoidReadinessInput {
            paranoid_enabled,
            security_profile: eff_profile,
            offline_session_enforced: offline,
            platform,
            local_model_ready,
            installed_model_label,
            host_ram_gb: cached_host_ram_gib(),
            remote_route: if eff_profile.allows_zkapi() {
                DoorRoute::Zkapi
            } else {
                DoorRoute::Local
            },
            tor_ready,
            cover_required: cover_required || policy.cover_traffic,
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

        let cover_configured = policy.cover_traffic;

        DoorGatewaySnapshot {
            enabled,
            running,
            paused,
            pause_save_pending: paused && self.pause_save_pending.load(Ordering::Acquire),
            suspended,
            suspend_reason,
            bound_port,
            configured_port,
            active_policy: policy,
            last_error,
            policy_error,
            requests_handled,
            app_requests,
            generation: self.generation.load(Ordering::Acquire),
            security_profile,
            offline_session_enforced: offline,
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
        let (allowed, state) = if tor_resolved.is_none() {
            pages.clear();
            let mut ctrl = lock_unpoison(&rt.cover_ctrl);
            ctrl.on_tor_disconnected();
            (false, ctrl.state)
        } else {
            let mut ctrl = lock_unpoison(&rt.cover_ctrl);
            let allowed = ctrl.state != CoverLiveState::StoppedSessionEnded
                && ctrl.acquire_worker(COVER_WORKER_ID).is_ok()
                && !ctrl.is_cap_reached();
            (allowed, ctrl.state)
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
            res = nudge_rx.changed() => {
                if res.is_err() {
                    break;
                }
                continue;
            }
            entry = fetch_cover_page(tor_addr, &url) => entry,
        };
        if rt.cover_gen.load(Ordering::SeqCst) != my_gen || !rt.want_cover_worker() {
            break;
        }
        let unreachable = entry.error.as_deref() == Some("unreachable");
        let next_st = {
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
        last_state = next_st;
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
    pub(crate) fn door_spend_sink(&self) -> Option<DoorState> {
        self.lock_inner()
            .door_gateway
            .get()
            .map(|rt| rt.door_state.clone())
    }

    pub(crate) fn door_context_backend(
        &self,
    ) -> Option<Arc<crate::domains::context_backend::DesktopContextBackend>> {
        self.lock_inner()
            .door_gateway
            .get()
            .map(|rt| Arc::clone(&rt.context_backend))
    }

    pub(crate) fn door_surplus_gate(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.lock_inner()
            .door_gateway
            .get()
            .map(|rt| Arc::clone(&rt.surplus_gate))
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())))
    }

    pub(crate) fn door_tempo_gate(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.lock_inner()
            .door_gateway
            .get()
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
                g.db_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from(".")),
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
        self.lock_inner()
            .door_gateway
            .get()
            .map(|rt| CloudRouteSettings::from_config(&rt.door_state.config()))
            .unwrap_or_default()
    }

    pub fn sync_pearl_profile(
        &self,
        residency: PearlResidency,
        custom_base_url: Option<String>,
        via_tor: bool,
    ) {
        let rt = self.lock_inner().door_gateway.get();
        if let Some(rt) = rt {
            let cfg = rt.door_state.update_config(|cfg| {
                cfg.pearl_residency = residency;
                cfg.pearl_custom_base_url = custom_base_url;
                cfg.pearl_tor = via_tor;
            });
            rt.composite.sync_from_config(&cfg);
        }
    }

    pub fn set_fireworks_residency(&self, residency: FireworksResidency) -> Result<(), String> {
        let path = self.data_dir().join("fireworks_state.json");
        with_locked_gateway_file(&path, "fireworks_state.json", || {
            let mut bytes = serde_json::to_vec_pretty(&json!({ "residency": residency }))
                .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
            bytes.push(b'\n');
            write_owner_only_atomically(&path, &bytes)
        })
        .map_err(|e| format!("Could not save Fireworks residency: {e}"))?;
        if let Some(rt) = self.lock_inner().door_gateway.get() {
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

    pub fn unload_local_models(&self) -> bool {
        let rt = self.door_rt();
        let model = Arc::clone(&self.lock_inner().workspace_agent.managed_llama);
        let loaded = model.status().running || rt.rewriter_worker.status().running;
        rt.stop_rewriter_worker();
        model.stop();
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
        rows.sort_by_key(|row| match row {
            ConnectedActivity::Request(event) => Reverse(event.timestamp),
            ConnectedActivity::Permission(event) => Reverse(event.timestamp),
        });
        let mut seen = std::collections::HashSet::new();
        rows.retain(|row| match row {
            ConnectedActivity::Request(event) => seen.insert(("door", event.id)),
            ConnectedActivity::Permission(event) => seen.insert(("permission", event.id)),
        });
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
        let rt = {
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
            g.door_gateway.get().expect("door gateway initialized")
        };
        let cfg = rt.door_state.config();
        let active_cooldowns = rt.door_state.provider_cooldowns();
        let mut events = rt.door_state.list_routing_events();
        let (
            mut total_answered,
            mut total_blocked,
            mut total_fallback_hops,
            mut total_masked_details,
            mut total_restored_details,
        ) = (0usize, 0usize, 0usize, 0usize, 0usize);
        for ev in &mut events {
            ev.app_name = cloak_core::redact_diagnostic_text(&ev.app_name);
            ev.summary = cloak_core::redact_diagnostic_text(&ev.summary);
            if let Some(ref mut reason) = ev.fallback_reason {
                *reason = cloak_core::redact_diagnostic_text(reason);
            }
            for skipped in &mut ev.skipped_alternatives {
                skipped.reason = cloak_core::redact_diagnostic_text(&skipped.reason);
            }
            match ev.outcome {
                DoorRoutingOutcome::Answered => total_answered += 1,
                DoorRoutingOutcome::Blocked => total_blocked += 1,
                DoorRoutingOutcome::Cancelled | DoorRoutingOutcome::Error => {}
            }
            if ev.selected_route != ev.requested_route {
                total_fallback_hops += 1;
            }
            total_masked_details = total_masked_details.saturating_add(ev.masked_count);
            total_restored_details = total_restored_details.saturating_add(ev.restored_count);
        }
        let blocked_events = events
            .iter()
            .filter(|ev| ev.outcome == DoorRoutingOutcome::Blocked)
            .cloned()
            .collect();
        let retained_count = events.len();
        let default_transport = cloak_door::effective_transport_for_route(&cfg, cfg.default_route);
        Ok(DoorRoutingMapSnapshot {
            events,
            blocked_events,
            active_cooldowns,
            default_route: cfg.default_route,
            default_provider: cfg.default_route.provider_name().into(),
            default_transport,
            security_profile: cfg.effective_security_profile(),
            offline_session_enforced: cfg.offline_session_enforced,
            door_paused: cfg.door_paused,
            smart_auto_failover: cfg.smart_auto_failover,
            retained_count,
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
            if rt.closed.load(Ordering::Acquire) {
                return None;
            }
            let mut st = lock_unpoison(&rt.state);
            st.configured_port = safe_port;
            if !rt.paranoid_enabled_atomic.load(Ordering::Acquire) {
                st.rewrite_mode = mode_to_sync;
            }
            if rt.generation.load(Ordering::SeqCst) == start_gen {
                st.paused = paused;
                st.offline = offline;
                st.suspended_by_lock = locked;
                st.suspend_reason = locked.then(|| {
                    "CloakDoor is suspended while the session is locked. Unlock to start."
                        .to_owned()
                });
            }
            st.enabled = true;
            rt.generation.fetch_add(1, Ordering::SeqCst);
            rt.server_gen.fetch_add(1, Ordering::SeqCst);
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
        let mut st = lock_unpoison(&rt.state);
        st.policy_error = Some(error.clone());
        st.action_error = Some(error);
        drop(st);
        rt.notify_ui();
        self.door_gateway_snapshot()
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
            && !cfg.restart
            && cfg.port.is_none()
            && cfg.block_secrets.is_none()
            && cfg.mask_entities.is_none()
            && cfg.neural_pii_enabled.is_none()
            && cfg.cover_traffic.is_none()
            && cfg.rewrite_enabled.is_none()
            && cfg.rewrite_mode.is_none()
            && cfg.spend_guard_enabled.is_none()
            && cfg.daily_cap_micro_usd.is_none();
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
            if token_tor.is_some()
                && (rt.is_readonly_or_closed() || door_cfg.offline_session_enforced)
            {
                return self
                    .door_action_error(&rt, "Cloud routing is unavailable in this session.");
            }
            if eff_profile.enforces_tor_and_cover() && token_tor == Some(false) {
                return self.door_action_error(&rt, "Anonymous cloud requires Tor.");
            }
            if eff_profile.enforces_tor_and_cover() && cfg.cover_traffic == Some(false) {
                return self
                    .door_action_error(&rt, "Cover traffic stays on under Anonymous cloud (Tor).");
            }
            if eff_profile.enforces_prompt_rewriting()
                && matches!(desired_rewrite_mode, Some(FirewallRewriteMode::Off))
            {
                return self.door_action_error(
                    &rt,
                    "Prompt rewriting stays on under Anonymous cloud (Tor).",
                );
            }
            if !policy_patch.is_empty() {
                let _io = lock_unpoison(&rt.policy_io_lock);
                if let Err(err) = rt.save_policy_patch(policy_patch) {
                    return self.door_policy_error(&rt, err);
                }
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
            let paused_changed = cfg.paused.filter(|&paused| paused != st.paused);
            let need_server_reconcile = cfg.restart
                || cfg.enabled.is_some_and(|enabled| enabled != st.enabled)
                || (st.bind_error.is_some()
                    && (cfg.enabled == Some(true) || cfg.paused == Some(false)))
                || cfg
                    .port
                    .is_some_and(|port| port != st.configured_port || !st.running);
            st.enabled = cfg.enabled.unwrap_or(st.enabled);
            st.configured_port = cfg.port.unwrap_or(st.configured_port);
            st.rewrite_mode = desired_rewrite_mode.unwrap_or(st.rewrite_mode);
            if cfg.port.is_some() || cfg.restart {
                st.bind_error = None;
            }
            rt.generation.fetch_add(1, Ordering::SeqCst);
            if need_server_reconcile {
                rt.server_gen.fetch_add(1, Ordering::SeqCst);
            }
            (paused_changed, need_server_reconcile)
        };

        // Lifecycle owns the pause flag, pending prompts, sessions and listener.
        // Never hold a gateway lock while dispatching a lifecycle event.
        if let Some(paused) = paused_changed {
            if self
                .handle_lifecycle_event(LifecycleEvent::DoorPaused(paused))
                .is_err()
            {
                if !paused {
                    return self.door_action_error(&rt, "Apps remain paused. Try Resume again.");
                }
                if !rt.pause_save_pending.load(Ordering::Acquire) {
                    return self.door_action_error(&rt, "Could not pause apps. Try again.");
                }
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

    fn finish_route_config_change(&self, rt: &Arc<DoorGatewayRuntime>) -> DoorGatewaySnapshot {
        rt.refresh_probes();
        rt.sync_door_config_and_readiness();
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
            self.finish_route_config_change(&rt);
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
        let rt = {
            let g = self.lock_inner();
            if g.meta.locked {
                return;
            }
            let Some(rt) = g.door_gateway.get() else {
                return;
            };
            rt
        };
        if rt.closed.load(Ordering::Acquire) {
            return;
        }
        let _reload_guard = lock_unpoison(&rt.cred_reload_lock);
        if rt.closed.load(Ordering::Acquire) {
            return;
        }
        let fresh = open_credentials_non_mutating(&rt.data_dir, rt.fixture_mode);
        *lock_unpoison(&rt.credentials) = fresh;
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
        if rt.closed.load(Ordering::Acquire) {
            return self.door_action_error(&rt, GATEWAY_CLOSED);
        }
        let _paranoid_guard = lock_unpoison(&rt.paranoid_op_lock);
        if rt.closed.load(Ordering::Acquire) {
            return self.door_action_error(&rt, GATEWAY_CLOSED);
        }
        let already = rt.paranoid_enabled_atomic.load(Ordering::Acquire);
        let (session_locked, mut cur_profile) = {
            let g = self.lock_inner();
            (g.meta.locked, wire_to_profile(&g.meta.security_profile))
        };
        if already == enabled {
            if !session_locked {
                rt.refresh_probes();
                rt.sync_door_config_and_readiness();
            }
            return self.door_gateway_snapshot();
        }
        if session_locked {
            let message = if enabled {
                UNLOCK_TO_ENABLE
            } else {
                "Unlock Cloak before turning off Paranoid Mode."
            };
            return self.door_action_error(&rt, message);
        }
        let (prev_cover, prev_rewrite_mode, prev_rewrite_enabled) = {
            let st = lock_unpoison(&rt.state);
            (
                st.policy.cover_traffic,
                st.rewrite_mode,
                st.policy.rewrite_enabled,
            )
        };

        if enabled {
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
            let result = {
                let _io = lock_unpoison(&rt.policy_io_lock);
                persist_paranoid_state(&rt.data_dir, &persisted)
            };
            if let Err(err) = result {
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
                {
                    let _io = lock_unpoison(&rt.policy_io_lock);
                    if let Err(cleanup_error) = persist_paranoid_off(&rt.data_dir) {
                        lock_unpoison(&rt.state).policy_error = Some(cleanup_error);
                    }
                }
                rt.notify_ui();
                return self.door_gateway_snapshot();
            }
            self.external_mcp_teardown_all();
            {
                let _io = lock_unpoison(&rt.policy_io_lock);
                if let Err(err) = rt.save_policy_patch(PolicyFieldPatch::privacy(true, true)) {
                    lock_unpoison(&rt.state).policy_error = Some(err);
                }
            }
        } else {
            let saved_profile = rt
                .door_state
                .config()
                .paranoid_saved_posture
                .as_ref()
                .map_or(SecurityProfile::LocalOnly, |p| p.security_profile);
            let saved = {
                let _io = lock_unpoison(&rt.policy_io_lock);
                persist_paranoid_off(&rt.data_dir)
            };
            if let Err(err) = saved {
                return self.door_action_error(&rt, err);
            }
            let restored_cfg = rt.door_state.update_config(|c| {
                c.set_paranoid_mode(false);
            });
            let restored_cover = restored_cfg.firewall_snapshot.cover;
            let restored_mode = restored_cfg.firewall_snapshot.rewrite_mode;
            let restored_rewrite_enabled = restored_mode != FirewallRewriteMode::Off;
            let restored_history = {
                let mut st = lock_unpoison(&rt.state);
                st.set_posture(
                    saved_profile,
                    restored_mode,
                    restored_cover,
                    restored_rewrite_enabled,
                );
                st.action_error = None;
                rt.generation.fetch_add(1, Ordering::SeqCst);
                st.saved_save_history.take()
            };
            {
                let _io = lock_unpoison(&rt.policy_io_lock);
                let patch = PolicyFieldPatch::privacy(restored_cover, restored_rewrite_enabled);
                let error = rt.save_policy_patch(patch).err();
                lock_unpoison(&rt.state).policy_error = error;
            }
            self.switch_chat_history(&rt, false, restored_history);
            if cur_profile != saved_profile
                && let Err(err) = self
                    .handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(saved_profile))
            {
                lock_unpoison(&rt.state).action_error = Some(err.to_string());
            }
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
                let status = &snap.paranoid.status;
                status
                    .missing_prerequisite
                    .clone()
                    .unwrap_or_else(|| status.live_readiness.clone())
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
        match action {
            DoorLifecycleAction::HardSuspend(reason) => {
                rt.hard_suspended_atomic.store(true, Ordering::Release);
                {
                    let mut st = lock_unpoison(&rt.state);
                    st.suspended_by_lock = true;
                    st.suspend_reason = st.enabled.then(|| reason.to_owned());
                    st.bind_error = None;
                    rt.bump_server_gens();
                }
                rt.neural_pii.invalidate();
                rt.context_backend.cancel_pending_prompt();
                rt.suspend_listener(true);
            }
            DoorLifecycleAction::DoorPaused(paused) => {
                {
                    let mut st = lock_unpoison(&rt.state);
                    st.paused = paused;
                    st.action_error = None;
                    rt.bump_server_gens();
                }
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
                    rt.stop_rewriter_worker();
                    rt.neural_pii.invalidate();
                }
                rt.sync_door_config_and_readiness();
                rt.reconcile_cover_worker(false);
            }
            DoorLifecycleAction::OfflineChanged(offline) => {
                {
                    let mut st = lock_unpoison(&rt.state);
                    st.offline = offline;
                    rt.bump_server_gens();
                }
                if offline {
                    rt.neural_pii.invalidate();
                    rt.context_backend.cancel_pending_prompt();
                    rt.suspend_listener(true);
                } else {
                    rt.refresh_probes();
                    rt.resume_listener();
                }
            }
            DoorLifecycleAction::TorChanged(available) => {
                lock_unpoison(&rt.state).tor_available_flag = available;
                if !available {
                    rt.stop_managed_tor_async();
                } else {
                    rt.refresh_probes();
                    rt.ensure_managed_tor_async();
                }
                rt.sync_door_config_and_readiness();
                rt.cover_nudge_tx.send_modify(|n| *n = n.wrapping_add(1));
                rt.reconcile_cover_worker(false);
            }
            DoorLifecycleAction::Unlocked => {
                rt.hard_suspended_atomic.store(false, Ordering::Release);
                let should_resume = {
                    let mut st = lock_unpoison(&rt.state);
                    let was_suspended = st.suspended_by_lock;
                    st.suspended_by_lock = false;
                    st.suspend_reason = None;
                    if was_suspended {
                        st.action_error = None;
                        rt.bump_server_gens();
                    }
                    was_suspended && st.can_run()
                };
                if should_resume {
                    rt.refresh_probes();
                    rt.resume_listener();
                }
            }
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
