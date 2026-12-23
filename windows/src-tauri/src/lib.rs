// Shared crate-level macros for IPC DTOs and Tauri v2 commands (in scope for all submodules).
#[allow(unused_macros)]
macro_rules! camel_struct {
    (@emit [$($d:path),+] $(#[$m:meta])* $v:vis struct $n:ident { $($(#[$fm:meta])* $fv:vis $f:ident : $t:ty),* $(,)? }) => {
        #[derive($($d),+)] #[serde(rename_all = "camelCase")] $(#[$m])* $v struct $n { $($(#[$fm])* $fv $f: $t,)* }
    };
    (@f $($r:tt)*) => { camel_struct!(@emit [Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize] $($r)*); };
    (@plain $($r:tt)*) => { camel_struct!(@emit [Debug, Clone, serde::Serialize, serde::Deserialize] $($r)*); };
    (@ser $($r:tt)*) => { camel_struct!(@emit [Debug, Clone, serde::Serialize] $($r)*); };
    (@ser_eq $($r:tt)*) => { camel_struct!(@emit [Debug, Clone, PartialEq, Eq, serde::Serialize] $($r)*); };
    (@de $($r:tt)*) => { camel_struct!(@emit [Debug, Clone, serde::Deserialize] $($r)*); };
    (@default $($r:tt)*) => { camel_struct!(@emit [Debug, Clone, Default, serde::Serialize, serde::Deserialize] $($r)*); };
    ($($r:tt)*) => { camel_struct!(@emit [Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize] $($r)*); };
}
#[allow(unused_macros)]
macro_rules! camel_enum {
    ($(#[$m:meta])* $v:vis enum $n:ident { $($body:tt)* }) => { #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)] #[serde(rename_all = "camelCase")] $(#[$m])* $v enum $n { $($body)* } };
    (tagged $tag:literal $(#[$m:meta])* $v:vis enum $n:ident { $($body:tt)* }) => { #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)] #[serde(tag = $tag, rename_all = "camelCase", rename_all_fields = "camelCase")] $(#[$m])* $v enum $n { $($body)* } };
    (tagged_copy $tag:literal $(#[$m:meta])* $v:vis enum $n:ident { $($body:tt)* }) => { #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)] #[serde(tag = $tag, rename_all = "camelCase", rename_all_fields = "camelCase")] $(#[$m])* $v enum $n { $($body)* } };
}
#[allow(unused_macros)]
macro_rules! blocking_rt_cmd {
    ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> Result<$ret:ty, $err:ty>, |$rt:ident| $body:expr) => {
        #[tauri::command] $v async fn $fn_name($($arg: $ty,)* runtime: tauri::State<'_, std::sync::Arc<crate::CloakRuntime>>) -> std::result::Result<$ret, $err> {
            let $rt = std::sync::Arc::clone(&runtime); tokio::task::spawn_blocking(move || $body).await.map_err(|_| "Cloak was interrupted. Try again.".to_string())?
        }
    };
    ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty, |$rt:ident| $body:expr) => {
        #[allow(clippy::too_many_arguments)]
        #[tauri::command] $v async fn $fn_name($($arg: $ty,)* runtime: tauri::State<'_, std::sync::Arc<crate::CloakRuntime>>) -> std::result::Result<$ret, crate::AppError> {
            let $rt = std::sync::Arc::clone(&runtime); tokio::task::spawn_blocking(move || $body).await?
        }
    };
}
#[allow(unused_macros)]
macro_rules! tauri_rt_cmd {
    ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> Result<$ret:ty, $err:ty>, |$rt:ident| $body:expr) => {
        #[tauri::command] $v async fn $fn_name($($arg: $ty,)* runtime: tauri::State<'_, std::sync::Arc<crate::CloakRuntime>>) -> std::result::Result<$ret, $err> { let $rt = &*runtime; $body }
    };
    ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty, |$rt:ident| $body:expr) => {
        #[allow(clippy::too_many_arguments)]
        #[tauri::command] $v async fn $fn_name($($arg: $ty,)* runtime: tauri::State<'_, std::sync::Arc<crate::CloakRuntime>>) -> std::result::Result<$ret, crate::AppError> { let $rt = &*runtime; $body }
    };
}
#[allow(unused_macros)]
macro_rules! tauri_emit_cmd {
    ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty, |$app:ident, $rt:ident| $body:expr) => {
        #[tauri::command] $v async fn $fn_name($($arg: $ty,)* $app: tauri::AppHandle, runtime: tauri::State<'_, std::sync::Arc<crate::CloakRuntime>>) -> Result<$ret, crate::AppError> {
            let $rt = &*runtime; let res: Result<$ret, crate::AppError> = { $body }; let out = res?; crate::emit_snapshot(&$app, $rt); Ok(out)
        }
    };
}
#[allow(unused_macros)]
macro_rules! tauri_sync_cmd { ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) $(-> $ret:ty)? => $body:expr) => { #[tauri::command] $v fn $fn_name($($arg: $ty),*) $(-> $ret)? { $body } }; }
#[allow(unused_macros)]
macro_rules! tauri_async_cmd { ($v:vis $fn_name:ident ($($arg:ident : $ty:ty),* $(,)?) $(-> $ret:ty)? => $body:expr) => { #[tauri::command] $v async fn $fn_name($($arg: $ty),*) $(-> $ret)? { $body } }; }
macro_rules! rt_cmds {
    (blocking $($n:ident ($($a:ident : $t:ty),*) -> $r:ty, |$rt:ident| $b:expr;)*) => { $(blocking_rt_cmd!($n($($a: $t),*) -> $r, |$rt| $b);)* };
    ($v:vis async $($n:ident ($($a:ident : $t:ty),*) -> $r:ty, |$rt:ident| $b:expr;)*) => { $(tauri_rt_cmd!($v $n($($a: $t),*) -> $r, |$rt| $b);)* };
    (emit $($n:ident ($($a:ident : $t:ty),*) -> $r:ty, |$app:ident, $rt:ident| $b:expr;)*) => { $(tauri_emit_cmd!($n($($a: $t),*) -> $r, |$app, $rt| $b);)* };
}

mod agent; mod agent_home_policy; mod agent_tasks; mod attachments; mod chat_history; mod clipboard_guard; pub mod contract;
mod control; mod cover_traffic; mod diagnostics; mod expiry_care; mod feedback; mod funds; mod opengradient;
mod library; mod local_memory; mod login_item; mod memory; mod near_traces; mod net_telemetry; mod secrets_broker;
mod offline_data; mod orbio; mod parity_070; mod pearl; mod phone_companion; mod pins; mod platform_io;
mod recipes; mod regents_account; mod rewording; mod session_log; mod shielded_hw;
mod shielded_phase3; mod shielded_wallet; mod supertonic; mod taskmarket_auth; mod trust_proofs;
mod wallet_vault; mod websites; mod workspace_agent; mod workspace_media; mod workspace_voice;
mod zcash_vault; mod zcash_wallet;

use std::{collections::{HashMap, HashSet}, fs, path::{Path, PathBuf}, sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use chrono::Utc;
use cloak_core::{
    AgentAutoWirer, ArcBridgeJournal, BAD_QUOTE_WORDS, BridgeAsset, BridgeExecutionKind, BridgeTransferJournal, BridgeTransferRecord,
    ChainBalanceInputs, ChainBalanceSummary, CloakConfig, CloudSpendSummary, ConnectedAppPolicy, ConnectedAppRecord, ContextMcpWireOutcome, CoverTrafficPolicy,
    CrossRailBridgePolicy, CrossRailBridgeViolation, DEFAULT_DOOR_PORT, DEFAULT_HUGGINGFACE_BASE_URL, DEFAULT_KV_CACHE_MAX_BYTES,
    EncryptedCredentialStore, EncryptedKvCache, EncryptedKvCacheStatus, HyperVGuestSupervisor, KvCacheKeyMode,
    LocalFolderRagIndex, LocalToolDetector, ModelError, ModelFileSpec, ModelMatrixStore, ModelUpdateInfo, PrimeModelProfile, PrivacyShield, PrivacyShieldError,
    PrivacyShieldPolicy, RagWatcher, RedactionMap, RelayBridgeQuote, ScrubEngine, SecretStore, SpendLedger, SpendPolicyPatch as CoreSpendPatch,
    StreamingUnscrubber, TargetShell, TorManager, UserModelOverride, UserModelOverridesReport, WalletKind, autofit_context_tokens, check_model_updates,
    default_models_dir, delete_model_files, delete_model_preserving_shared_sidecars, detect_host_machine_spec, detect_system_memory_gib, export_spend_receipts_csv,
    export_spend_receipts_json, find_curated_model, format_diem, format_micro_usd, generate_app_api_key, inspect_adapter_on_disk,
    inspect_model_on_disk, is_safe_model_id, is_valid_evm_address, is_valid_relay_request_id, load_curated_catalog, load_user_model_overrides,
    moe_offload_override_arg, parse_gguf_header_path, recommended_for_hardware, refresh_model_matrix_ota, resolve_machine_model_matrix,
    scan_all_installed_models, scan_installed_models, sha256_hex, storage, summarize_spend_receipts, verify_adapter, write_owner_only_atomically,
};
#[cfg(not(target_os = "linux"))] use cloak_core::HyperVGuestConfig;
use cloak_door::{
    CircleCctpAttestation, CloudRouteSettings, CompositeUpstreamAdapter, DEFAULT_NEAR_MODEL, DoorServer, DoorState, LocalLoopbackClient,
    LoopbackUpstreamAdapter, ManagedLlamaConfig, ManagedLlamaRuntime, NEAR_KEY_WORDS, NearRoute, NearSidecarClient, PHALA_KEY_WORDS, SenderSidecarClient,
    StreamedReply, Tokens, VENICE_KEY_WORDS, VENICE_WALLET_WORDS, ValidatedBridgeExecution, VeniceClient, VeniceCost, VeniceStopKind,
    ZkApiClient, discover_loopback_servers, fresh_64_hex_identity, is_loopback_url, locate_llama_server, locate_near_sidecar,
    locate_sender_sidecar, shutdown_near_helper, verify_door_connection,
};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, ipc::Channel,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;
use thiserror::Error;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::contract::{
    ActivityEntryDto, AppRulesDto, AppStateSnapshot, BridgeExecuteRequestDto, BridgeQuoteDto, BridgeQuoteRequestDto, BridgeTransferRecordDto,
    ChainBalanceSummaryDto, ChainWalletAddresses, ChatAttachment, ChatAttachmentKind, ChatHistoryMessage, ChatRole, ChatTurnFailure,
    ChatTurnRequest, ChatTurnResponse, ChatTurnReviewDto, CloudSpendExportResultDto, ConnectedAppDto, CreatedAppResponse, DetectedCodingTool, DetectedCodingToolStatusDto,
    DiscoveredLocalServerDto, DoorConnectionCheck, DoorRefusalDto, DoorRoute, DoorStateDto, FirewallLevel, FirewallPreset, FirewallRewriteMode,
    FirewallRulePatch, GgufCatalogSnapshotDto, GgufModelStatusDto, LocalModelsEnhancedDto, ManagedLlamaStatusDto, ModelDownloadProgressEvent,
    ModelStopDto, NearAttestationResultDto, NearSignatureDto, NeuralPiiStatusSnapshot, Phase3RuntimeStatusDto, PhalaCheckResultDto, ProjectProfileInputDto,
    ProviderCredentialsStatusDto, RagCitationDto, RagFolderDto, RagHitDto, RagIndexSize, ResponseEffort, ReviewMessageDto, ScrubPreviewResult,
    SecurityProfile, SentRequestDto, ShredKvCacheOutcomeDto, SmartPrivatePreset, SmartPrivateSuggestionDto, SpendPolicyDto, SpendPolicyPatch,
    SpendSnapshot, TripwireDecision, TripwirePromptEvent, TurnWording, UnfilteredAdapterDto, VaultExportResultDto, VaultImportResultDto,
    VaultInspectResultDto, VaultWalletDto, VeniceConnectionCheckDto, VenicePays, WireOutcome, normalize_bridge_status, parse_network_id,
    takes_response_effort,
};
use crate::control::{Control, Part};

const EVENT_STATE_CHANGED: &str = "cloak://state-changed";
pub(crate) const EVENT_APPS_CHANGED: &str = "cloak://apps-changed";
const EVENT_ACTIVITY_CHANGED: &str = "cloak://activity-changed";
const EVENT_TRIPWIRE_PROMPT: &str = "cloak://tripwire-prompt";
const EVENT_MODEL_DOWNLOAD_PROGRESS: &str = "cloak://model-download-progress";
const EVENT_CHAT_OUTGOING: &str = "cloak://chat-outgoing";
const EVENT_CHAT_COMPOSE: &str = "cloak://chat-compose";
const EVENT_CHAT_NEW: &str = "cloak://chat-new";
const EVENT_OPEN_SCREEN: &str = "cloak://open-screen";
const EVENT_TOR_CHANGED: &str = "cloak://tor-changed";
const EVENT_QUICKBAR_HIDDEN: &str = "cloak://quickbar-hidden";
const EVENT_COMMAND_WHEEL_OPENED: &str = "cloak://commandwheel-opened";
const EVENT_COMMAND_WHEEL_RELEASED: &str = "cloak://commandwheel-released";
const EVENT_COMMAND_WHEEL_HIDDEN: &str = "cloak://commandwheel-hidden";
const COMMAND_WHEEL_SHORTCUT: &str = "Alt+Shift+Space";
const COMMAND_WHEEL_FOCUS_GUARD: Duration = Duration::from_millis(220);
const TRAY_PANEL_REOPEN_DELAY: Duration = Duration::from_millis(300);
const MAX_UI_ACTIVITY_ENTRIES: usize = 100;
const MAX_RAG_CONTEXT_CHARS: usize = 4_000;
const MAX_CHAT_HISTORY_CHARS: usize = 24_000;
const MIN_DOOR_PORT: u16 = 1024;
const TRAY_ID: &str = "cloak-tray";
const SKILL_PILOT_URL: &str = "https://regents.sh/techtree/services/skills";
const LOCAL_ONLY_WORDS: &str = "Cloak only works with model servers on this PC. Pick another one.";
const START_CLOAK_WORDS: &str = "Start Cloak, then try again.";
const STAYED_LOCAL: &str = "Stayed on this PC";
const NEAR_TOR_WORDS: &str = "Start Cloak to route NEAR AI through Tor.";
const PHALA_TOR_WORDS: &str = "Start Cloak to route Phala through Tor.";
const REVIEW_CHANGED: &str = "The text, route, or context changed after preview. Review the updated request before sending.";
const NO_BACKUP_FILE: &str = "Choose a backup file.";
const PROJECT_GONE: &str = "That project is no longer saved.";
const APP_GONE: &str = "That app is no longer connected.";

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Cloak needs to restart. Quit Cloak, then open it again.")] StateLock,
    #[error("{0}")] InvalidInput(String), #[error("{0}")] NotFound(String), #[error("{0}")] SecurityProfileBlocked(String),
    #[error("{0}")] Storage(String), #[error("{0}")] AgentWire(String), #[error("{0}")] Rag(String),
    #[error("{0}")] Vault(String), #[error("{0}")] Bridge(String), #[error("{0}")] Model(String), #[error("{0}")] Runtime(String),
    #[error("Cloak couldn't open that window. Try again.")] Window,
}
impl From<tokio::task::JoinError> for AppError { fn from(_: tokio::task::JoinError) -> Self { Self::Runtime("Cloak was interrupted. Try again.".into()) } }
impl From<tauri::Error> for AppError { fn from(_: tauri::Error) -> Self { Self::Window } }
impl From<cloak_core::TaskmarketError> for AppError {
    fn from(e: cloak_core::TaskmarketError) -> Self {
        match e { cloak_core::TaskmarketError::NetworkGateBlocked(m) | cloak_core::TaskmarketError::TorRequired(m) => Self::SecurityProfileBlocked(m), cloak_core::TaskmarketError::InvalidState(m) => Self::InvalidInput(m), other => Self::Runtime(other.to_string()) }
    }
}
impl serde::Serialize for AppError { fn serialize<S: serde::ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(&self.to_string()) } }

pub(crate) fn lock_state<T>(m: &Mutex<T>) -> Result<MutexGuard<'_, T>, AppError> { m.lock().map_err(|_| AppError::StateLock) }
fn unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(PoisonError::into_inner) }
fn logged<E: std::fmt::Debug + std::fmt::Display>(part: &'static str, kind: fn(String) -> AppError) -> impl Fn(E) -> AppError {
    move |e| { session_log::note(part, format!("{e:?}")); kind(e.to_string()) }
}
fn note_failure(part: &'static str, f: &cloak_door::DoorFailure) {
    session_log::note(part, if f.detail.is_empty() { f.code.to_string() } else { format!("{}: {}", f.code, f.detail) });
}
fn noted<E: std::fmt::Debug>(part: &'static str, words: &'static str) -> impl Fn(E) -> String {
    move |e| { session_log::note(part, format!("{e:?}")); words.into() }
}

async fn near_client(service: DoorRoute) -> Result<NearSidecarClient, cloak_door::DoorFailure> {
    let (reason, detail) = match pins::checked(pins::NEAR, locate_near_sidecar()).await {
        Ok(h) => return Ok(NearSidecarClient::new(h)), Err(f) => f,
    };
    let (code, what) = if matches!(reason, cloak_core::control::Reason::PartChanged) { ("near_sidecar_changed", "has changed") } else { ("near_sidecar_missing", "is missing") };
    Err(cloak_door::DoorFailure::new(reqwest::StatusCode::SERVICE_UNAVAILABLE, code, format!("Cloak's {} helper {what}. {}", service.provider_name(), reason.remedy())).with_detail(detail))
}

const BRIDGE_QUOTE_TTL: Duration = Duration::from_secs(300);
const MAX_CHAT_IDENTITIES: usize = 256;
const MAX_QUEUED_WINDOW_EVENTS: usize = 8;

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 { return false; }
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return false; }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &raw mut code) != 0 && code == 259; // STILL_ACTIVE
        CloseHandle(h);
        ok
    }
    #[cfg(target_os = "linux")] {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()
            .and_then(|s| s.rsplit_once(')')?.1.split_whitespace().next().map(str::to_string))
            .is_some_and(|st| st != "Z" && st != "X")
    }
    #[cfg(all(unix, not(target_os = "linux")))] {
        i32::try_from(pid).is_ok_and(|p| unsafe { libc::kill(p, 0) == 0 || *libc::__error() == libc::EPERM })
    }
    #[cfg(not(any(windows, unix)))] { true }
}

type Helper = Arc<tokio::sync::Mutex<Option<(Arc<SenderSidecarClient>, Option<u32>)>>>;
async fn start_helper(helper: Helper, data_dir: PathBuf) -> Result<Arc<SenderSidecarClient>, cloak_door::DoorFailure> {
    let mut running = helper.lock().await;
    if let Some((started, pid)) = running.as_ref() {
        if pid.is_none_or(is_pid_alive) { return Ok(Arc::clone(started)); }
        *running = None;
    }
    let unavail = |w: String| cloak_door::DoorFailure::new(reqwest::StatusCode::SERVICE_UNAVAILABLE, "sender_sidecar_unavailable", w);
    let (started, pid) = async {
        let path = pins::checked(pins::SENDER, locate_sender_sidecar()).await.map_err(|(r, d)| unavail(r.to_string()).with_detail(d))?;
        tokio::task::spawn_blocking(move || {
            let me = std::process::id();
            let before: HashSet<u32> = memory::process_list().map(|ps| ps.into_iter().filter(|&(_, p)| p == me).map(|(c, _)| c).collect()).unwrap_or_default();
            let client = SenderSidecarClient::spawn(&path, &data_dir)?;
            let spawned_pid = memory::process_list().and_then(|ps| {
                let mut added: Vec<u32> = ps.into_iter().filter(|&(c, p)| p == me && !before.contains(&c)).map(|(c, _)| c).collect();
                (added.len() == 1).then(|| added.pop()).flatten()
            });
            Ok((client, spawned_pid))
        }).await.map_err(|_| unavail("Cloak was interrupted. Try again.".into()))?
    }.await.inspect_err(|stop| note_failure("payment", stop))?;
    let started = Arc::new(started);
    *running = Some((Arc::clone(&started), pid));
    Ok(started)
}

#[derive(Debug, Clone)]
struct CachedBridgeQuote {
    origin: BridgeAsset, destination: BridgeAsset, recipient: String,
    quote: RelayBridgeQuote, fee_usd: String, amount_micros: Option<u64>, cached_at: Instant,
}

pub struct CloakRuntime {
    data_dir: PathBuf, home_dir: PathBuf, door_state: DoorState, local_upstream: Arc<LoopbackUpstreamAdapter>,
    composite_upstream: Arc<CompositeUpstreamAdapter>, credentials: Arc<Mutex<EncryptedCredentialStore>>,
    rag_index: Arc<Mutex<LocalFolderRagIndex>>, rag_watcher: Mutex<Option<RagWatcher>>,
    bridge_journal: Mutex<BridgeTransferJournal>, cached_bridge_quotes: Mutex<HashMap<String, CachedBridgeQuote>>,
    bridge_fee_cache: Mutex<HashMap<String, String>>, arc_bridge_journal: Mutex<ArcBridgeJournal>,
    cctp_attestations: Mutex<HashMap<String, CircleCctpAttestation>>, managed_llama: Arc<ManagedLlamaRuntime>,
    rewording: rewording::Rewording, tor_manager: Arc<TorManager>, hyperv_supervisor: Arc<HyperVGuestSupervisor>,
    helper: Helper, zkapi_client: Mutex<Option<Arc<ZkApiClient>>>, door: Mutex<DoorStateDto>,
    door_server: tokio::sync::Mutex<Option<DoorServer>>, door_nudge: tokio::sync::Notify,
    persisted_apps: Mutex<Vec<ConnectedAppRecord>>, tool_app_links: Mutex<HashMap<String, Uuid>>,
    ui_activity: Mutex<Vec<ActivityEntryDto>>, active_tripwire: Mutex<Option<TripwirePromptEvent>>,
    active_tripwire_reply: Mutex<Option<(String, oneshot::Sender<TripwireDecision>)>>,
    tripwire_gate: tokio::sync::Mutex<()>,
    workspace_runs: recipes::WorkspaceRuns, agent_tasks: agent_tasks::AgentTasks, guest_tor: agent_tasks::GuestTor,
    pub(crate) project_agent: Arc<cloak_agent_client::AgentService>,
    chat_turns: Mutex<HashMap<Uuid, (DoorRoute, watch::Sender<bool>)>>, chat_identities: Mutex<HashMap<String, (DoorRoute, String, Instant)>>,
    downloads: Mutex<HashMap<String, Option<oneshot::Sender<DownloadStop>>>>, model_stop: Mutex<Option<ModelStopDto>>,
    quick_bar_refusal: Mutex<Option<String>>, update_found: Mutex<Option<String>>, trust_state: trust_proofs::TrustState,
    expiry_nudge: tokio::sync::Notify, parity: Arc<parity_070::Parity070State>,
    pub(crate) neural_pii: Arc<cloak_core::NeuralPiiManager>, pub(crate) supertonic_voice: Arc<supertonic::SupertonicVoiceManager>,
    pub(crate) memory_governor: Arc<cloak_core::MemoryGovernor>, kv_cache: Mutex<Arc<EncryptedKvCache>>,
    pub(crate) mesh_peers: cloak_door::MeshPeerRegistry, user_overrides_path: PathBuf,
    expiry_schedule: expiry_care::ExpiryScheduleTracker, pub(crate) regents_account: Arc<regents_account::RegentsAccountRuntime>,
    pub(crate) phone_companion: Arc<phone_companion::PhoneCompanionRuntime>,
    pub(crate) tempo_gate: Arc<tokio::sync::Mutex<()>>, pub(crate) surplus_gate: Arc<tokio::sync::Mutex<()>>,
    pub(crate) venice_top_up_gate: Arc<tokio::sync::Mutex<()>>, pub(crate) cctp_mint_gate: Arc<tokio::sync::Mutex<()>>,
    pub(crate) taskmarket_gate: Arc<tokio::sync::Mutex<()>>,
    pub(crate) taskmarket_attestations: taskmarket_auth::TaskmarketOwnerAttestations,
    app_handle: Arc<std::sync::OnceLock<AppHandle>>, vm_memory_reclaimed: AtomicBool,
    hyperv_ready_cache: Mutex<Option<(Instant, bool)>>,
}

struct AutoReloadNeuralPii(Arc<cloak_core::NeuralPiiManager>);
impl AutoReloadNeuralPii { fn ensure_loaded(&self) { if matches!(self.0.status(), cloak_core::NeuralPiiStatus::Installed) { let _ = self.0.refresh_install_state(true); } } }
impl cloak_core::NeuralSpanDetector for AutoReloadNeuralPii {
    fn check_ready(&self) -> Result<(), cloak_core::NeuralDetectionError> { self.ensure_loaded(); self.0.check_ready() }
    fn detect_spans(&self, text: &str) -> Result<Vec<cloak_core::NeuralSpan>, cloak_core::NeuralDetectionError> { self.ensure_loaded(); self.0.detect_spans(text) }
}

pub(crate) enum LeaseOutcome<G, P> { Admitted(G, P), Denied { reason: String }, Unavailable(String) }

pub(crate) struct HeavyLeaseGuard {
    governor: Arc<cloak_core::MemoryGovernor>,
    kind: cloak_core::HeavyModelKind,
    model_id: String,
    lease_id: u64,
}
impl HeavyLeaseGuard {
    pub(crate) fn try_acquire(
        governor: Arc<cloak_core::MemoryGovernor>,
        kind: cloak_core::HeavyModelKind,
        model_id: &str,
        estimated_bytes: u64,
    ) -> LeaseOutcome<Self, cloak_core::AcquireHeavyPlan> {
        let plan = governor.acquire_heavy(kind, model_id, estimated_bytes, Instant::now());
        if plan.awaiting_work_preemption {
            return LeaseOutcome::Denied { reason: "Another background workload must finish shutting down before loading this model.".into() };
        }
        if let Some(blocker) = plan.blocked_by_in_flight {
            return LeaseOutcome::Denied { reason: format!("Insufficient memory: {blocker:?} is currently occupying the memory budget.") };
        }
        if plan.lease_id == 0 {
            return LeaseOutcome::Unavailable("Memory coordinator returned an invalid heavy lease token.".into());
        }
        LeaseOutcome::Admitted(Self { governor, kind, model_id: model_id.into(), lease_id: plan.lease_id }, plan)
    }
}
impl Drop for HeavyLeaseGuard {
    fn drop(&mut self) { self.governor.release_heavy_with_token(self.kind, &self.model_id, self.lease_id, Instant::now()); }
}

pub(crate) struct AuxiliaryLeaseGuard { governor: Arc<cloak_core::MemoryGovernor>, kind: cloak_core::AuxiliaryRuntimeKind }
impl AuxiliaryLeaseGuard {
    pub(crate) fn try_acquire(
        governor: Arc<cloak_core::MemoryGovernor>,
        kind: cloak_core::AuxiliaryRuntimeKind,
        estimated_bytes: u64,
        priority: cloak_core::LeasePriority,
    ) -> LeaseOutcome<Self, cloak_core::AcquireAuxiliaryPlan> {
        match governor.try_acquire_auxiliary(kind, estimated_bytes, priority, Instant::now()) {
            Ok(plan) => LeaseOutcome::Admitted(Self { governor, kind }, plan),
            Err(denied) => LeaseOutcome::Denied { reason: denied.reason },
        }
    }
}
impl Drop for AuxiliaryLeaseGuard {
    fn drop(&mut self) { self.governor.release_auxiliary(self.kind, Instant::now()); }
}

pub(crate) fn open_kv_cache_for_dir(data_dir: &Path) -> EncryptedKvCache {
    let mode = if fs::read_to_string(data_dir.join("kv-cache-mode.txt")).unwrap_or_default().trim() == "sealed" {
        platform_io::load_or_create_secret_key(data_dir, "kv-cache.key", b"regents-cloak/kv-cache-key/v1", true)
            .ok().map_or(KvCacheKeyMode::Ephemeral, |k| KvCacheKeyMode::Sealed(*k))
    } else { KvCacheKeyMode::Ephemeral };
    EncryptedKvCache::open(EncryptedKvCache::default_dir(data_dir), DEFAULT_KV_CACHE_MAX_BYTES, mode)
        .unwrap_or_else(|_| EncryptedKvCache::open(std::env::temp_dir().join("cloak-kv-cache-fallback"), DEFAULT_KV_CACHE_MAX_BYTES, KvCacheKeyMode::Ephemeral).expect("open fallback kv cache"))
}

pub(crate) fn extract_gguf_capabilities(weights_path: Option<&Path>, has_mmproj: bool, has_drafters: bool) -> Vec<String> {
    let mut caps = weights_path.and_then(|p| parse_gguf_header_path(p).ok()).map(|m| m.capabilities).unwrap_or_default();
    for (cond, tag) in [(has_mmproj, "vision"), (has_drafters, "speculative")] {
        if cond && !caps.iter().any(|c| c == tag) { caps.push(tag.into()); }
    }
    caps
}

fn build_custom_override_model_dto(ov: &UserModelOverride, path: &Path, pinned: bool) -> GgufModelStatusDto {
    let (installed, total_bytes) = (path.is_file(), fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    let download_gb = ((total_bytes as f64 / 1_073_741_824.0) * 10.0).round() / 10.0;
    let working_memory_gb = (download_gb * 1.2).max(1.0);
    let meta = installed.then(|| parse_gguf_header_path(path).ok()).flatten();
    let ctx = ov.ctx_size.or_else(|| meta.as_ref().and_then(|m| m.context_length)).unwrap_or(8_192);
    let gguf_capabilities = meta.as_ref().map(|m| m.capabilities.clone()).unwrap_or_default();
    let filename = path.file_name().map_or_else(|| format!("{}.gguf", ov.id), |n| n.to_string_lossy().into_owned());
    GgufModelStatusDto {
        id: ov.id.clone(), name: ov.display_name.clone().or_else(|| meta.and_then(|m| m.name)).unwrap_or_else(|| ov.id.clone()),
        role: "specialist".into(), catalog_category: "everydayAgentic".into(), engine: "llama.cpp".into(), external_runtime_note: None,
        quant: "Custom GGUF".into(), repo: "local/models.user.toml".into(), filename, download_gb,
        working_memory_gb, needs_memory_gb: (working_memory_gb + 6.0).ceil() as u64, tested_context: format!("{}k", (ctx / 1024).max(1)),
        capabilities: vec!["Custom override".into()], has_vision_mmproj: gguf_capabilities.iter().any(|c| c == "vision"),
        recommended: false, installed, downloaded_bytes: if installed { total_bytes } else { 0 }, total_bytes, has_partials: false,
        local_path: Some(path.to_string_lossy().into_owned()), sha256_prefix: None, unfiltered: None, gguf_capabilities,
        pinned: pinned || ov.pinned, hardware_recommended: false, is_user_override: true,
    }
}

pub(crate) fn require_clearnet_allowed(profile: SecurityProfile, feature: &str) -> Result<(), AppError> {
    match profile {
        SecurityProfile::PrivateCloud => Ok(()),
        SecurityProfile::LocalOnly => Err(AppError::SecurityProfileBlocked(format!("{feature} is disabled under Local PC only. Switch Allowed connections to Cloud allowed in General."))),
        SecurityProfile::AnonCloud => Err(AppError::SecurityProfileBlocked(format!("{feature} uses direct clearnet connections and is blocked under zkAPI only. Switch Allowed connections to Cloud allowed in General."))),
    }
}
pub(crate) fn require_clearnet_session(cfg: &CloakConfig, feature: &str) -> Result<(), AppError> {
    if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked(format!("{feature} is disabled while Offline Session is enabled."))); }
    require_clearnet_allowed(cfg.security_profile(), feature)
}

pub(crate) fn linux_llama_bwrap_wrapper_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")] { Some(storage::default_runtime_dir().join("llama-bwrap-wrapper.sh")) }
    #[cfg(not(target_os = "linux"))] { None }
}

#[cfg(any(target_os = "linux", test))]
fn render_linux_llama_bwrap_wrapper(bwrap: &Path, bwrap_args: &[String], ld_default: &str) -> String {
    let sh_q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let sep = bwrap_args.iter().position(|a| a == "--").unwrap_or(bwrap_args.len());
    let pre = bwrap_args[..sep].iter().map(|a| sh_q(a)).collect::<Vec<_>>().join(" ");
    let post = bwrap_args[sep..].iter().map(|a| sh_q(a)).collect::<Vec<_>>().join(" ");
    let bq = sh_q(&bwrap.to_string_lossy());
    format!("#!/bin/sh\nDEFAULT_LD={}\nLD=\"$DEFAULT_LD${{LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}}\"\nif [ -n \"${{GGML_BACKEND_PATH:-}}\" ]; then exec {bq} {pre} --setenv LD_LIBRARY_PATH \"$LD\" --setenv GGML_BACKEND_PATH \"$GGML_BACKEND_PATH\" {post} \"$@\"; fi\nexec {bq} {pre} --setenv LD_LIBRARY_PATH \"$LD\" {post} \"$@\"\n", sh_q(ld_default))
}

pub(crate) fn maybe_wrap_llama_with_bwrap(worker: &Path, models_dir: &Path, weights_path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let caps = cloak_core::probe_linux_sandbox_capabilities();
        let worker_dir = worker.parent().unwrap_or_else(|| Path::new("/")).to_path_buf();
        let mut policy = cloak_core::LinuxSandboxPolicy::local_inference_worker(&worker_dir, models_dir, None);
        if let Some(wp_dir) = weights_path.parent().filter(|d| !d.starts_with(models_dir)) { policy.read_only_paths.push(wp_dir.to_path_buf()); }
        if caps.bwrap_path.is_some() && caps.unprivileged_userns_allowed != Some(false)
            && let (Some(bwrap), Ok(bwrap_args), Some(wrapper)) = (cloak_core::locate_bwrap_binary(), cloak_core::build_bwrap_args(&policy, worker, &[]), linux_llama_bwrap_wrapper_path())
            && storage::make_owner_only_dir(&storage::default_runtime_dir()).is_ok()
        {
            let (ld_dir, vk) = (worker_dir.to_string_lossy(), worker_dir.join("vulkan"));
            let ld = if vk.is_dir() { format!("{ld_dir}:{}", vk.to_string_lossy()) } else { ld_dir.into_owned() };
            let script = render_linux_llama_bwrap_wrapper(&bwrap, &bwrap_args, &ld);
            if write_owner_only_atomically(&wrapper, script.as_bytes()).is_ok() && fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).is_ok() {
                session_log::note("sandbox", format!("wrapping llama-server with bubblewrap ({})", bwrap.display()));
                return wrapper;
            }
        }
        session_log::note("sandbox", format!("llama-server running without bubblewrap: {}", caps.summary));
        worker.to_path_buf()
    }
    #[cfg(not(target_os = "linux"))]
    { let _ = (models_dir, weights_path); worker.to_path_buf() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadStop { Pause, Cancel }

impl CloakRuntime {
    pub fn open_default() -> Self {
        Self::open_in_dir(storage::default_data_dir(), storage::user_home_dir().unwrap_or_else(|| PathBuf::from(".")))
    }

    pub fn open_in_dir(data_dir: PathBuf, home_dir: PathBuf) -> Self {
        let _ = storage::make_owner_only_dir(&data_dir);
        let config_path = data_dir.join("config.json");
        let mut config = CloakConfig::load_or_default(&config_path);
        enforce_core_profile_invariants(&mut config);
        let local_upstream = Arc::new(LoopbackUpstreamAdapter::new(config.local_server_url.clone().filter(|u| is_loopback_url(u))).expect("validated loopback local_server_url"));
        let creds_path = data_dir.join("credentials.enc");
        let credentials = Arc::new(Mutex::new(
            match EncryptedCredentialStore::open(&creds_path, SecretStore::new(&data_dir)) {
                Ok(store) => store,
                Err(e) => {
                    let reason = e.to_string();
                    session_log::note("app", format!("could not unlock saved credentials at {}: {reason} — staying locked so no wallets are lost", creds_path.display()));
                    EncryptedCredentialStore::open_locked(&creds_path, SecretStore::new(&data_dir), reason)
                }
            }
        ));
        let (tempo_gate, surplus_gate, venice_top_up_gate, taskmarket_gate) = (Arc::new(tokio::sync::Mutex::new(())), Arc::new(tokio::sync::Mutex::new(())), Arc::new(tokio::sync::Mutex::new(())), Arc::new(tokio::sync::Mutex::new(())));
        let (cloud_settings, helper) = (Arc::new(Mutex::new(CloudRouteSettings::from_config(&config))), Helper::default());
        let (door_helper, helper_dir) = (Arc::clone(&helper), data_dir.clone());
        let tor_manager = Arc::new({ let mgr = TorManager::new(&data_dir); #[cfg(target_os = "linux")] let mgr = mgr.with_unix_socket_dir(storage::default_runtime_dir()); mgr });
        let door_tor = Arc::clone(&tor_manager);
        let composite_upstream = Arc::new(
            CompositeUpstreamAdapter::new(Arc::clone(&local_upstream), Arc::clone(&credentials), cloud_settings)
                .with_near_client(Arc::new(|service| Box::pin(near_client(service)))).with_cloak_tor(Arc::new(move || door_tor.socks_addr()))
                .with_helper_sender(Arc::new(move || Box::pin(start_helper(Arc::clone(&door_helper), helper_dir.clone()))))
                .with_data_dir(data_dir.clone())
                .with_tempo_deposit_path(Some(data_dir.join("wallet").join("tempo-deposit.json")))
                .with_tempo_gate(Arc::clone(&tempo_gate)).with_surplus_gate(Arc::clone(&surplus_gate)),
        );
        let apps_path = data_dir.join("connected-apps.json");
        let door_state = DoorState::new(config, SpendLedger::open(Some(data_dir.join("spend-ledger.json")), 200), composite_upstream.clone()).with_apps_path(apps_path.clone());
        let (rd, wd, wcp) = (door_state.clone(), door_state.clone(), config_path);
        composite_upstream.set_surplus_guard_hooks(Arc::new(move || rd.config().surplus_uncertain_payment), Arc::new(move |g| wd.update_config(|c| c.surplus_uncertain_payment = g).save(&wcp).map_err(|e| e.to_string())));
        let loaded_apps: Vec<ConnectedAppRecord> = platform_io::read_json(&apps_path).unwrap_or_default();
        let rag_inner = LocalFolderRagIndex::open(&data_dir.join("local-rag.sqlite3")).unwrap_or_else(|e| { session_log::note("folders", format!("could not open the folder index, so it is kept in memory until Cloak closes: {e}")); LocalFolderRagIndex::in_memory().expect("open in-memory SQLite RAG index") });
        let existing_folders = rag_inner.list_folders().unwrap_or_default();
        let rag_index = Arc::new(Mutex::new(rag_inner));
        let rag_watcher = (!existing_folders.is_empty()).then(|| Self::spawn_rag_watcher(&rag_index, existing_folders)).flatten();
        let (parity, neural_pii) = (Arc::new(parity_070::Parity070State::open(&data_dir)), Arc::new(cloak_core::NeuralPiiManager::new(data_dir.join("models").join("newmean-pii"))));
        door_state.set_neural_pii(Arc::new(AutoReloadNeuralPii(Arc::clone(&neural_pii))) as Arc<dyn cloak_core::NeuralSpanDetector>);
        if door_state.config().neural_pii && neural_pii.is_installed_on_disk() {
            let loader = Arc::clone(&neural_pii);
            let _ = std::thread::Builder::new().name("cloak-neural-pii-load".into()).spawn(move || { std::thread::sleep(Duration::from_secs(3)); let _ = loader.refresh_install_state(true); });
        }
        let regents_account = Arc::new(regents_account::RegentsAccountRuntime::open(&data_dir));
        let phone_companion = Arc::new(phone_companion::PhoneCompanionRuntime::open(&data_dir));
        let app_handle: Arc<std::sync::OnceLock<AppHandle>> = Arc::new(std::sync::OnceLock::new());
        let (ph_app, ph_pc, ph_ra, ph_door, ph_gate, ph_dir) = (Arc::clone(&app_handle), Arc::clone(&phone_companion), Arc::clone(&regents_account), door_state.clone(), Arc::clone(&taskmarket_gate), data_dir.clone());
        let proposal_hook: Arc<dyn Fn(&Value) + Send + Sync> = Arc::new(move |op: &Value| {
            if let Some(app) = ph_app.get() { let _ = app.emit("taskmarket-proposal", op); }
            let Some(op_id_str) = op.get("opId").and_then(Value::as_str).map(str::to_string) else { return; };
            let Ok(op_uuid) = Uuid::parse_str(&op_id_str) else { return; };
            let title = op.get("approvalSummary").and_then(Value::as_str).unwrap_or("Taskmarket Action").to_string();
            let summary = op.get("exactEffect").and_then(Value::as_str).unwrap_or("Approve supervised Taskmarket action").to_string();
            let (pc, ra, ds, gate, dir) = (Arc::clone(&ph_pc), Arc::clone(&ph_ra), ph_door.clone(), Arc::clone(&ph_gate), ph_dir.clone());
            tauri::async_runtime::spawn(async move {
                let draft = {
                    let _g = gate.lock().await;
                    cloak_core::TaskmarketController::open(dir).ok().and_then(|mut c| c.enqueue_companion_approval_for_op(op_uuid).ok().flatten())
                };
                if let Some(d) = draft { let _ = pc.run_if_running(json!({ "command": "approval-create", "approval": d })).await; }
                let cfg = ds.config();
                if !cfg.offline_session_enforced && cfg.security_profile() == SecurityProfile::PrivateCloud {
                    let _ = ra.post_inbox_approval(cfg.security_profile(), &cloak_core::regents_account::RegentsInboxApprovalRequest {
                        kind: "cloak_approval".into(), approval_kind: Some("taskmarket_action".into()),
                        external_id: Some(op_id_str), machine_id: None, machine_name: None,
                        title, summary, metadata: None, expires_at: None,
                    }).await;
                }
            });
        });
        door_state.set_context_backend(Arc::new(parity_070::TauriContextBackend::new(Arc::clone(&parity), door_state.clone(), Arc::clone(&rag_index)).with_taskmarket_runtime(Arc::clone(&tor_manager), Arc::clone(&taskmarket_gate)).with_taskmarket_proposal_hook(proposal_hook)));
        let memory_governor = Arc::new(cloak_core::MemoryGovernor::default());
        memory_governor.set_heavy_idle_timeout(door_state.config().free_memory.after());
        if let Some(gib) = detect_system_memory_gib() { memory_governor.set_memory_budget(gib.saturating_mul(1_073_741_824), if gib >= 24 { 2u64 << 30 } else { 1u64 << 30 }, 0, 2u64 << 30); }
        if let Ok(mut journal) = cloak_core::JobJournal::open(&data_dir) {
            let _ = journal.reconcile_abandoned_jobs(cloak_core::current_runtime_session_id(), Utc::now());
        }
        Self {
            bridge_journal: Mutex::new(BridgeTransferJournal::in_data_dir(&data_dir)), arc_bridge_journal: Mutex::new(ArcBridgeJournal::in_data_dir(&data_dir)),
            hyperv_supervisor: Arc::new(HyperVGuestSupervisor::new(&data_dir)), kv_cache: Mutex::new(Arc::new(open_kv_cache_for_dir(&data_dir))),
            mesh_peers: cloak_door::MeshPeerRegistry::open(data_dir.join("mesh-peers.json")), user_overrides_path: home_dir.join(".config").join("regents-cloak").join("models.user.toml"),
            rewording: rewording::Rewording::with_governor(Arc::clone(&memory_governor)), supertonic_voice: Arc::new(supertonic::SupertonicVoiceManager::new(data_dir.join("models").join("supertonic-3"))),
            regents_account, phone_companion,
            data_dir, home_dir, door_state, local_upstream, composite_upstream, credentials, rag_index, rag_watcher: Mutex::new(rag_watcher),
            cached_bridge_quotes: Default::default(), bridge_fee_cache: Default::default(), cctp_attestations: Default::default(),
            managed_llama: Arc::new(ManagedLlamaRuntime::new()), tor_manager, helper, zkapi_client: Default::default(), door: Mutex::new(DoorStateDto::Closed),
            door_server: Default::default(), door_nudge: Default::default(), persisted_apps: Mutex::new(loaded_apps), tool_app_links: Default::default(),
            ui_activity: Default::default(), active_tripwire: Default::default(), active_tripwire_reply: Default::default(), tripwire_gate: Default::default(), workspace_runs: Default::default(), agent_tasks: Default::default(),
            project_agent: agent::new_agent_service(cloak_agent_client::locate_agent_worker_binary()),
            guest_tor: Default::default(), chat_turns: Default::default(), chat_identities: Default::default(), downloads: Default::default(),
            model_stop: Default::default(), quick_bar_refusal: Default::default(), update_found: Default::default(), trust_state: Default::default(),
            expiry_nudge: Default::default(), parity, neural_pii, memory_governor, expiry_schedule: Default::default(), tempo_gate, surplus_gate,
            venice_top_up_gate, cctp_mint_gate: Arc::new(tokio::sync::Mutex::new(())), taskmarket_gate,
            taskmarket_attestations: Default::default(), app_handle, vm_memory_reclaimed: AtomicBool::new(false),
            hyperv_ready_cache: Mutex::new(None),
        }
    }

    pub(crate) fn attach_app_handle(&self, app: AppHandle) { let _ = self.app_handle.set(app); }
    pub(crate) fn apply_eviction_plan(
        &self,
        evict_models: &[cloak_core::EvictedModelReservation],
        evict_auxiliaries: &[cloak_core::EvictedAuxiliaryReservation],
    ) -> Result<(), String> {
        let (mut unconfirmed_heavy, mut unconfirmed_aux) = (Vec::new(), Vec::new());
        for m in evict_models {
            match m.kind {
                cloak_core::HeavyModelKind::LocalChat => {
                    // `reclaim_to_fit` already removed the evicted `(LocalChat, model_id)` slot.
                    // Stop only a running process matching the evicted model without calling
                    // `clear_heavy(Some(LocalChat))`, preserving any newly admitted model slot.
                    let status = self.managed_llama.status();
                    let running_matches = status.running
                        && (m.model_id.is_empty()
                            || status.model_id.as_deref() == Some(m.model_id.as_str()));
                    if running_matches {
                        let st = self.managed_llama.stop();
                        if !st.running {
                            let _ = self.point_local_upstream();
                        } else {
                            unconfirmed_heavy.push(m.clone());
                        }
                    }
                }
                cloak_core::HeavyModelKind::Rewriter => {
                    // Stop only the process without clearing governor slots (the evicted
                    // model was already removed by `reclaim_to_fit`).
                    if !self.rewording.stop_worker_only() {
                        unconfirmed_heavy.push(m.clone());
                    }
                }
            }
        }
        for a in evict_auxiliaries {
            let confirmed = match a.kind {
                cloak_core::AuxiliaryRuntimeKind::SupertonicVoice => {
                    let _ = self.supertonic_voice.unload_if_idle(Duration::ZERO);
                    !self.supertonic_voice.status().loaded
                }
                cloak_core::AuxiliaryRuntimeKind::NeuralPii => {
                    let _ = self.neural_pii.unload_if_idle(Duration::ZERO);
                    !matches!(self.neural_pii.status(), cloak_core::NeuralPiiStatus::Ready)
                }
                cloak_core::AuxiliaryRuntimeKind::VisionProjector => !self.managed_llama.status().has_vision_mmproj,
                _ => false,
            };
            if !confirmed { unconfirmed_aux.push(a.clone()); }
        }
        if !unconfirmed_heavy.is_empty() || !unconfirmed_aux.is_empty() {
            self.memory_governor.restore_unconfirmed_evictions(&unconfirmed_heavy, &unconfirmed_aux, Instant::now());
            return Err("Required memory eviction could not be confirmed; keeping existing reservation active.".into());
        }
        Ok(())
    }
    pub(crate) fn emit_apps_changed(&self) { if let Some(app) = self.app_handle.get() { let _ = app.emit(EVENT_APPS_CHANGED, ()); } }
    pub(crate) fn emit_activity_changed(&self) { if let Some(app) = self.app_handle.get() { let _ = app.emit(EVENT_ACTIVITY_CHANGED, ()); } }

    fn cached_hyperv_ready_to_boot(&self) -> bool {
        const TTL: Duration = Duration::from_secs(15);
        if let Ok(guard) = self.hyperv_ready_cache.lock()
            && let Some((checked_at, ready)) = *guard
            && checked_at.elapsed() < TTL
        {
            return ready;
        }
        let ready = self.hyperv_supervisor.preflight().ready_to_boot;
        if let Ok(mut guard) = self.hyperv_ready_cache.lock() {
            *guard = Some((Instant::now(), ready));
        }
        ready
    }

    pub(crate) fn restore_vm_memory_if_reclaimed(&self) {
        if self.vm_memory_reclaimed.swap(false, Ordering::SeqCst) {
            let _ = self.hyperv_supervisor.restore_full_memory();
            #[cfg(target_os = "linux")]
            {
                let fc_sock = storage::default_runtime_dir().join("firecracker.sock");
                if fc_sock.exists() { let _ = cloak_core::send_firecracker_balloon_patch(&fc_sock, 0); }
            }
            session_log::note("memory", "restored full Sealed VM memory for active cloud demand");
        }
    }

    fn config_path(&self) -> PathBuf { self.data_dir.join("config.json") }
    fn apps_path(&self) -> PathBuf { self.data_dir.join("connected-apps.json") }
    fn backups_dir(&self) -> PathBuf { self.data_dir.join("agent-backups") }
    fn tempo_deposit_path(&self) -> PathBuf { self.data_dir.join("wallet").join("tempo-deposit.json") }
    fn pinned_models_path(&self) -> PathBuf { self.data_dir.join("pinned-models.json") }

    fn load_tempo_deposit(&self) -> Option<Value> { platform_io::read_json::<Value>(&self.tempo_deposit_path()).filter(|d| !d.is_null()) }
    fn forget_tempo_deposit_if_unchanged(&self, previous: &Value) {
        if self.load_tempo_deposit().as_ref() == Some(previous) { let _ = write_owner_only_atomically(&self.tempo_deposit_path(), b"null"); }
    }
    fn chat_identity(&self, chat: &str, route: DoorRoute) -> Result<String, AppError> {
        let mut ids = lock_state(&self.chat_identities)?;
        let now = Instant::now();
        if !ids.contains_key(chat) && ids.len() >= MAX_CHAT_IDENTITIES
            && let Some(oldest) = ids.iter().min_by_key(|(_, (_, _, at))| *at).map(|(k, _)| k.clone())
        { ids.remove(&oldest); }
        let kept = ids.entry(chat.to_string()).or_insert_with(|| (route, fresh_64_hex_identity(), now));
        if kept.0 != route { *kept = (route, fresh_64_hex_identity(), now); } else { kept.2 = now; }
        Ok(kept.1.clone())
    }
    fn forget_chat_identity(&self, chat: &str) { if let Ok(mut ids) = self.chat_identities.lock() { ids.remove(chat); } }
    fn current_zkapi_client(&self) -> Option<Arc<ZkApiClient>> {
        let c = self.zkapi_client.lock().ok().and_then(|g| g.clone());
        if c.is_some() { self.restore_vm_memory_if_reclaimed(); }
        c
    }
    fn set_zkapi_client(&self, client: Option<Arc<ZkApiClient>>) {
        self.composite_upstream.set_zkapi_client(client.clone());
        if let Ok(mut g) = self.zkapi_client.lock() { *g = client; }
    }
    fn vm_sender(&self) -> Option<Arc<SenderSidecarClient>> {
        let s = self.composite_upstream.vm_sender_client();
        if s.is_some() { self.restore_vm_memory_if_reclaimed(); }
        s
    }
    async fn invalidate_sender_client(&self) {
        if let Ok(mut g) = tokio::time::timeout(Duration::from_secs(2), self.helper.lock()).await { *g = None; }
    }
    async fn ensure_sender_client(&self) -> Result<Arc<SenderSidecarClient>, AppError> {
        if self.door_state.config().firewall_snapshot.token_tor { return self.vm_sender().ok_or_else(|| AppError::Runtime(START_CLOAK_WORDS.into())); }
        self.helper_sender().await
    }
    async fn helper_sender(&self) -> Result<Arc<SenderSidecarClient>, AppError> {
        require_clearnet_session(&self.door_state.config(), "This wallet")?;
        start_helper(Arc::clone(&self.helper), self.data_dir.clone()).await.map_err(|s| AppError::Runtime(s.message))
    }
    pub(crate) fn reset_vm_clients(&self) {
        self.set_zkapi_client(None);
        self.composite_upstream.set_vm_sender_client(None);
        self.agent_tasks.vm_stopped();
        self.guest_tor.vm_stopped();
    }
    fn shutdown_subprocesses(&self) {
        if self.kv_cache_status_internal().mode == "ephemeral" { let _ = self.shred_kv_cache_internal(); }
        let _ = self.managed_llama.stop();
        self.rewording.close();
        self.reset_vm_clients();
        let _ = self.hyperv_supervisor.stop();
        let _ = self.tor_manager.stop();
        self.phone_companion.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(mut g) = self.helper.try_lock() { *g = None; break; }
            if Instant::now() >= deadline { break; }
            std::thread::sleep(Duration::from_millis(20));
        }
        shutdown_near_helper();
    }

    fn stop_cloud_chat_turns(&self, only_near: bool) {
        if let Ok(turns) = self.chat_turns.lock() {
            for (route, stop) in turns.values() {
                if (!only_near && route.is_cloud()) || *route == DoorRoute::Near {
                    stop.send_replace(true);
                }
            }
        }
    }

    pub fn door_port(&self) -> u16 { self.door_state.config().door_port }
    pub fn door(&self) -> DoorStateDto { *unpoison(&self.door) }
    fn save_config_and_sync(&self, cfg: &CloakConfig) -> Result<(), AppError> {
        self.workspace_runs.invalidate();
        self.composite_upstream.sync_from_config(cfg);
        self.door_nudge.notify_one();
        self.sync_prime_agent_if_wired(cfg);
        cfg.save(&self.config_path()).map_err(|_| AppError::Storage("Couldn't save your settings. Check free space, then try again.".into()))
    }
    fn update_and_save_cfg(&self, f: impl FnOnce(&mut CloakConfig)) -> Result<AppStateSnapshot, AppError> {
        let updated = self.door_state.update_config(f);
        self.save_config_and_sync(&updated)?;
        Ok(self.snapshot())
    }
    fn current_prime_model_profile(&self, cfg: &CloakConfig) -> PrimeModelProfile {
        let prime_policy = self.door_state.list_apps().into_iter().find(|a| a.name == "Prime Agent").map(|a| a.policy);
        let mut prof = PrimeModelProfile::from_config(
            cfg,
            prime_policy.as_ref().and_then(|p| p.route),
            prime_policy.as_ref().is_some_and(|p| p.local_only),
        );
        if let Some(ov) = prime_policy.as_ref().and_then(|p| p.model_override.as_deref()).map(str::trim).filter(|s| !s.is_empty()) {
            let r = if prime_policy.as_ref().is_some_and(|p| p.local_only) || cfg.effective_security_profile() == SecurityProfile::LocalOnly {
                DoorRoute::Local
            } else {
                prime_policy.as_ref().and_then(|p| p.route).unwrap_or(cfg.default_route)
            };
            prof = PrimeModelProfile::from_route_and_model(r, Some(ov), Some(&cloak_core::SignedCatalog::bundled()));
        }
        prof
    }
    fn sync_prime_agent_if_wired(&self, cfg: &CloakConfig) {
        let openai_url = format!("http://127.0.0.1:{}/v1", self.door_port());
        let profile = self.current_prime_model_profile(cfg);
        let backups = self.backups_dir();
        let _ = AgentAutoWirer::sync_prime_agent_profile(&openai_url, &profile, &self.home_dir, Some(&backups));
    }
    fn save_apps_snapshot(&self, apps: &[ConnectedAppRecord]) -> Result<(), AppError> {
        platform_io::write_json(&self.apps_path(), &apps).map_err(|_| AppError::Storage("Couldn't save your connected apps. Check free space, then try again.".into()))
    }

    fn door_opens_without_vm(&self) -> bool {
        let cfg = self.door_state.config();
        let (profile, sw) = (cfg.effective_security_profile(), &cfg.firewall_snapshot);
        let ok = |r: DoorRoute| profile.allows_route(r) && match r {
            DoorRoute::Local | DoorRoute::Antseed | DoorRoute::Blackthorn => true,
            DoorRoute::Near => !sw.near_tor,
            DoorRoute::PrimeInference => !cfg.prime_tor,
            DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway => !cfg.orbio_tor,
            DoorRoute::Pearl => !cfg.pearl_tor,
            DoorRoute::Gray => !cfg.gray_via_tor,
            DoorRoute::Venice | DoorRoute::Surplus | DoorRoute::OpenRouter | DoorRoute::Engy
            | DoorRoute::DeepInfra
            | DoorRoute::AkashMl
            | DoorRoute::Dolphin
            | DoorRoute::Fireworks
            | DoorRoute::Lutheos
            | DoorRoute::Morph
            | DoorRoute::Malibu
            | DoorRoute::Chutes
            | DoorRoute::Phala
            | DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified => !sw.token_tor,
            DoorRoute::Tempo | DoorRoute::Zkapi | DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey => false,
        };
        !profile.allows_any_cloud() || ok(cfg.default_route) || self.door_state.list_apps().iter().any(|a| {
            let r = if a.policy.local_only { DoorRoute::Local } else { a.policy.route.unwrap_or(cfg.default_route) };
            !a.policy.is_paused && (ok(r) || a.policy.allowed_alternatives.iter().any(|&alt| ok(alt)))
        })
    }

    async fn turn_door(&self, wanted: bool) -> bool {
        let port = self.door_port();
        let mut server = self.door_server.lock().await;
        let open_here = server.as_ref().is_some_and(|open| open.port() == port);
        if (!wanted || !open_here) && let Some(prev) = server.take() {
            let _ = tokio::time::timeout(Duration::from_secs(3), prev.shutdown()).await;
        }
        let next = if !wanted { DoorStateDto::Closed } else if open_here { DoorStateDto::Open { port } } else {
            match DoorServer::bind(self.door_state.clone(), port).await {
                Ok(opened) => { *server = Some(opened); DoorStateDto::Open { port } }
                Err(error) => {
                    session_log::note("incognito", format!("could not listen for connected apps on 127.0.0.1:{port}: {error}"));
                    DoorStateDto::Refused { refusal: if error.kind() == std::io::ErrorKind::AddrInUse { DoorRefusalDto::PortTaken { port } } else { DoorRefusalDto::Address } }
                }
            }
        };
        let mut door = unpoison(&self.door);
        if *door == next { return false; }
        match &next {
            DoorStateDto::Open { port } => session_log::note("incognito", format!("listening for connected apps on 127.0.0.1:{port}")),
            DoorStateDto::Closed => session_log::note("incognito", "closed to connected apps"),
            DoorStateDto::Refused { .. } => {}
        }
        *door = next;
        true
    }

    pub fn move_door(&self, port: u16) -> Result<(), AppError> {
        if port < MIN_DOOR_PORT { return Err(AppError::InvalidInput("Use a number from 1024 to 65535.".into())); }
        if port == self.door_port() { return Ok(()); }
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).map_err(|_| AppError::InvalidInput("Another app is using this port.".into()))?;
        self.update_and_save_cfg(|cfg| cfg.door_port = port).map(|_| ())
    }

    pub fn snapshot(&self) -> AppStateSnapshot {
        let (cfg, core_spend) = (self.door_state.config(), self.door_state.spend_snapshot());
        let (level, wallet_terms_accepted, anon_funds_terms_accepted) = (FirewallLevel::detect(&cfg.firewall_snapshot), cfg.wallet_terms_accepted(), cfg.anon_funds_terms_accepted());
        let (secret_backing, credentials_locked, credentials_locked_reason) = self.credentials.lock().ok()
            .map(|g| (Some(g.secret_backing_status().into()), g.is_locked(), g.locked_reason().map(str::to_string)))
            .unwrap_or_else(|| (None, true, Some("Saved credentials store is unavailable; restart Cloak to recover.".into())));
        AppStateSnapshot {
            security_profile: cfg.security_profile(), firewall_level: level,
            firewall_custom_highlights: if level == FirewallLevel::Custom { FirewallLevel::custom_highlights(&cfg.firewall_snapshot) } else { Vec::new() },
            firewall_snapshot: cfg.firewall_snapshot, door_port: cfg.door_port, door: self.door(), door_paused: cfg.door_paused,
            default_route: cfg.default_route, default_model: cfg.default_model, local_server_url: cfg.local_server_url, door_model: cfg.door_model,
            smart_auto_failover: cfg.smart_auto_failover, chat_models: cfg.chat_models, private_words: cfg.private_words,
            local_voice_auto_speak: cfg.local_voice_auto_speak, local_use_downloaded_voice: cfg.local_use_downloaded_voice, neural_pii: cfg.neural_pii,
            response_effort: cfg.response_effort, welcomed: cfg.welcomed, completed_coding_agent_quickstart: cfg.completed_coding_agent_quickstart,
            venice_all_tiers: cfg.venice_all_tiers, venice_pays: cfg.venice_pays, proof_freshness: cfg.proof_freshness, free_memory: cfg.free_memory,
            quick_bar_shortcut: cfg.quick_bar_shortcut, quick_bar_refusal: self.quick_bar_refusal.lock().ok().and_then(|r| r.clone()),
            check_updates_automatically: cfg.check_updates_automatically, update_available: self.update_found.lock().ok().and_then(|v| v.clone()),
            unfiltered_local: cfg.unfiltered_local, project_profiles: cfg.project_profiles, active_project_id: cfg.active_project_id.map(|id| id.to_string()),
            near_share_traces: cfg.near_share_traces, local_use_memory: cfg.local_use_memory, local_sync_hermes_memory: cfg.local_sync_hermes_memory,
            local_share_machine_info: cfg.local_share_machine_info, wallet_terms_accepted, wallet_terms_accepted_at: cfg.wallet_terms_accepted_at,
            anon_funds_terms_accepted, anon_funds_terms_accepted_at: cfg.anon_funds_terms_accepted_at, spend_snapshot: SpendSnapshot::from(&core_spend),
            spend_policy: SpendPolicyDto::from(&cfg.spend_policy), platform: platform_io::platform_wire_name().into(),
            auto_withdraw_before_expiry: cfg.auto_withdraw_before_expiry, surplus_privacy_level: cfg.surplus_privacy_level,
            surplus_require_zdr: cfg.surplus_require_zdr, surplus_trusted_only: cfg.surplus_trusted_only, surplus_route_objective: cfg.surplus_route_objective,
            surplus_min_discount_pct: cfg.surplus_min_discount_pct, surplus_provider_pin: cfg.surplus_provider_pin,
            surplus_max_turn_micro_usd: cfg.surplus_max_turn_micro_usd, surplus_prefer_permit2_upto: cfg.surplus_prefer_permit2_upto,
            surplus_uncertain_payment: cfg.surplus_uncertain_payment, venice_uncertain_top_up: cfg.venice_uncertain_top_up,
            local_use_ai_profile: cfg.local_use_ai_profile, tray_credit_glance: self.parity.compute_tray_glance(cfg.deposit_expires),
            prime_tor: cfg.prime_tor, prime_team_id: cfg.prime_team_id, prime_show_gateway_models: cfg.prime_show_gateway_models,
            openrouter_require_zdr: cfg.openrouter_require_zdr, openrouter_allowed_hosts: cfg.openrouter_allowed_hosts, openrouter_attribution: cfg.openrouter_attribution,
            engy_require_zdr: cfg.engy_require_zdr, engy_allowed_regions: cfg.engy_allowed_regions, engy_request_toploc: cfg.engy_request_toploc,
            chutes_e2ee_enabled: cfg.chutes_e2ee_enabled,
            offline_session_enforced: cfg.offline_session_enforced,
            paranoid_mode_enabled: cfg.paranoid_mode_enabled,
            orbio_tor: cfg.orbio_tor,
            pearl_residency: cfg.pearl_residency.as_str().into(), pearl_store_prompts: match cloak_core::load_pearl_state(&self.data_dir).profile.store_prompts {
                cloak_core::StorePromptsPosture::UnknownUserDeclared => "unknownUserDeclared".into(),
                cloak_core::StorePromptsPosture::DeclaredOff => "declaredOff".into(),
                cloak_core::StorePromptsPosture::DeclaredOn => "declaredOn".into(),
            }, pearl_tor: cfg.pearl_tor,
            config_load_error: cfg.config_load_error,
            quarantined_config_path: cfg.quarantined_config_path.map(|p| p.to_string_lossy().into_owned()),
            secret_backing,
            credentials_locked,
            credentials_locked_reason,
        }
    }

    fn set_local_url(&self, url: Option<String>) -> Result<(), AppError> {
        self.local_upstream.set_local_server_url(url).map_err(|e| { session_log::note("model", format!("{e:?}")); AppError::InvalidInput(LOCAL_ONLY_WORDS.into()) })
    }
    pub fn set_local_server_internal(&self, base_url: Option<String>, model: Option<String>) -> Result<AppStateSnapshot, AppError> {
        let cleaned = base_url.map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
        self.set_local_url(cleaned.clone())?;
        let updated = self.door_state.update_config(|cfg| {
            cfg.local_server_url = cleaned;
            if let Some(m) = model.as_deref().map(str::trim).filter(|s| !s.is_empty()) { cfg.default_model = m.into(); }
        });
        self.point_local_upstream()?;
        self.save_config_and_sync(&updated)?;
        Ok(self.snapshot())
    }
    fn point_local_upstream(&self) -> Result<(), AppError> {
        self.set_local_url(self.door_state.config().local_server_url.or_else(|| self.managed_llama.base_url()))
    }

    pub fn provider_credentials_status(&self) -> Result<ProviderCredentialsStatusDto, AppError> {
        let (has_near_key, has_venice_key, has_surplus_key, mut configured_providers, provider_key_meta, has_og_wallet, secret_backing, credentials_locked, credentials_locked_reason) = {
            let g = lock_state(&self.credentials)?;
            let ids = g.configured_provider_ids();
            let meta = ids.iter().filter_map(|pid| g.provider_key_meta(pid).map(|m| (pid.clone(), m.clone()))).collect();
            (g.has_near_key(), g.has_venice_key(), g.has_surplus_key(), ids, meta, g.wallet_address_for_kind(WalletKind::OpenGradient).is_some(), Some(g.secret_backing_status().into()), g.is_locked(), g.locked_reason().map(str::to_string))
        };
        let og_st = opengradient::opengradient_service(self).suite_status(self.door_state.config().security_profile(), None);
        if !matches!(og_st.auth_kind, cloak_core::opengradient::OpenGradientAuthKind::None) && !configured_providers.iter().any(|p| p == "opengradient_private") {
            configured_providers.push("opengradient_private".into());
        }
        if has_og_wallet && !configured_providers.iter().any(|p| p == "opengradient_verified") {
            configured_providers.push("opengradient_verified".into());
        }
        let (near_path, tor_addr, cfg) = (locate_near_sidecar(), self.tor_manager.socks_addr(), self.door_state.config());
        let sender_sidecar_available = if cfg.firewall_snapshot.token_tor {
            self.cached_hyperv_ready_to_boot()
        } else {
            locate_sender_sidecar().is_some()
        };
        Ok(ProviderCredentialsStatusDto {
            has_near_key, has_venice_key, has_surplus_key, configured_providers, provider_key_meta,
            near_sidecar_available: near_path.is_some(), near_sidecar_path: near_path.map(|p| p.to_string_lossy().into_owned()),
            sender_sidecar_available, tor_socks_available: tor_addr.is_some(), tor_socks_addr: tor_addr.map(|a| a.to_string()),
            active_local_server_url: cfg.local_server_url.or_else(|| self.managed_llama.base_url()), secret_backing,
            credentials_locked, credentials_locked_reason,
        })
    }

    async fn ready_cloud_providers(&self) -> Result<Vec<DoorRoute>, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.effective_security_profile();
        if !profile.allows_any_cloud() { return Ok(Vec::new()); }
        let (has_near, has_venice, has_surplus, venice_w, surplus_w, tempo_addr) = {
            let g = lock_state(&self.credentials)?;
            (g.has_near_key(), g.has_venice_key(), g.has_surplus_key(), g.wallet_address_for_kind(WalletKind::Venice).is_some(),
             g.wallet_address_for_kind(WalletKind::Surplus).is_some(), g.wallet_address_for_kind(WalletKind::Tempo).map(str::to_string))
        };
        let mut ready = Vec::new();
        let token_ok = || funds::ensure_token_wallet(&cfg, self.vm_sender().is_some()).is_ok();
        if has_near && profile.allows_route(DoorRoute::Near) { ready.push(DoorRoute::Near); }
        if profile.allows_route(DoorRoute::Venice) && match cfg.venice_pays { VenicePays::Key => has_venice, VenicePays::Wallet => venice_w && token_ok() } { ready.push(DoorRoute::Venice); }
        if profile.allows_route(DoorRoute::Surplus) && (has_surplus || (surplus_w && token_ok())) { ready.push(DoorRoute::Surplus); }
        if let Some(addr) = tempo_addr && profile.allows_token_inference() && cfg.wallet_terms_accepted()
            && let Ok(s) = self.ensure_sender_client().await && let Ok(w) = s.read_tempo_balance(&addr, self.load_tempo_deposit()).await
            && (w.deposit_remaining_micro_usd > 0 || w.balance_micro_usd >= w.least_deposit_micro_usd)
        { ready.push(DoorRoute::Tempo); }
        if profile.allows_zkapi() && cfg.wallet_terms_accepted()
            && let Some(zk) = self.current_zkapi_client() && let Ok(w) = zk.read_wallet().await
            && matches!(w.state(), cloak_door::ZkApiState::Ready | cloak_door::ZkApiState::Settling)
        { ready.push(DoorRoute::Zkapi); }
        Ok(ready)
    }

    async fn smart_private_suggestions(&self) -> Result<Vec<SmartPrivateSuggestionDto>, AppError> {
        let (ready, profile) = (self.ready_cloud_providers().await?, self.door_state.config().effective_security_profile());
        Ok([SmartPrivatePreset::Coding, SmartPrivatePreset::Reasoning, SmartPrivatePreset::Fast].into_iter().map(|preset| {
            let first = self.door_state.smart_private_plan(preset, |r| ready.contains(&r)).first().copied();
            let fallback = match (profile, preset) { (SecurityProfile::AnonCloud, _) => DoorRoute::Zkapi, (_, SmartPrivatePreset::Reasoning) => DoorRoute::Near, _ => DoorRoute::Venice };
            SmartPrivateSuggestionDto { preset, route: first.unwrap_or(fallback), ready: first.is_some() }
        }).collect())
    }

    fn spawn_rag_watcher(rag_index: &Arc<Mutex<LocalFolderRagIndex>>, folders: Vec<cloak_core::RagFolderSummary>) -> Option<RagWatcher> {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rag = Arc::clone(rag_index);
        let _ = std::thread::Builder::new().name("cloak-rag-watcher".into()).spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut pending = HashSet::from([first]);
                while let Ok(more) = rx.recv_timeout(Duration::from_millis(350)) { pending.insert(more); }
                for id in pending { if let Ok(mut idx) = rag.lock() { let _ = idx.reindex_folder(&id); } }
            }
        });
        match RagWatcher::new(move |id, _| { let _ = tx.send(id); }) {
            Ok(mut w) => { for f in folders { let _ = w.watch_folder(&f.id, Path::new(&f.path)); } Some(w) }
            Err(e) => { session_log::note("folders", format!("could not watch the approved folders for changes: {e}")); None }
        }
    }

    pub fn list_rag_folders_internal(&self) -> Result<Vec<RagFolderDto>, AppError> {
        let (summaries, wg) = (lock_state(&self.rag_index)?.list_folders().map_err(logged("library", AppError::Rag))?, lock_state(&self.rag_watcher)?);
        Ok(summaries.into_iter().map(|s| { let w = wg.as_ref().is_some_and(|w| w.is_watching(&s.id)); RagFolderDto::from_core(s, w) }).collect())
    }
    pub fn add_rag_folder_internal(&self, path: &str) -> Result<RagFolderDto, AppError> {
        let trimmed = path.trim();
        if trimmed.is_empty() { return Err(AppError::InvalidInput("Choose a folder.".into())); }
        let summary = lock_state(&self.rag_index)?.add_and_index_folder(Path::new(trimmed)).map_err(logged("library", AppError::Rag))?;
        let mut wg = lock_state(&self.rag_watcher)?;
        if wg.is_none() { *wg = Self::spawn_rag_watcher(&self.rag_index, Vec::new()); }
        let watching = wg.as_mut().is_some_and(|w| w.watch_folder(&summary.id, Path::new(&summary.path)).is_ok());
        Ok(RagFolderDto::from_core(summary, watching))
    }
    fn restore_settings(&self) -> Result<(), AppError> {
        let _ = self.managed_llama.stop();
        let updated = self.door_state.update_config(|cfg| {
            let mut chat_models = std::mem::take(&mut cfg.chat_models);
            chat_models.remove(&DoorRoute::Near);
            let mut restored = CloakConfig {
                door_port: cfg.door_port, welcomed: cfg.welcomed, completed_coding_agent_quickstart: cfg.completed_coding_agent_quickstart,
                chat_models, project_profiles: std::mem::take(&mut cfg.project_profiles), wallet_terms_version: cfg.wallet_terms_version,
                wallet_terms_accepted_at: cfg.wallet_terms_accepted_at.take(), anon_funds_terms_version: cfg.anon_funds_terms_version,
                anon_funds_terms_accepted_at: cfg.anon_funds_terms_accepted_at.take(), spend_policy: cfg.spend_policy.clone(),
                quick_bar_shortcut: cfg.quick_bar_shortcut.take(), offline_data_levels: std::mem::take(&mut cfg.offline_data_levels),
                deposit_expires: cfg.deposit_expires, venice_pays: cfg.venice_pays,
                surplus_uncertain_payment: cfg.surplus_uncertain_payment.take(), venice_uncertain_top_up: cfg.venice_uncertain_top_up.take(),
                ..CloakConfig::default()
            };
            restored.firewall_snapshot.spend_guard_enabled = restored.spend_policy.enabled;
            *cfg = restored;
        });
        self.point_local_upstream()?;
        self.save_config_and_sync(&updated)
    }
    fn forget_rag_folders(&self) -> Result<(), AppError> {
        for f in self.list_rag_folders_internal()? { self.remove_rag_folder_internal(&f.id)?; }
        Ok(())
    }
    pub fn remove_rag_folder_internal(&self, folder_id: &str) -> Result<bool, AppError> {
        self.workspace_runs.invalidate();
        if let Ok(mut wg) = self.rag_watcher.lock() && let Some(w) = wg.as_mut() { w.unwatch_folder(folder_id); }
        lock_state(&self.rag_index)?.remove_folder(folder_id).map_err(logged("library", AppError::Rag))
    }
    pub fn reindex_rag_folder_internal(&self, folder_id: &str) -> Result<RagFolderDto, AppError> {
        let s = lock_state(&self.rag_index)?.reindex_folder(folder_id).map_err(logged("library", AppError::Rag))?;
        let watching = self.rag_watcher.lock().ok().is_some_and(|g| g.as_ref().is_some_and(|w| w.is_watching(&s.id)));
        Ok(RagFolderDto::from_core(s, watching))
    }
    pub fn rag_index_size_internal(&self) -> Result<RagIndexSize, AppError> { lock_state(&self.rag_index)?.index_size().map_err(logged("library", AppError::Rag)) }
    pub fn clear_rag_index_internal(&self) -> Result<RagIndexSize, AppError> {
        self.workspace_runs.invalidate();
        let mut g = lock_state(&self.rag_index)?;
        g.clear().map_err(logged("library", AppError::Rag))?;
        g.index_size().map_err(logged("library", AppError::Rag))
    }
    pub async fn embed_query_if_ready(&self, query: &str) -> Option<Vec<f32>> {
        let base = self.managed_llama.status().base_url.or_else(|| self.door_state.config().local_server_url.clone())?;
        let raw = tokio::time::timeout(Duration::from_millis(1200), LocalLoopbackClient::new(base).ok()?.embeddings(&serde_json::to_vec(&json!({ "input": query })).ok()?)).await.ok()?.ok()?;
        let vec: Vec<f32> = serde_json::from_slice::<Value>(&raw).ok()?.get("data")?.as_array()?.first()?.get("embedding")?.as_array()?.iter().filter_map(|v| v.as_f64().map(|f| f as f32)).collect();
        (!vec.is_empty()).then_some(vec)
    }
    pub fn search_rag_scoped(&self, query: &str, limit: usize, approved_folders: Option<&[String]>) -> Result<Vec<cloak_core::RagHit>, AppError> {
        let guard = lock_state(&self.rag_index)?;
        let Some(folders) = approved_folders else { return guard.hybrid_search(None, query, None, limit).map_err(|e| AppError::Rag(e.to_string())); };
        let norm = |s: &str| s.trim().trim_end_matches(['/', '\\']).replace('\\', "/").to_ascii_lowercase();
        let wanted: HashSet<String> = folders.iter().map(|f| norm(f)).collect();
        let allowed: HashSet<String> = guard.list_folders().map_err(logged("library", AppError::Rag))?.into_iter()
            .filter(|f| wanted.contains(&norm(&f.id)) || wanted.contains(&norm(&f.path))).map(|f| f.id).collect();
        if allowed.is_empty() { return Ok(Vec::new()); }
        let mut hits = guard.hybrid_search(None, query, None, limit.saturating_mul(4).max(16)).map_err(|e| AppError::Rag(e.to_string()))?;
        hits.retain(|h| allowed.contains(&h.folder_id));
        hits.truncate(limit);
        Ok(hits)
    }

    fn key_fingerprint_for(&self, app_id: Uuid) -> String {
        self.persisted_apps.lock().ok().and_then(|g| g.iter().find(|r| r.id == app_id).map(|r| format_key_fingerprint(&r.key_sha256_hex))).unwrap_or_else(|| "cloak-•••".into())
    }
    pub fn list_connected_apps_dto(&self) -> Vec<ConnectedAppDto> {
        let (cfg, spend) = (self.door_state.config(), self.door_state.spend_snapshot());
        self.door_state.list_apps().iter().map(|a| ConnectedAppDto::from_core(a, self.key_fingerprint_for(a.id), cfg.default_route, cfg.security_profile(), cfg.smart_auto_failover, spend.spend_summary_for(a.id))).collect()
    }
    pub fn create_connected_app_internal(&self, display_name: String) -> Result<CreatedAppResponse, AppError> {
        let one_time_api_key = generate_app_api_key();
        let record = ConnectedAppRecord::new(display_name, &one_time_api_key);
        let (core_dto, fp) = (record.to_dto(), format_key_fingerprint(&record.key_sha256_hex));
        {
            let mut g = lock_state(&self.persisted_apps)?;
            let mut next = g.clone();
            next.push(record.clone());
            self.save_apps_snapshot(&next)?;
            *g = next;
        }
        self.door_state.insert_app_record(record);
        self.door_nudge.notify_one();
        self.emit_apps_changed();
        let cfg = self.door_state.config();
        Ok(CreatedAppResponse { app: ConnectedAppDto::from_core(&core_dto, fp, cfg.default_route, cfg.security_profile(), cfg.smart_auto_failover, Default::default()), one_time_api_key })
    }
    pub fn remove_connected_app_internal(&self, app_id: Uuid) -> Result<bool, AppError> {
        let mut g = lock_state(&self.persisted_apps)?;
        let mut next = g.clone();
        let removed_store = { let n = next.len(); next.retain(|r| r.id != app_id); next.len() < n };
        let in_door = self.door_state.list_apps().iter().any(|a| a.id == app_id);
        if !removed_store && !in_door { return Ok(false); }
        self.save_apps_snapshot(&next)?;
        *g = next;
        drop(g);
        let _ = self.door_state.remove_app(app_id);
        if let Ok(mut links) = self.tool_app_links.lock() { links.retain(|_, v| *v != app_id); }
        self.door_nudge.notify_one();
        self.emit_apps_changed();
        Ok(true)
    }
    fn update_app_policy(&self, app_id: Uuid, change: impl FnOnce(&mut ConnectedAppPolicy)) -> Result<(), AppError> {
        let mut g = lock_state(&self.persisted_apps)?;
        let mut records = g.clone();
        let rec = records.iter_mut().find(|r| r.id == app_id).ok_or_else(|| AppError::NotFound("That app isn't connected anymore.".into()))?;
        change(&mut rec.policy);
        let policy = rec.policy.clone();
        self.save_apps_snapshot(&records)?;
        *g = records;
        self.door_state.set_app_policy(app_id, policy);
        self.door_nudge.notify_one();
        self.sync_prime_agent_if_wired(&self.door_state.config());
        self.emit_apps_changed();
        Ok(())
    }
    fn remove_apps_matching_tool(&self, tool_id: &str, tool_name: &str) -> Result<bool, AppError> {
        let linked = self.tool_app_links.lock().ok().and_then(|mut m| m.remove(tool_id));
        let mut ids: Vec<Uuid> = self.door_state.list_apps().into_iter().filter(|a| a.name == tool_name).map(|a| a.id).collect();
        if let Some(id) = linked && !ids.contains(&id) { ids.push(id); }
        let mut removed = false;
        for id in ids { removed |= self.remove_connected_app_internal(id)?; }
        Ok(removed)
    }
    fn record_ui_activity(&self, entry: ActivityEntryDto) {
        if let Ok(mut g) = self.ui_activity.lock() { g.insert(0, entry); g.truncate(MAX_UI_ACTIVITY_ENTRIES); }
        self.emit_activity_changed();
    }
    pub fn merged_recent_activity(&self) -> Vec<ActivityEntryDto> {
        let (receipts, mut combined) = (self.door_state.all_spend_receipts(), Vec::new());
        let mut used = vec![false; receipts.len()];
        for e in self.door_state.list_recent_activity() {
            let mut dto = ActivityEntryDto::from(e.clone());
            if e.stage != "blocked" && e.app_id.is_some()
                && let Some((idx, r)) = receipts.iter().enumerate().filter(|(i, r)| {
                    !used[*i] && r.app_id == e.app_id && matches!(r.status, cloak_core::SpendReceiptStatus::Settled | cloak_core::SpendReceiptStatus::Ambiguous | cloak_core::SpendReceiptStatus::Reserved)
                        && (if e.route == DoorRoute::Tempo { r.provider == "boundless" } else { r.provider == e.route.as_str() }) && (e.timestamp - r.timestamp).num_seconds().abs() <= 180
                }).min_by_key(|(_, r)| (e.timestamp - r.timestamp).num_seconds().abs())
            { used[idx] = true; dto.cost_micro_usd = r.actual_charge_micro_usd.unwrap_or(r.authorized_max_micro_usd); }
            combined.push(dto);
        }
        if let Ok(g) = self.ui_activity.lock() { combined.extend(g.iter().cloned()); }
        combined.sort_by(|a, b| platform_io::cmp_rfc3339_desc(&a.timestamp, &b.timestamp));
        combined.truncate(cloak_door::MAX_ACTIVITY_ENTRIES);
        combined
    }
    pub fn scrub_text(&self, text: &str, mask_entities: bool) -> ScrubPreviewResult {
        scrub_with_cloak_core(text, mask_entities, &self.door_state.config().effective_private_words(None))
    }
    pub fn wire_coding_tool_internal(&self, tool_id: &str) -> Result<WireOutcome, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id).ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".into()))?;
        let (base_url, openai_base_url) = (format!("http://127.0.0.1:{}", self.door_port()), format!("http://127.0.0.1:{}/v1", self.door_port()));
        let detected = LocalToolDetector::detect_installed(&self.home_dir, &base_url, &openai_base_url, None, true).into_iter().find(|t| t.id == spec.id)
            .unwrap_or_else(|| DetectedCodingTool { id: spec.id.into(), name: spec.name.into(), path: spec.binaries.first().copied().unwrap_or(spec.id).into(), wired: false, wsl: false });
        let one_time_api_key = generate_app_api_key();
        let mut record = ConnectedAppRecord::new(spec.name, &one_time_api_key);
        let pin_store = cloak_core::PinnedArtifactStore::open(&self.data_dir);
        let active_spec = pin_store.data.active_artifact_id.as_deref().and_then(|id| pin_store.export_connected_app_spec(id));
        let prime_profile = (spec.id == "prime-agent").then(|| self.current_prime_model_profile(&self.door_state.config()));
        let outcome = AgentAutoWirer::wire_with_all_options(&detected, &base_url, &openai_base_url, &one_time_api_key, &self.home_dir, Some(&self.backups_dir()), TargetShell::current(), active_spec.as_ref(), prime_profile.as_ref()).map_err(logged("apps", AppError::AgentWire))?;
        // Host wiring owns the native installation. A separate WSL2 entry is managed manually.
        let linked = self.tool_app_links.lock().ok().and_then(|m| m.get(spec.id).copied());
        let old_ids: Vec<Uuid> = {
            let mut g = lock_state(&self.persisted_apps)?;
            if let Some(prev) = g.iter().find(|r| Some(r.id) == linked || r.name == spec.name) {
                record.policy = prev.policy.clone();
            }
            let mut old: Vec<Uuid> = g.iter().filter(|r| r.name == spec.name || Some(r.id) == linked).map(|r| r.id).collect();
            for a in self.door_state.list_apps() { if a.name == spec.name && !old.contains(&a.id) { old.push(a.id); } }
            let mut next = g.clone();
            next.retain(|r| !old.contains(&r.id));
            next.push(record.clone());
            if let Err(err) = self.save_apps_snapshot(&next) {
                let _ = AgentAutoWirer::unwire(spec.id, &self.home_dir, Some(&self.backups_dir()));
                return Err(err);
            }
            *g = next;
            old
        };
        for id in old_ids { let _ = self.door_state.remove_app(id); }
        let new_id = record.id;
        self.door_state.insert_app_record(record);
        if let Ok(mut links) = self.tool_app_links.lock() { links.insert(spec.id.into(), new_id); }
        self.door_nudge.notify_one();
        self.emit_apps_changed();
        Ok(outcome)
    }
    pub fn unwire_coding_tool_internal(&self, tool_id: &str) -> Result<bool, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id).ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".into()))?;
        let restored = AgentAutoWirer::unwire(spec.id, &self.home_dir, Some(&self.backups_dir())).map_err(logged("apps", AppError::AgentWire))?;
        let removed = self.remove_apps_matching_tool(spec.id, spec.name)?;
        Ok(restored || removed)
    }
    pub fn wire_tool_context_mcp_internal(&self, tool_id: &str) -> Result<ContextMcpWireOutcome, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id).ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".into()))?;
        let mcp_url = format!("http://127.0.0.1:{}/v1/context/mcp", self.door_port());
        let existing_key = AgentAutoWirer::wired_api_key(spec.id, &self.home_dir).filter(|k| {
            self.persisted_apps.lock().ok().is_some_and(|apps| apps.iter().any(|r| r.matches_key(k)))
        });
        let api_key = match existing_key {
            Some(k) => k,
            None => {
                let created = self.create_connected_app_internal(spec.name.into())?;
                if let Ok(id) = Uuid::parse_str(&created.app.id) && let Ok(mut links) = self.tool_app_links.lock() { links.insert(spec.id.into(), id); }
                created.one_time_api_key
            }
        };
        let out = AgentAutoWirer::wire_context_mcp(spec.id, spec.name, &mcp_url, &api_key, &self.home_dir, Some(&self.backups_dir())).map_err(logged("apps", AppError::AgentWire))?;
        self.emit_apps_changed();
        Ok(out)
    }
    pub fn unwire_tool_context_mcp_internal(&self, tool_id: &str) -> Result<bool, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id).ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".into()))?;
        let changed = AgentAutoWirer::unwire_context_mcp(spec.id, &self.home_dir, Some(&self.backups_dir())).map_err(logged("apps", AppError::AgentWire))?;
        self.emit_apps_changed();
        Ok(changed)
    }
    pub fn hermes_status_internal(&self) -> cloak_core::HermesInstallationStatus {
        let port = self.door_port();
        cloak_core::detect_hermes_installation(&self.home_dir, &format!("http://127.0.0.1:{port}/v1"), &format!("http://127.0.0.1:{port}/v1/context/mcp"), None, true)
    }
    pub fn wire_hermes_privacy_internal(&self, options: cloak_core::HermesWireOptions) -> Result<cloak_core::HermesWireOutcome, AppError> {
        let port = self.door_port();
        let (base_url, openai_base_url, mcp_url) = (format!("http://127.0.0.1:{port}"), format!("http://127.0.0.1:{port}/v1"), format!("http://127.0.0.1:{port}/v1/context/mcp"));
        let existing_key = cloak_core::wired_hermes_api_key_for_profile(options.profile_name.as_deref(), &self.home_dir)
            .or_else(|| cloak_core::wired_hermes_api_key(&self.home_dir))
            .filter(|k| {
                !k.is_empty()
                    && self
                        .persisted_apps
                        .lock()
                        .ok()
                        .is_some_and(|apps| apps.iter().any(|r| r.name == "Hermes" && r.matches_key(k)))
            });
        let api_key = match existing_key {
            Some(k) => k,
            None => {
                let prev_policy = self
                    .persisted_apps
                    .lock()
                    .ok()
                    .and_then(|apps| apps.iter().find(|r| r.name == "Hermes").map(|r| r.policy.clone()));
                let _ = self.remove_apps_matching_tool("hermes", "Hermes")?;
                let created = self.create_connected_app_internal("Hermes".into())?;
                if let Ok(id) = Uuid::parse_str(&created.app.id) {
                    if let Some(policy) = prev_policy {
                        let _ = self.update_app_policy(id, |p| *p = policy);
                    }
                    if let Ok(mut links) = self.tool_app_links.lock() {
                        links.insert("hermes".into(), id);
                    }
                }
                created.one_time_api_key
            }
        };
        let pin_store = cloak_core::PinnedArtifactStore::open(&self.data_dir);
        let active_spec = pin_store.data.active_artifact_id.as_deref().and_then(|id| pin_store.export_connected_app_spec(id));
        let out = cloak_core::wire_hermes(
            &options,
            &base_url,
            &openai_base_url,
            &mcp_url,
            &api_key,
            &self.home_dir,
            Some(&self.backups_dir()),
            cloak_core::TargetShell::current(),
            active_spec.as_ref(),
        )
        .map_err(logged("apps", AppError::AgentWire))?;
        self.emit_apps_changed();
        Ok(out)
    }
    pub fn unwire_hermes_privacy_internal(&self, profile_name: Option<String>) -> Result<bool, AppError> {
        let restored = cloak_core::unwire_hermes(profile_name.as_deref(), &self.home_dir, Some(&self.backups_dir())).map_err(logged("apps", AppError::AgentWire))?;
        let still_wired_elsewhere = cloak_core::wired_hermes_api_key(&self.home_dir).is_some();
        let removed = if still_wired_elsewhere { false } else { self.remove_apps_matching_tool("hermes", "Hermes")? };
        self.emit_apps_changed();
        Ok(restored || removed)
    }
    pub fn audit_hermes_cloud_migration_internal(&self, profile_name: Option<String>) -> cloak_core::HermesCloudAuditReport {
        cloak_core::audit_hermes_profile_for_cloud(profile_name.as_deref(), &self.home_dir)
    }
    pub fn export_hermes_cloud_bundle_internal(&self, profile_name: Option<String>, mask_pii: bool) -> Result<cloak_core::HermesCloudBundleExport, AppError> {
        let pname = profile_name.as_deref().unwrap_or("default");
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let out_dir = self.data_dir.join("hermes-cloud-bundles").join(format!("hermes-cloud-bundle-{pname}-{stamp}"));
        let words = cloak_core::PrivacyShieldPolicy::parse_private_terms(&self.door_state.config().private_words);
        cloak_core::export_hermes_cloud_migration_bundle(profile_name.as_deref(), &self.home_dir, &out_dir, mask_pii, &words)
            .map_err(logged("apps", AppError::AgentWire))
    }
    pub fn hermes_remote_mcp_status_internal(&self) -> cloak_core::HermesRemoteMcpStatus {
        let cfg = self.door_state.config();
        cloak_core::hermes_remote_mcp_status(&self.data_dir, cfg.security_profile(), cfg.offline_session_enforced)
    }
    pub fn create_hermes_remote_mcp_lease_internal(&self, opts: cloak_core::RemoteMcpLeaseOptions) -> Result<cloak_core::RemoteMcpCreateOutcome, AppError> {
        let cfg = self.door_state.config();
        cloak_core::create_remote_mcp_lease(&self.data_dir, self.door_port(), &opts, cfg.security_profile(), cfg.offline_session_enforced)
            .map_err(logged("apps", AppError::AgentWire))
    }
    pub fn revoke_hermes_remote_mcp_lease_internal(&self, lease_id: Option<String>) -> Result<usize, AppError> {
        cloak_core::revoke_hermes_remote_mcp_lease(&self.data_dir, lease_id.as_deref()).map_err(logged("apps", AppError::AgentWire))
    }

    pub async fn compute_wallet_balances(&self) -> Result<ChainBalanceSummaryDto, AppError> {
        let (cfg, (mut addrs, has_near, has_venice)) = (self.door_state.config(), {
            let g = lock_state(&self.credentials)?;
            (ChainWalletAddresses {
                arc: g.wallet_address_for_kind(WalletKind::Arc).map(str::to_string),
                base: g.wallet_address_for_kind(WalletKind::Venice).map(str::to_string),
                tempo: g.wallet_address_for_kind(WalletKind::Tempo).map(str::to_string), ethereum: None,
            }, g.has_near_key(), g.has_venice_key())
        });
        let profile = cfg.security_profile();
        let mut inputs = ChainBalanceInputs { profile, venice_key_saved: has_venice, venice_uses_key: cfg.venice_pays == VenicePays::Key, near_key_saved: has_near, ..Default::default() };
        if profile == SecurityProfile::LocalOnly || cfg.offline_session_enforced || !cfg.wallet_terms_accepted() {
            return Ok(ChainBalanceSummaryDto::from_core(ChainBalanceSummary::compute(&inputs), &addrs));
        }
        use cloak_core::ChainId; let mut unavail: Vec<(ChainId, String)> = Vec::new();
        if profile.allows_token_inference() && (addrs.base.is_some() || addrs.tempo.is_some() || addrs.arc.is_some()) {
            match self.ensure_sender_client().await {
                Ok(sender) => {
                    if let Some(ref a) = addrs.tempo {
                        let _tempo_lock = self.tempo_gate.lock().await;
                        let dep = self.load_tempo_deposit();
                        match sender.read_tempo_balance(a, dep.clone()).await {
                            Ok(s) => { inputs.boundless_wallet_micro_usd = s.balance_micro_usd; inputs.boundless_deposit_micro_usd = s.deposit_remaining_micro_usd; if s.deposit_gone && let Some(prev) = &dep { self.forget_tempo_deposit_if_unchanged(prev); } }
                            Err(e) => unavail.push((ChainId::Tempo, e.message)),
                        }
                    }
                    if let Some(ref a) = addrs.base { match sender.read_venice_base_balance(a).await { Ok(m) => inputs.venice_wallet_micro_usd = m, Err(e) => unavail.push((ChainId::Base, e.message)) } }
                    if let Some(ref a) = addrs.arc { match sender.read_arc_balance(a).await { Ok(s) => inputs.arc_bridge_micro_usd = s.erc20_micro_usd, Err(e) => unavail.push((ChainId::Arc, e.message)) } }
                }
                Err(e) => for (opt, id) in [(&addrs.tempo, ChainId::Tempo), (&addrs.base, ChainId::Base), (&addrs.arc, ChainId::Arc)] { if opt.is_some() { unavail.push((id, e.to_string())); } },
            }
        }
        if profile.allows_zkapi() && let Some(zk) = self.current_zkapi_client() {
            match zk.read_wallet().await {
                Ok(w) if w.funding.eth_balance.parse::<u128>().is_ok() => { inputs.zkapi_private_gwei = w.withdrawal.private_balance; inputs.zkapi_funding_wei = w.funding.eth_balance.parse().unwrap_or(0); if is_valid_evm_address(&w.funding.address) { addrs.ethereum = Some(w.funding.address); } }
                Ok(_) => unavail.push((ChainId::Ethereum, "Could not parse zkAPI ETH balance.".into())),
                Err(e) => unavail.push((ChainId::Ethereum, e.message)),
            }
        }
        let mut out = ChainBalanceSummaryDto::from_core(ChainBalanceSummary::compute(&inputs), &addrs);
        for (id, err) in unavail { out.mark_unavailable(id, err); }
        Ok(out)
    }

    pub async fn quote_chain_bridge_internal(&self, req: BridgeQuoteRequestDto) -> Result<BridgeQuoteDto, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();
        if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Cross-rail bridging is disabled while Offline Session is enabled.".into())); }
        if profile != SecurityProfile::PrivateCloud { return Err(AppError::SecurityProfileBlocked(CrossRailBridgeViolation::ProfileBlocked(profile).to_string())); }
        if req.origin == req.destination { return Err(AppError::InvalidInput(CrossRailBridgeViolation::SameChain(req.origin).to_string())); }
        if cfg.spend_policy.enabled && let Some(net) = [req.origin.network_id(), req.destination.network_id()].into_iter().find(|n| !cfg.spend_policy.allowed_networks.contains(n)) {
            return Err(AppError::SecurityProfileBlocked(CrossRailBridgeViolation::NetworkBlocked(net).to_string()));
        }
        let amount_atomic = req.origin.parse_atomic_amount(&req.amount_text).ok_or_else(|| AppError::InvalidInput(format!("Enter a valid positive {} amount.", req.origin.symbol())))?;
        let custom = req.custom_recipient.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if custom.as_deref().is_some_and(|c| !is_valid_evm_address(c)) { return Err(AppError::InvalidInput(CrossRailBridgeViolation::InvalidRecipient.to_string())); }
        let (origin_opt, dest_opt) = {
            let g = lock_state(&self.credentials)?;
            let addr = |a| wallet_kind_for_asset(a).and_then(|k| g.wallet_address_for_kind(k)).map(str::to_string);
            (addr(req.origin), addr(req.destination))
        };
        let zkapi_eth = if req.origin == BridgeAsset::EthereumEth || (req.destination == BridgeAsset::EthereumEth && custom.is_none()) {
            match self.current_zkapi_client() { Some(zk) => zk.read_wallet().await.ok().map(|w| w.funding.address).filter(|a| is_valid_evm_address(a)), None => None }
        } else { None };
        let origin_addr = match req.origin {
            BridgeAsset::EthereumEth => zkapi_eth.clone().ok_or_else(|| AppError::Bridge("Bridging from ETH uses your zkAPI funding wallet. Start the Sealed VM in Private Cloud first.".into()))?,
            _ => origin_opt.ok_or_else(|| missing_bridge_wallet(req.origin))?,
        };
        let recipient = if let Some(c) = custom { c }
            else if req.destination == BridgeAsset::EthereumEth { zkapi_eth.ok_or_else(|| AppError::Bridge("Start the Sealed VM in Private Cloud, or enter a custom Ethereum address.".into()))? }
            else { dest_opt.ok_or_else(|| AppError::Bridge(format!("Create or open your {} wallet in Private Cloud first, or enter a custom address.", req.destination.short_label())))? };
        let quote = self.ensure_sender_client().await?.relay_quote(req.origin, req.destination, &origin_addr, &recipient, &amount_atomic).await.map_err(bridge_err)?;
        CrossRailBridgePolicy::validate(profile, &cfg.spend_policy, req.origin, req.destination, &recipient, &quote).map_err(|v| AppError::Bridge(v.to_string()))?;
        let dto = BridgeQuoteDto::from_core(req.origin, req.destination, &quote);
        let mut cache = lock_state(&self.cached_bridge_quotes)?;
        cache.retain(|_, q| q.cached_at.elapsed() < BRIDGE_QUOTE_TTL);
        while cache.len() >= 32 {
            let Some(oldest) = cache.iter().min_by_key(|(_, q)| q.cached_at).map(|(k, _)| k.clone()) else { break; };
            cache.remove(&oldest);
        }
        cache.insert(dto.request_id.clone(), CachedBridgeQuote { origin: req.origin, destination: req.destination, recipient, quote, fee_usd: dto.fee_usd.clone(), amount_micros: req.origin.parse_stablecoin_micros(&req.amount_text), cached_at: Instant::now() });
        Ok(dto)
    }

    fn validate_cached_bridge_quote(
        &self,
        req: &BridgeExecuteRequestDto,
        consume: bool,
    ) -> Result<(CachedBridgeQuote, CloakConfig, WalletKind, u64), AppError> {
        let cfg = self.door_state.config();
        funds::ensure_wallet_terms(&cfg)?;
        if cfg.offline_session_enforced {
            return Err(AppError::SecurityProfileBlocked(
                "Cross-rail bridging is disabled while Offline Session is enabled.".into(),
            ));
        }
        let trimmed_id = req.request_id.trim();
        if !is_valid_relay_request_id(trimmed_id) {
            return Err(AppError::InvalidInput(BAD_QUOTE_WORDS.into()));
        }
        let cached = {
            let mut cache = lock_state(&self.cached_bridge_quotes)?;
            if consume {
                cache.remove(trimmed_id)
            } else {
                cache.get(trimmed_id).cloned()
            }
        }
        .filter(|q| q.cached_at.elapsed() < BRIDGE_QUOTE_TTL)
        .ok_or_else(|| {
            AppError::Bridge("This quote expired or was already used. Get a new quote.".into())
        })?;
        if cached.origin != req.quote.origin || cached.destination != req.quote.destination {
            return Err(AppError::Bridge(
                "The networks changed after this quote. Get a new quote.".into(),
            ));
        }
        if req
            .quote
            .custom_recipient
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|c| !c.eq_ignore_ascii_case(&cached.recipient))
        {
            return Err(AppError::Bridge(
                "The recipient changed after this quote. Get a new quote.".into(),
            ));
        }
        if let Some(req_micros) = req.quote.origin.parse_stablecoin_micros(&req.quote.amount_text)
            && cached.amount_micros.is_some_and(|cm| cm != req_micros)
        {
            return Err(AppError::Bridge(
                "The amount changed after this quote. Get a new quote.".into(),
            ));
        }
        CrossRailBridgePolicy::validate(
            cfg.security_profile(),
            &cfg.spend_policy,
            cached.origin,
            cached.destination,
            &cached.recipient,
            &cached.quote,
        )
        .map_err(|v| AppError::SecurityProfileBlocked(v.to_string()))?;
        let origin_kind = wallet_kind_for_asset(cached.origin).ok_or_else(|| {
            AppError::Bridge(
                "Bridging from ETH isn't available on Windows yet. Choose another network to send from."
                    .into(),
            )
        })?;
        let amount_micros = cached
            .amount_micros
            .or_else(|| cached.origin.parse_stablecoin_micros(&req.quote.amount_text))
            .ok_or_else(|| {
                AppError::InvalidInput("Bridge amount must be a positive stablecoin value.".into())
            })?;
        if let Some(err) = lock_state(&self.bridge_journal)?.corruption_error() {
            return Err(AppError::Storage(err.into()));
        }
        Ok((cached, cfg, origin_kind, amount_micros))
    }

    pub fn preflight_chain_bridge_prompt(&self, req: &BridgeExecuteRequestDto) -> Result<String, AppError> {
        let (cached, _, origin_kind, _) = self.validate_cached_bridge_quote(req, false)?;
        if lock_state(&self.credentials)?.wallet_private_key_for_kind(origin_kind).is_none() {
            return Err(missing_bridge_wallet(cached.origin));
        }
        Ok(format!(
            "Confirm it's you to bridge {} {} from {} to {} for {}.",
            cached.quote.amount_in_formatted,
            cached.quote.amount_in_symbol,
            cached.origin.short_label(),
            cached.destination.short_label(),
            cached.recipient
        ))
    }

    pub async fn execute_chain_bridge_internal(&self, req: BridgeExecuteRequestDto) -> Result<BridgeTransferRecordDto, AppError> {
        let (cached, cfg, origin_kind, amount_micros) =
            self.validate_cached_bridge_quote(&req, true)?;
        let profile = cfg.security_profile();
        let _tempo_lock = if cached.origin == BridgeAsset::TempoUsdce { Some(self.tempo_gate.lock().await) } else { None };
        let key = Zeroizing::new(lock_state(&self.credentials)?.wallet_private_key_for_kind(origin_kind).map(str::to_string).ok_or_else(|| missing_bridge_wallet(cached.origin))?);
        let make_bridge_record = |origin_tx_hash: Option<String>, status: String, now: chrono::DateTime<Utc>| BridgeTransferRecord {
            request_id: cached.quote.request_id.clone(), origin: cached.origin, destination: cached.destination,
            amount_in_formatted: cached.quote.amount_in_formatted.clone(), amount_in_symbol: cached.quote.amount_in_symbol.clone(),
            amount_out_formatted: cached.quote.amount_out_formatted.clone(), amount_out_symbol: cached.quote.amount_out_symbol.clone(),
            recipient: cached.recipient.clone(), deposit_address: cached.quote.deposit_address.clone(), origin_tx_hash,
            destination_tx_hash: None, status, created_at: now, updated_at: now,
            gasless_permit: matches!(cached.quote.execution_kind, BridgeExecutionKind::BaseEip3009Permit),
        };
        let execution = match self.ensure_sender_client().await?.execute_validated_bridge(profile, &cfg.spend_policy, cached.origin, cached.destination, &cached.recipient, &cached.quote, &key, amount_micros).await {
            Ok(ok) => { drop(key); ok }
            Err(err) => {
                drop(key);
                if matches!(err.code, "bridge_policy_blocked" | "invalid_request_error" | "sender_no_turn" | "sender_spawn_failed" | "sender_boot_failed" | "sender_sidecar_unavailable") { return Err(bridge_err(err)); }
                let rec = make_bridge_record(extract_tx_hash_hex(&err.detail).or_else(|| extract_tx_hash_hex(&err.message)), "pending".into(), Utc::now());
                if let Ok(mut j) = self.bridge_journal.lock() { let _ = j.record(rec.clone()); }
                if let Ok(mut fees) = self.bridge_fee_cache.lock() { fees.insert(rec.request_id, cached.fee_usd); }
                note_failure("bridge", &err);
                return Err(AppError::Bridge(format!("{} Saved as pending in Bridge History so you can refresh its status.", err.message)));
            }
        };
        let (now, (origin_tx_hash, status)) = (Utc::now(), match execution { ValidatedBridgeExecution::Deposit(r) => (Some(r.tx_hash), "pending".into()), ValidatedBridgeExecution::Permit(r) => (None, normalize_bridge_status(&r.status)) });
        let record = make_bridge_record(origin_tx_hash, status, now);
        lock_state(&self.bridge_journal)?.record(record.clone()).map_err(|_| AppError::Storage("The bridge was sent, but Cloak couldn't save it in your history. Check free space.".into()))?;
        if let Ok(mut fees) = self.bridge_fee_cache.lock() { fees.insert(record.request_id.clone(), cached.fee_usd.clone()); }
        let dto = BridgeTransferRecordDto::from_core(&record, Some(cached.fee_usd));
        self.record_ui_activity(ActivityEntryDto {
            id: Uuid::new_v4().to_string(), timestamp: now.to_rfc3339(), app_name: "Cross-Rail Bridge".into(), route: DoorRoute::Tempo, model: "Relay.link".into(),
            status: "allowed".into(), secrets_blocked: 0, entities_masked: 0, secret_kinds: Vec::new(), cost_micro_usd: 0, summary: dto.summary.clone(),
            destination_host: "api.relay.link".into(), privacy_mode: if record.gasless_permit { "Gasless EIP-3009 permit" } else { "Validated Relay deposit" }.into(),
            signature_status: None, redacted_wire_preview: format!("Bridge intent {} submitted (signing key remained strictly local).", record.request_id),
            prompt_tokens: None, completion_tokens: None, cached_prompt_tokens: None, cache_write_tokens: None,
        });
        Ok(dto)
    }

    pub fn list_bridge_transfers_internal(&self) -> Result<Vec<BridgeTransferRecordDto>, AppError> {
        let (journal, fees) = (lock_state(&self.bridge_journal)?, lock_state(&self.bridge_fee_cache)?);
        Ok(journal.records().iter().map(|r| BridgeTransferRecordDto::from_core(r, fees.get(&r.request_id).cloned())).collect())
    }
    pub async fn refresh_bridge_transfer_status_internal(&self, request_id: &str) -> Result<BridgeTransferRecordDto, AppError> {
        const MISSING: &str = "Couldn't find this bridge transfer.";
        let cfg = self.door_state.config();
        if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Bridge status refresh is disabled while Offline Session is enabled.".into())); }
        funds::ensure_token_wallet(&cfg, self.vm_sender().is_some())?;
        let trimmed = request_id.trim();
        if !is_valid_relay_request_id(trimmed) { return Err(AppError::InvalidInput(MISSING.into())); }
        {
            let j = lock_state(&self.bridge_journal)?;
            if let Some(err) = j.corruption_error() { return Err(AppError::Storage(err.into())); }
            if j.get(trimmed).is_none() { return Err(AppError::NotFound(MISSING.into())); }
        }
        let status = self.ensure_sender_client().await?.relay_status(trimmed).await.map_err(bridge_err)?;
        let updated = lock_state(&self.bridge_journal)?.update_status(trimmed, &normalize_bridge_status(&status.status), status.in_tx_hashes.first().cloned(), status.tx_hashes.first().cloned())
            .map_err(|_| AppError::Storage("Couldn't save this transfer's status. Check free space, then try again.".into()))?.ok_or_else(|| AppError::NotFound(MISSING.into()))?;
        Ok(BridgeTransferRecordDto::from_core(&updated, self.bridge_fee_cache.lock().ok().and_then(|m| m.get(trimmed).cloned())))
    }

    fn list_gguf_catalog_with_overrides(&self, overrides: &UserModelOverridesReport) -> Result<GgufCatalogSnapshotDto, AppError> {
        let models_dir = default_models_dir(&self.data_dir);
        let installed = scan_installed_models(&models_dir, None).map_err(logged("model", AppError::Model))?;
        let (llama_status, llama_path, mem_gb) = (self.managed_llama.status(), locate_llama_server(), detect_system_memory_gib());
        let mut active_downloads: Vec<String> = self.downloads.lock().ok().map(|g| g.keys().cloned().collect()).unwrap_or_default();
        active_downloads.sort();
        let pinned_ids: HashSet<String> = self.pinned_model_ids_internal().into_iter().collect();
        let specs: Vec<_> = installed.iter().map(|m| m.spec.clone()).collect();
        let rec_ids: HashSet<String> = recommended_for_hardware(&specs, mem_gb.unwrap_or(16).saturating_mul(1_073_741_824), u32::MAX).into_iter().map(|m| m.id).collect();
        let mut models: Vec<GgufModelStatusDto> = installed.iter().map(|st| {
            let mut dto = GgufModelStatusDto::from(st);
            dto.pinned = pinned_ids.contains(&dto.id);
            dto.hardware_recommended = rec_ids.contains(&dto.id);
            dto.gguf_capabilities = extract_gguf_capabilities(st.weights_path.as_deref(), st.spec.has_mmproj, !st.spec.drafters.is_empty());
            dto
        }).collect();
        for ov in &overrides.overrides {
            if let Some(e) = models.iter_mut().find(|m| m.id == ov.id) {
                if ov.pinned { e.pinned = true; }
                if let Some(n) = &ov.display_name { e.name = n.clone(); }
                if let Some(c) = ov.ctx_size { e.tested_context = format!("{}k", (c / 1024).max(1)); }
            } else if let Some(path) = &ov.gguf_path {
                models.push(build_custom_override_model_dto(ov, path, pinned_ids.contains(&ov.id)));
            }
        }
        Ok(GgufCatalogSnapshotDto {
            gpu_backend: if llama_status.running { llama_status.gpu_backend.label() } else { "Automatic (CPU / Vulkan)" }.into(),
            models_dir: models_dir.to_string_lossy().into_owned(), llama_server_available: llama_path.is_some(),
            llama_server_path: llama_path.map(|p| p.to_string_lossy().into_owned()), memory_gb: mem_gb,
            free_disk_bytes: memory::available_disk_bytes(&models_dir), models, active_downloads,
        })
    }
    pub fn list_gguf_catalog_internal(&self) -> Result<GgufCatalogSnapshotDto, AppError> { self.list_gguf_catalog_with_overrides(&self.user_model_overrides_internal()) }
    pub fn local_models_enhanced_internal(&self) -> Result<LocalModelsEnhancedDto, AppError> {
        let user_overrides = self.user_model_overrides_internal();
        let catalog = self.list_gguf_catalog_with_overrides(&user_overrides)?;
        let recommended_model_ids = catalog.models.iter().filter(|m| m.hardware_recommended).map(|m| m.id.clone()).collect();
        let pinned_model_ids = catalog.models.iter().filter(|m| m.pinned).map(|m| m.id.clone()).collect();
        Ok(LocalModelsEnhancedDto { catalog, recommended_model_ids, pinned_model_ids, user_overrides, kv_cache: self.kv_cache_status_internal(), memory_governor: self.memory_governor.snapshot() })
    }
    pub async fn check_local_model_updates_internal(&self, base_url: &str) -> Result<Vec<ModelUpdateInfo>, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();
        require_clearnet_allowed(profile, "Model update checks")?;
        if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Model update checks are disabled during an offline session.".into())); }
        let models_dir = default_models_dir(&self.data_dir);
        let installed = tokio::task::spawn_blocking(move || scan_all_installed_models(&models_dir, None)).await.map_err(|e| AppError::Model(e.to_string()))?.map_err(logged("model", AppError::Model))?;
        check_model_updates(profile, &installed, base_url).await.map_err(logged("model", AppError::Model))
    }
    pub fn machine_spec_query(&self) -> cloak_core::MachineSpecQuery {
        detect_host_machine_spec(memory::available_disk_bytes(&default_models_dir(&self.data_dir)), 0)
    }
    pub fn pinned_model_ids_internal(&self) -> Vec<String> {
        let mut ids: Vec<String> = platform_io::read_json(&self.pinned_models_path()).unwrap_or_default();
        for ov in self.user_model_overrides_internal().overrides { if ov.pinned && !ids.contains(&ov.id) { ids.push(ov.id); } }
        ids
    }
    pub fn toggle_pin_local_model_internal(&self, model_id: &str) -> Result<Vec<String>, AppError> {
        let id = model_id.trim();
        if !is_safe_model_id(id) { return Err(AppError::InvalidInput(format!("Invalid model id '{id}'."))); }
        let mut ids: Vec<String> = platform_io::read_json(&self.pinned_models_path()).unwrap_or_default();
        if let Some(pos) = ids.iter().position(|x| x == id) { ids.remove(pos); } else { ids.push(id.into()); }
        platform_io::write_json(&self.pinned_models_path(), &ids)?;
        Ok(ids)
    }
    pub fn user_model_overrides_internal(&self) -> UserModelOverridesReport { load_user_model_overrides(&self.user_overrides_path) }
    pub fn ensure_user_model_overrides_template(&self) -> Result<PathBuf, AppError> {
        if let Some(p) = self.user_overrides_path.parent() { storage::make_owner_only_dir(p).map_err(|e| AppError::Storage(e.to_string()))?; }
        if !self.user_overrides_path.exists() {
            const T: &str = "# Regents Cloak custom local model overrides (~/.config/regents-cloak/models.user.toml)\n# Uncomment to register custom/obliterated local GGUFs (e.g. RedCat, ARTEX) or tune context/MoE/speculative decoding.\n\n# [models.redcat-custom]\n# display_name = \"RedCat Custom 8B\"\n# gguf_path = \"/path/to/redcat-8b-q4_k_m.gguf\"\n# ctx_size = 16384\n# temp = 0.6\n# cache_type_k = \"q8_0\"\n# cache_type_v = \"q8_0\"\n# spec_draft_model = \"/path/to/draft-0.5b.gguf\"\n# moe_resident_ratio = 0.75\n# pinned = true\n";
            write_owner_only_atomically(&self.user_overrides_path, T.as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        Ok(self.user_overrides_path.clone())
    }
    pub fn kv_cache_status_internal(&self) -> EncryptedKvCacheStatus { unpoison(&self.kv_cache).status() }
    pub fn shred_kv_cache_internal(&self) -> Result<usize, AppError> { unpoison(&self.kv_cache).shred_all().map_err(|e| AppError::Storage(e.to_string())) }
    pub fn set_kv_cache_persistent_internal(&self, persistent: bool) -> Result<EncryptedKvCacheStatus, AppError> {
        let _ = self.shred_kv_cache_internal();
        write_owner_only_atomically(&self.data_dir.join("kv-cache-mode.txt"), if persistent { b"sealed" } else { b"ephemeral" }).map_err(|e| AppError::Storage(e.to_string()))?;
        let next = Arc::new(open_kv_cache_for_dir(&self.data_dir));
        let status = next.status();
        *unpoison(&self.kv_cache) = next;
        Ok(status)
    }
    pub fn delete_gguf_model_internal(&self, model_id: &str) -> Result<bool, AppError> {
        let trimmed = model_id.trim();
        if !is_safe_model_id(trimmed) { return Err(AppError::Model(ModelError::UnsafePath(trimmed.into()).to_string())); }
        if self.is_downloading(trimmed) { return Err(AppError::Model("This model's download is still stopping. Wait a moment and try deleting again.".into())); }
        let st = self.managed_llama.status();
        if st.running && st.model_id.as_deref() == Some(trimmed) { let _ = self.managed_llama.stop(); self.point_local_upstream()?; }
        let dir = default_models_dir(&self.data_dir);
        let deleted = match load_curated_catalog(None) {
            Ok(cat) => { let o = delete_model_preserving_shared_sidecars(&dir, trimmed, &cat).map_err(logged("model", AppError::Model))?; o.removed_dir || !o.removed_files.is_empty() }
            Err(_) => delete_model_files(&dir, trimmed).map_err(logged("model", AppError::Model))?,
        };
        self.clear_model_stop(trimmed);
        Ok(deleted)
    }
    fn set_model_stop(&self, stop: Option<ModelStopDto>) { *unpoison(&self.model_stop) = stop; }
    fn clear_model_stop(&self, model_id: &str) { let mut s = unpoison(&self.model_stop); if s.as_ref().is_some_and(|m| m.model_id == model_id) { *s = None; } }
    fn stop_download(&self, model_id: &str, stop: DownloadStop) -> Result<bool, AppError> {
        let key = model_id.trim();
        let mut d = lock_state(&self.downloads)?;
        match d.get_mut(key).and_then(Option::take) {
            Some(tx) => if tx.send(stop).is_ok() { Ok(true) } else { d.remove(key); Ok(false) }
            None => Ok(false),
        }
    }
    fn is_downloading(&self, model_id: &str) -> bool { self.downloads.lock().ok().is_some_and(|g| g.contains_key(model_id.trim())) }
    pub fn managed_llama_status_dto(&self, status: cloak_door::ManagedLlamaStatus) -> ManagedLlamaStatusDto { ManagedLlamaStatusDto::new(status, unpoison(&self.model_stop).clone()) }
    pub fn phase3_runtime_status(&self) -> Phase3RuntimeStatusDto { self.phase3_status_for_vm(self.hyperv_supervisor.status()) }
    fn phase3_status_for_vm(&self, vm: cloak_core::VmStatus) -> Phase3RuntimeStatusDto {
        let cover = CoverTrafficPolicy::embedded();
        Phase3RuntimeStatusDto::from_core(self.tor_manager.status(), cover.locked_on_for_zkapi(), cover.target_count(), self.hyperv_supervisor.preflight(), vm)
    }
    pub fn start_tor_daemon_internal(&self) -> Result<Phase3RuntimeStatusDto, AppError> {
        if self.door_state.config().effective_security_profile() == SecurityProfile::LocalOnly {
            return Err(AppError::SecurityProfileBlocked("Tor is off under Local PC only or Offline Session. Switch Allowed connections to zkAPI only or Cloud allowed and turn off Offline Session in General.".into()));
        }
        self.tor_manager.start(|b| pins::check(pins::PINS, pins::TOR, Some(b))).map_err(|e| { session_log::note("tor", format!("the detail: {e:?}")); AppError::Runtime(e.to_string()) })?;
        Ok(self.phase3_runtime_status())
    }
    pub fn stop_tor_daemon_internal(&self) -> Phase3RuntimeStatusDto { let _ = self.tor_manager.stop(); self.phase3_runtime_status() }
    pub fn start_zkapi_vm_internal(&self) -> Result<Phase3RuntimeStatusDto, AppError> {
        if !self.door_state.config().effective_security_profile().allows_zkapi() { return Err(AppError::SecurityProfileBlocked("The Sealed VM is off under Local PC only or Offline Session. Switch Allowed connections to zkAPI only or Cloud allowed and turn off Offline Session in General.".into())); }
        #[cfg(target_os = "linux")]
        return Err(AppError::Runtime("The Sealed VM runtime is not yet available on Linux. Start Tor directly if needed.".into()));
        #[cfg(not(target_os = "linux"))]
        {
            let vm = self.hyperv_supervisor.start(|g: &HyperVGuestConfig| { pins::check(pins::PINS, pins::KERNEL, Some(&g.kernel_path))?; pins::check(pins::PINS, pins::INITRD, Some(&g.initrd_path)) }).map_err(|e| { session_log::note("vm", format!("the detail: {e:?}")); AppError::Runtime(e.to_string()) })?;
            self.vm_memory_reclaimed.store(false, Ordering::SeqCst);
            if let Some(id) = vm.vm_id.as_deref() { self.agent_tasks.vm_started(self, id); self.guest_tor.vm_started(self, id); }
            #[cfg(windows)] {
                let opener = |port: u32, timeout: Option<Duration>, label: &'static str, on_err: fn() -> cloak_door::DoorFailure| -> cloak_door::PayStreamOpener {
                    let sup = Arc::clone(&self.hyperv_supervisor);
                    Arc::new(move || {
                        let err = |d: String| { session_log::note("vm", format!("could not reach {label} in the Sealed VM: {d}")); on_err() };
                        let stream = sup.connect_vsock_port(port).map_err(|e| err(format!("{e:?}")))?;
                        if let Some(t) = timeout { let _ = stream.set_read_timeout(Some(t)); let _ = stream.set_write_timeout(Some(t)); }
                        let peer = stream.try_clone().map_err(|e| err(format!("{e:?}")))?;
                        Ok(cloak_door::PayConnection { stream: Box::new(stream), hang_up: Box::new(move || { let _ = peer.shutdown(std::net::Shutdown::Both); }) })
                    })
                };
                if vm.vm_id.is_some() { self.composite_upstream.set_vm_sender_client(Some(Arc::new(SenderSidecarClient::with_opener(opener(cloak_core::VSOCK_PORT_SENDER, Some(cloak_door::SENDER_IO_TIMEOUT), "the sender", cloak_door::cloak_stopped))))); }
                self.set_zkapi_client(vm.zkapi_ready.then(|| Arc::new(ZkApiClient::with_opener(opener(cloak_core::VSOCK_PORT_PAY, None, "zkAPI", || cloak_door::DoorFailure::new(cloak_door::DoorFailure::connected_apps_paused().status, "zkapi_unreachable", "Cloak couldn't reach the Sealed VM. Start it again in Private Cloud."))))));
            }
            Ok(self.phase3_status_for_vm(vm))
        }
    }
    pub fn stop_zkapi_vm_internal(&self) -> Phase3RuntimeStatusDto { self.vm_memory_reclaimed.store(false, Ordering::SeqCst); self.reset_vm_clients(); self.phase3_status_for_vm(self.hyperv_supervisor.stop()) }
}

fn bridge_err(e: cloak_door::DoorFailure) -> AppError { note_failure("bridge", &e); AppError::Bridge(e.message) }
fn extract_tx_hash_hex(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric()).find(|w| w.len() == 66 && w.starts_with("0x") && w[2..].bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string)
}
fn wallet_kind_for_asset(a: BridgeAsset) -> Option<WalletKind> {
    match a { BridgeAsset::ArcUsdc => Some(WalletKind::Arc), BridgeAsset::BaseUsdc => Some(WalletKind::Venice), BridgeAsset::TempoUsdce => Some(WalletKind::Tempo), BridgeAsset::EthereumEth => None }
}
fn missing_bridge_wallet(a: BridgeAsset) -> AppError { AppError::Bridge(format!("Create or open your {} wallet in Private Cloud first.", a.short_label())) }
fn format_key_fingerprint(sha256_hex: &str) -> String { format!("cloak-•••{}", sha256_hex.chars().take(6).collect::<String>()) }

fn enforce_core_profile_invariants(cfg: &mut CloakConfig) {
    cfg.enforce_paranoid_locks();
    let profile = cfg.effective_security_profile();
    if profile.enforces_tor_and_cover() { cfg.firewall_snapshot.token_tor = true; cfg.firewall_snapshot.cover = true; cfg.firewall_snapshot.boundless_attribution = false; }
    if profile.enforces_prompt_rewriting()
        && cfg.firewall_snapshot.rewrite_mode == FirewallRewriteMode::Off
    {
        cfg.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Review;
    }
    if !profile.allows_boundless_attribution() { cfg.firewall_snapshot.boundless_attribution = false; }
    if !profile.allows_route(cfg.default_route) { cfg.default_route = DoorRoute::Local; }
}

pub fn scrub_with_cloak_core(text: &str, mask_entities: bool, private_words_csv: &str) -> ScrubPreviewResult {
    let mut secret_kinds = Vec::new();
    for f in PrivacyShield::detect_secrets(text) { if !secret_kinds.iter().any(|k| k == &f.kind) { secret_kinds.push(f.kind); } }
    let r = ScrubEngine::scrub_text(text, mask_entities, &PrivacyShieldPolicy::parse_private_terms(private_words_csv));
    ScrubPreviewResult { scrubbed: r.scrubbed, secret_count: r.secret_count.max(secret_kinds.len()), secret_kinds, entity_count: r.entity_count }
}

fn sync_tray_and_emit(app: &AppHandle, snapshot: &AppStateSnapshot) {
    if let (Some(tray), Some(rt), Some(shown)) = (app.tray_by_id(TRAY_ID), app.try_state::<Arc<CloakRuntime>>(), app.try_state::<TrayShown>()) {
        let contents = tray_contents(&rt, snapshot);
        if let Ok(mut shown) = shown.0.lock() && *shown != contents && let Ok(menu) = tray_menu(app, &contents) {
            let _ = tray.set_menu(Some(menu));
            *shown = contents;
        }
    }
    let _ = app.emit(EVENT_STATE_CHANGED, snapshot);
}
fn emit_snapshot(app: &AppHandle, runtime: &CloakRuntime) -> AppStateSnapshot { let s = runtime.snapshot(); sync_tray_and_emit(app, &s); s }
fn update_cfg_and_emit(app: &AppHandle, runtime: &CloakRuntime, mutate: impl FnOnce(&mut CloakConfig)) -> Result<AppStateSnapshot, AppError> {
    let s = runtime.update_and_save_cfg(mutate)?;
    sync_tray_and_emit(app, &s);
    Ok(s)
}

tauri_rt_cmd!(get_app_state() -> AppStateSnapshot, |rt| Ok(rt.snapshot()));
tauri_emit_cmd!(acknowledge_corrupt_config() -> AppStateSnapshot, |_app, rt| rt.update_and_save_cfg(|c| { c.acknowledge_corrupt_config(); }));
#[tauri::command]
async fn retry_unlock_credentials(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    let rt = Arc::clone(&runtime);
    let res = tokio::task::spawn_blocking(move || -> Result<bool, AppError> {
        let path = {
            let g = lock_state(&rt.credentials)?;
            if !g.is_locked() { return Ok(false); }
            g.path().to_path_buf()
        };
        let reopened = EncryptedCredentialStore::open_existing(&path, SecretStore::new(&rt.data_dir));
        let mut g = lock_state(&rt.credentials)?;
        if !g.is_locked() { return Ok(false); }
        match reopened {
            Ok(unlocked) => {
                *g = unlocked;
                Ok(true)
            }
            Err(err) => {
                let msg = err.to_string();
                *g = EncryptedCredentialStore::open_locked(&path, SecretStore::new(&rt.data_dir), msg.clone());
                Err(AppError::Vault(msg))
            }
        }
    })
    .await?;
    let snap = emit_snapshot(&app, &runtime);
    res.map(|_| snap)
}
#[tauri::command] fn quit_app(app: AppHandle) { shutdown_app_resources(&app, true); app.exit(0); }

async fn sync_model_share_policy(data_dir: &Path, cfg: &CloakConfig) {
    let _ = cloak_model_share::runtime::global_share_runtime()
        .sync_policy(data_dir, cfg.security_profile(), cfg.offline_session_enforced)
        .await;
}

fn teardown_restricted_cloud_integrations(app: &AppHandle, runtime: &CloakRuntime) {
    if let Some(sb) = app.try_state::<Arc<secrets_broker::SecretsBrokerManager>>() { sb.on_profile_changed(false); }
    runtime.phone_companion.shutdown();
    runtime.regents_account.clear_pending();
}

fn teardown_if_cloud_restricted(app: &AppHandle, runtime: &CloakRuntime, cfg: &CloakConfig) {
    if !cfg.effective_security_profile().allows_cloud_integrations() || cfg.offline_session_enforced
    {
        teardown_restricted_cloud_integrations(app, runtime);
    }
}

async fn teardown_offline_or_local(
    app: &AppHandle,
    runtime: &Arc<CloakRuntime>,
    cancel_imports: bool,
) -> AppStateSnapshot {
    runtime.stop_cloud_chat_turns(false);
    shutdown_near_helper();
    if let Some(c) = app.try_state::<Arc<Control>>() {
        c.force_local_only().await;
        return runtime.snapshot();
    }
    if cancel_imports {
        if let Some(i) = app.try_state::<websites::ActiveImport>() {
            i.cancel_all();
        }
        if let Some(o) = app.try_state::<offline_data::OfflineData>() {
            o.cancel_all();
        }
        teardown_restricted_cloud_integrations(app, runtime);
    }
    let rt = Arc::clone(runtime);
    let _ = tokio::task::spawn_blocking(move || {
        let _ = rt.stop_zkapi_vm_internal();
        let _ = rt.stop_tor_daemon_internal();
    })
    .await;
    runtime.invalidate_sender_client().await;
    stop_all_wallet_sessions(app).await;
    runtime.door_nudge.notify_one();
    let snap = emit_snapshot(app, runtime);
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    snap
}

#[tauri::command]
async fn set_paranoid_mode(
    enabled: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    cover_ctrl: State<'_, Arc<Mutex<cloak_core::CoverSessionController>>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev = runtime.door_state.config();
    let updated = runtime.door_state.update_config(|c| {
        c.set_paranoid_mode(enabled);
        enforce_core_profile_invariants(c);
    });
    if !updated.effective_security_profile().allows_near() {
        runtime.trust_state.clear_checks();
    }
    runtime.save_config_and_sync(&updated)?;
    sync_model_share_policy(&runtime.data_dir, &updated).await;
    teardown_if_cloud_restricted(&app, &runtime, &updated);
    if enabled && let Ok(mut guard) = cover_ctrl.lock() {
        guard.resume_protected_session();
    }
    if updated.firewall_snapshot.token_tor != prev.firewall_snapshot.token_tor {
        runtime.invalidate_sender_client().await;
    }
    stop_all_wallet_sessions(&app).await;
    let snap = emit_snapshot(&app, &runtime);
    if updated.firewall_snapshot.token_tor != prev.firewall_snapshot.token_tor
        || updated.effective_security_profile() != prev.effective_security_profile()
    {
        let _ = app.emit(EVENT_TOR_CHANGED, ());
    }
    Ok(snap)
}

#[tauri::command]
async fn set_security_profile(profile: SecurityProfile, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    let prev = runtime.door_state.config();
    if prev.paranoid_mode_enabled && profile != SecurityProfile::AnonCloud {
        return Err(AppError::SecurityProfileBlocked(
            "Connections are locked to Anonymous Cloud (Tor) while Paranoid Mode is on. Turn off Paranoid Mode first.".into(),
        ));
    }
    let prev_tor = prev.firewall_snapshot.token_tor;
    let updated = runtime.door_state.update_config(|c| { c.set_security_profile(profile); enforce_core_profile_invariants(c); });
    if !updated.security_profile().allows_near() {
        runtime.trust_state.clear_checks();
        runtime.stop_cloud_chat_turns(true);
        shutdown_near_helper();
    }
    runtime.save_config_and_sync(&updated)?;
    sync_model_share_policy(&runtime.data_dir, &updated).await;
    teardown_if_cloud_restricted(&app, &runtime, &updated);
    if !updated.security_profile().allows_any_cloud() {
        return Ok(teardown_offline_or_local(&app, &runtime, false).await);
    }
    if updated.firewall_snapshot.token_tor != prev_tor { runtime.invalidate_sender_client().await; }
    stop_all_wallet_sessions(&app).await;
    Ok(emit_snapshot(&app, &runtime))
}
#[tauri::command]
async fn apply_firewall_preset(preset: FirewallPreset, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    let prev = runtime.door_state.config();
    let updated = runtime.door_state.update_config(|c| { c.apply_firewall_preset(preset); enforce_core_profile_invariants(c); });
    runtime.save_config_and_sync(&updated)?;
    let tor_changed = updated.firewall_snapshot.token_tor != prev.firewall_snapshot.token_tor;
    let profile_changed = updated.security_profile() != prev.security_profile();
    if tor_changed { runtime.invalidate_sender_client().await; }
    if profile_changed {
        sync_model_share_policy(&runtime.data_dir, &updated).await;
    }
    if profile_changed || tor_changed || matches!(preset, FirewallPreset::Strict | FirewallPreset::Paranoid) {
        teardown_if_cloud_restricted(&app, &runtime, &updated);
        stop_all_wallet_sessions(&app).await;
        runtime.trust_state.clear_checks();
    }
    let snap = emit_snapshot(&app, &runtime);
    if tor_changed { let _ = app.emit(EVENT_TOR_CHANGED, ()); }
    Ok(snap)
}
#[tauri::command]
async fn update_firewall_rule(patch: FirewallRulePatch, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    let prev = runtime.door_state.config();
    if let Err(msg) = prev.validate_firewall_patch(&patch) {
        return Err(AppError::SecurityProfileBlocked(msg.into()));
    }
    let (prev_tor, tor_patch_sent, profile, neural_pii_patch) = (
        prev.firewall_snapshot.token_tor,
        patch.token_tor.is_some(),
        prev.effective_security_profile(),
        patch.neural_pii,
    );
    for (blocked, msg) in [
        (patch.rewrite_mode == Some(FirewallRewriteMode::Off) && profile.enforces_prompt_rewriting(), "Rewrite wording stays on under zkAPI only."),
        (patch.token_tor == Some(false) && profile.enforces_tor_and_cover(), "Tor for Boundless & Venice stays on under zkAPI only."),
        (patch.cover == Some(false) && profile.enforces_tor_and_cover(), "Cover traffic stays on under zkAPI only."),
        (patch.boundless_attribution == Some(true) && !profile.allows_boundless_attribution(), "Boundless attribution is off unless Allowed connections is Cloud allowed."),
    ] { if blocked { return Err(AppError::SecurityProfileBlocked(msg.into())); } }
    let updated = runtime.door_state.update_config(|c| { c.apply_firewall_patch(patch); enforce_core_profile_invariants(c); });
    runtime.save_config_and_sync(&updated)?;
    match neural_pii_patch {
        Some(true) if runtime.neural_pii.is_installed_on_disk() => { let m = Arc::clone(&runtime.neural_pii); let _ = tokio::task::spawn_blocking(move || m.refresh_install_state(true)).await; }
        Some(false) => { let _ = runtime.neural_pii.unload_model(); }
        _ => {}
    }
    if updated.firewall_snapshot.token_tor != prev_tor { runtime.invalidate_sender_client().await; }
    if tor_patch_sent || updated.firewall_snapshot.token_tor != prev_tor { stop_all_wallet_sessions(&app).await; }
    Ok(emit_snapshot(&app, &runtime))
}

tauri_rt_cmd!(get_neural_pii_status() -> NeuralPiiStatusSnapshot, |rt| Ok(rt.neural_pii.snapshot()));
tauri_emit_cmd!(download_neural_pii_model() -> NeuralPiiStatusSnapshot, |app, rt| {
    require_clearnet_session(&rt.door_state.config(), "Smart masking model download")?;
    let snap = rt.neural_pii.download_and_load().await.map_err(AppError::Model)?;
    if matches!(snap.status, cloak_core::NeuralPiiStatus::Ready) {
        update_cfg_and_emit(&app, rt, |cfg| cfg.neural_pii = true)?;
    }
    Ok(snap)
});
tauri_emit_cmd!(remove_neural_pii_model() -> NeuralPiiStatusSnapshot, |app, rt| {
    update_cfg_and_emit(&app, rt, |cfg| cfg.neural_pii = false)?;
    if let cloak_core::NeuralPiiStatus::Failed { message } = rt.neural_pii.remove_model() {
        return Err(AppError::Model(message));
    }
    Ok(rt.neural_pii.snapshot())
});
tauri_emit_cmd!(update_spend_policy(patch: SpendPolicyPatch) -> AppStateSnapshot, |_app, rt| {
    let monthly_override = if patch.clear_monthly_limit == Some(true) { Some(None) } else { patch.monthly_limit_micro_usd.map(Some) };
    let core = CoreSpendPatch {
        enabled: patch.enabled, daily_limit_micro_usd: patch.daily_limit_micro_usd, monthly_limit_micro_usd: monthly_override,
        per_call_limit_micro_usd: patch.per_call_limit_micro_usd,
        allowed_networks: patch.allowed_networks.map(|l| l.iter().filter_map(|s| parse_network_id(s)).collect()),
        allowed_providers: None, allowed_recipients: None,
    };
    rt.update_and_save_cfg(|cfg| cfg.apply_spend_policy_patch(core))
});

#[tauri::command]
async fn update_settings(patch: contract::AppSettingsPatch, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    if let Some(Some(pct)) = patch.surplus_min_discount_pct && !(1..=99).contains(&pct) { return Err(AppError::InvalidInput("Minimum discount must be between 1% and 99%.".into())); }
    if patch.surplus_max_turn_micro_usd == Some(0) { return Err(AppError::InvalidInput("Per-turn cap must be greater than $0.00.".into())); }
    if patch.check_updates_automatically == Some(true) {
        let mut eff = runtime.door_state.config();
        if let Some(off) = patch.offline_session_enforced { eff.offline_session_enforced = off; }
        require_clearnet_session(&eff, "Automatic update checks")?;
    }
    if let Some(shortcut) = patch.quick_bar_shortcut { choose_quick_bar_shortcut(&app, &runtime, shortcut)?; }
    if let Some(fm) = patch.free_memory { runtime.memory_governor.set_heavy_idle_timeout(fm.after()); }
    let (notify_expiry, check_updates, pearl_tor_patch) = (patch.auto_withdraw_before_expiry.is_some(), patch.check_updates_automatically == Some(true), patch.pearl_tor);
    let was_offline = runtime.door_state.config().offline_session_enforced;
    let now_iso = || Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (now_terms, now_anon) = ((patch.accept_wallet_terms == Some(true)).then(now_iso), (patch.accept_anon_funds_terms == Some(true)).then(now_iso));
    let mut snap = update_cfg_and_emit(&app, &runtime, |cfg| {
        macro_rules! set_opts { ($($f:ident),+) => { $(if let Some(v) = patch.$f { cfg.$f = v; })+ }; }
        set_opts!(
            door_paused, local_voice_auto_speak, local_use_downloaded_voice, response_effort, free_memory, unfiltered_local,
            venice_all_tiers, venice_pays, proof_freshness, welcomed, completed_coding_agent_quickstart,
            check_updates_automatically, smart_private_preset, auto_withdraw_before_expiry, local_use_memory,
            local_sync_hermes_memory, local_share_machine_info, local_use_ai_profile, surplus_privacy_level,
            surplus_require_zdr, surplus_trusted_only, surplus_route_objective, surplus_min_discount_pct,
            surplus_max_turn_micro_usd, surplus_prefer_permit2_upto, prime_tor, prime_show_gateway_models,
            openrouter_require_zdr, openrouter_allowed_hosts, openrouter_attribution,
            engy_require_zdr, engy_allowed_regions, engy_request_toploc, chutes_e2ee_enabled, offline_session_enforced, orbio_tor, pearl_tor
        );
        if let Some(m) = patch.door_model { cfg.door_model = m.trim().into(); }
        if let Some(at) = now_terms { cfg.wallet_terms_version = cloak_core::CURRENT_WALLET_TERMS_VERSION; cfg.wallet_terms_accepted_at = Some(at); }
        if let Some(at) = now_anon { cfg.anon_funds_terms_version = cloak_core::CURRENT_ANON_FUNDS_TERMS_VERSION; cfg.anon_funds_terms_accepted_at = Some(at); }
        if patch.clear_venice_uncertain_top_up == Some(true) { cfg.venice_uncertain_top_up = None; }
        if patch.clear_surplus_uncertain_payment == Some(true) { cfg.surplus_uncertain_payment = None; }
        if let Some(p) = patch.surplus_provider_pin { cfg.surplus_provider_pin = p.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()); }
        if let Some(t) = patch.prime_team_id { cfg.prime_team_id = t.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()); }
        enforce_core_profile_invariants(cfg);
    })?;
    if let Some(via_tor) = pearl_tor_patch {
        crate::pearl::sync_pearl_tor_setting(&runtime.data_dir, via_tor)?;
        runtime.door_state.invalidate_models_cache(Some(DoorRoute::Pearl));
    }
    if notify_expiry { runtime.expiry_nudge.notify_one(); }
    if check_updates { tauri::async_runtime::spawn(look_for_update(app.clone())); }
    if patch.offline_session_enforced.is_some() {
        let cfg = runtime.door_state.config();
        if cfg.offline_session_enforced {
            let voice = Arc::clone(&runtime.supertonic_voice);
            tauri::async_runtime::spawn(async move { let _ = voice.pause_download_async().await; });
            runtime.trust_state.clear_checks();
            if !was_offline {
                snap = teardown_offline_or_local(&app, &runtime, true).await;
            } else {
                runtime.stop_cloud_chat_turns(false);
                shutdown_near_helper();
                teardown_restricted_cloud_integrations(&app, &runtime);
                runtime.invalidate_sender_client().await;
                stop_all_wallet_sessions(&app).await;
            }
        }
        let data_dir = runtime.data_dir.clone();
        tauri::async_runtime::spawn(async move { sync_model_share_policy(&data_dir, &cfg).await; });
    }
    Ok(snap)
}

fn choose_quick_bar_shortcut(app: &AppHandle, runtime: &CloakRuntime, shortcut: Option<String>) -> Result<(), AppError> {
    let (keys, saved) = (app.global_shortcut(), runtime.door_state.config().quick_bar_shortcut);
    let held = saved.as_deref().and_then(|t| t.parse::<Shortcut>().ok()).filter(|old| keys.is_registered(*old));
    let (refusal, chosen) = match shortcut {
        None => (None, Some(None)),
        Some(text) => {
            let new: Shortcut = text.parse().map_err(|_| AppError::InvalidInput(format!("{text} isn't a shortcut.")))?;
            if held == Some(new) { (None, None) }
            else if keys.register(new).is_err() { (Some(shortcut_refusal_message(&text, saved.as_deref(), held.is_some())), None) }
            else { (None, Some(Some(text))) }
        }
    };
    if let Some(value) = chosen {
        if let Some(old) = held { let _ = keys.unregister(old); }
        runtime.update_and_save_cfg(|cfg| cfg.quick_bar_shortcut = value)?;
    }
    *lock_state(&runtime.quick_bar_refusal)? = refusal;
    Ok(())
}

async fn look_for_update(app: AppHandle) {
    #[cfg(target_os = "linux")]
    if app.config().plugins.0.get("updater").and_then(|u| u.get("endpoints")).and_then(Value::as_array).is_some_and(Vec::is_empty) {
        session_log::note("update", "automatic Linux update feed is not configured; check GitHub Releases");
        return;
    }
    let runtime = app.state::<Arc<CloakRuntime>>();
    let cfg = runtime.door_state.config();
    if require_clearnet_session(&cfg, "Automatic update checks").is_err() {
        session_log::note("update", format!("skipped automatic update check under {:?} (offline={})", cfg.security_profile(), cfg.offline_session_enforced));
        return;
    }
    let found = match app.updater_builder().timeout(Duration::from_secs(15)).build() { Ok(u) => u.check().await, Err(e) => Err(e) };
    let Ok(update) = found else { session_log::note("update", "the automatic update check failed"); return; };
    session_log::note("update", update.as_ref().map_or_else(|| "this is the newest version".into(), |u| format!("version {} is available", u.version)));
    if let Ok(mut slot) = runtime.update_found.lock() { *slot = update.map(|u| u.version); }
    emit_snapshot(&app, &runtime);
}

tauri_sync_cmd!(open_door_again(runtime: State<'_, Arc<CloakRuntime>>) => runtime.door_nudge.notify_one());
tauri_rt_cmd!(get_cloud_spend_summary(timeframe: String, provider: String) -> CloudSpendSummary, |rt| Ok(summarize_spend_receipts(&rt.door_state.all_spend_receipts(), &timeframe, &provider, Utc::now())));

#[tauri::command]
async fn export_cloud_spend_report(format: String, timeframe: String, provider: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Option<CloudSpendExportResultDto>, AppError> {
    let is_json = match format.trim().to_ascii_lowercase().as_str() { "csv" => false, "json" => true, _ => return Err(AppError::InvalidInput("Export format must be 'csv' or 'json'.".into())) };
    let now = Utc::now();
    let summary = summarize_spend_receipts(&runtime.door_state.all_spend_receipts(), &timeframe, &provider, now);
    let entry_count = summary.receipts.len();
    let bytes = if is_json { export_spend_receipts_json(&summary).map_err(|e| AppError::Storage(format!("Failed to encode JSON report: {e}")))? } else { export_spend_receipts_csv(&summary).into_bytes() };
    let (ext, filter) = if is_json { ("json", "JSON Report") } else { ("csv", "CSV Spreadsheet") };
    Ok(platform_io::save_owner_only_dialog(app, "Export Cloud Activity", format!("cloak-cloud-activity-{}.{ext}", now.format("%Y-%m-%dT%H-%M-%SZ")), filter, ext, bytes, "Couldn't write the activity export. Check free space and permissions.").await?
        .map(|file_name| CloudSpendExportResultDto { file_name, entry_count, format: ext.into() }))
}

#[tauri::command]
async fn reveal_ledger_backup(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let backup = runtime.door_state.quarantined_spend_ledger().ok_or_else(|| AppError::NotFound("No spending ledger backup.".into()))?;
    app.opener().reveal_item_in_dir(&backup).map_err(|_| AppError::Runtime("Couldn't show the backup in File Explorer. Try again.".into()))
}

fn validate_label_name(raw: &str, kind: &str, max_len: usize) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() { return Err(AppError::InvalidInput(format!("{kind} name cannot be empty."))); }
    if name.chars().count() > max_len { return Err(AppError::InvalidInput(format!("{kind} name must be {max_len} characters or fewer."))); }
    Ok(name.into())
}
fn saved_project_id(cfg: &CloakConfig, raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).ok().filter(|id| cfg.project_by_id(*id).is_some()).ok_or_else(|| AppError::InvalidInput(PROJECT_GONE.into()))
}
fn parse_app_id(raw: &str) -> Result<Uuid, AppError> { Uuid::parse_str(raw.trim()).map_err(|_| AppError::InvalidInput(APP_GONE.into())) }

rt_cmds! { emit
    set_door_port(port: u16) -> AppStateSnapshot, |_app, rt| { rt.move_door(port)?; Ok(rt.snapshot()) };
    clear_spend_receipts() -> AppStateSnapshot, |app, rt| { rt.door_state.clear_spend_receipts(); let _ = app.emit(EVENT_ACTIVITY_CHANGED, ()); Ok(rt.snapshot()) };
    reset_spend_ledger() -> AppStateSnapshot, |_app, rt| { rt.door_state.recover_corrupt_spend_ledger(0); Ok(rt.snapshot()) };
    upsert_project_profile(input: ProjectProfileInputDto) -> AppStateSnapshot, |_app, rt| {
        let name = validate_label_name(&input.name, "Project", 80)?;
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) { Some(r) => Uuid::parse_str(r).map_err(|_| AppError::InvalidInput(PROJECT_GONE.into()))?, None => Uuid::new_v4() };
        let now = Utc::now();
        rt.update_and_save_cfg(|cfg| {
            let created_at = cfg.project_profiles.iter().find(|p| p.id == id).map_or(now, |p| p.created_at);
            let prof = cloak_core::ProjectProfile {
                id, name, approved_folders: input.approved_folders, private_terms: input.private_terms, route: input.route,
                door_model_override: input.door_model_override, local_notes: input.local_notes,
                escalation_policy: cloak_core::EscalationPolicy::default(), allowed_providers: Vec::new(), allowed_hosts: Vec::new(),
                retention_requirement: cloak_core::RetentionRequirement::default(), max_task_cost_micro_usd: None,
                pinned_model_ids: std::collections::BTreeMap::new(), created_at, updated_at: now,
            }.normalized();
            if let Some(e) = cfg.project_profiles.iter_mut().find(|p| p.id == id) { *e = prof; } else { cfg.project_profiles.push(prof); }
        })
    };
    delete_project_profile(project_id: String) -> AppStateSnapshot, |_app, rt| {
        let id = Uuid::parse_str(project_id.trim()).map_err(|_| AppError::InvalidInput(PROJECT_GONE.into()))?;
        rt.update_and_save_cfg(|cfg| { cfg.project_profiles.retain(|p| p.id != id); if cfg.active_project_id == Some(id) { cfg.active_project_id = None; } })?;
        for app_id in rt.door_state.list_apps().into_iter().filter(|a| a.policy.project_id == Some(id)).map(|a| a.id) {
            let _ = rt.update_app_policy(app_id, |p| if p.project_id == Some(id) { p.project_id = None; });
        }
        Ok(rt.snapshot())
    };
    set_active_project_profile(project_id: Option<String>) -> AppStateSnapshot, |_app, rt| {
        let parsed = project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|r| saved_project_id(&rt.door_state.config(), r)).transpose()?;
        rt.update_and_save_cfg(|cfg| cfg.active_project_id = parsed)
    };
    set_chat_model(route: DoorRoute, model: String) -> AppStateSnapshot, |_app, rt| {
        let m = model.trim().to_string();
        if !route.is_cloud() || m.is_empty() { return Err(AppError::InvalidInput("Pick a model for a cloud provider.".into())); }
        rt.update_and_save_cfg(|cfg| { cfg.chat_models.insert(route, m); })
    };
    set_default_route(route: DoorRoute, smart_auto_failover: Option<bool>) -> AppStateSnapshot, |_app, rt| {
        if let Some(refusal) = rt.door_state.config().security_profile().route_refusal(route) { return Err(AppError::SecurityProfileBlocked(refusal)); }
        rt.update_and_save_cfg(|cfg| { cfg.default_route = route; if let Some(f) = smart_auto_failover { cfg.smart_auto_failover = f; } enforce_core_profile_invariants(cfg); })
    };
    wire_coding_tool(tool_id: String) -> WireOutcome, |_app, rt| { let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.wire_coding_tool_internal(&tool_id)).await? };
    unwire_coding_tool(tool_id: String) -> bool, |_app, rt| { let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.unwire_coding_tool_internal(&tool_id)).await? };
    wire_tool_context_mcp(tool_id: String) -> ContextMcpWireOutcome, |_app, rt| { let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.wire_tool_context_mcp_internal(&tool_id)).await? };
    unwire_tool_context_mcp(tool_id: String) -> bool, |_app, rt| { let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.unwire_tool_context_mcp_internal(&tool_id)).await? };
    wire_hermes_privacy(options: Option<cloak_core::HermesWireOptions>) -> cloak_core::HermesWireOutcome, |_app, rt| { let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.wire_hermes_privacy_internal(options.unwrap_or_default())).await? };
    unwire_hermes_privacy(profile_name: Option<String>) -> bool, |_app, rt| { let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.unwire_hermes_privacy_internal(profile_name)).await? };
    create_connected_app(name: String) -> CreatedAppResponse, |_app, rt| rt.create_connected_app_internal(validate_label_name(&name, "App", 100)?);
    remove_connected_app(app_id: String) -> bool, |_app, rt| rt.remove_connected_app_internal(parse_app_id(&app_id)?);
    set_app_pinned(app_id: String, pinned: bool) -> (), |_app, rt| rt.update_app_policy(parse_app_id(&app_id)?, |p| p.pinned_to_menu_bar = pinned);
    set_app_paused(app_id: String, paused: bool) -> (), |_app, rt| rt.update_app_policy(parse_app_id(&app_id)?, |p| p.is_paused = paused);
    set_app_rules(app_id: String, rules: AppRulesDto) -> (), |_app, rt| {
        let uuid = parse_app_id(&app_id)?;
        let project_id = rules.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|r| saved_project_id(&rt.door_state.config(), r)).transpose()?;
        rt.update_app_policy(uuid, |p| {
            if let Some(lo) = rules.local_only { p.local_only = lo; }
            p.route = rules.route;
            let m = rules.model_override.trim();
            p.model_override = (!m.is_empty()).then(|| m.into());
            p.allowed_alternatives.clear();
            for alt in rules.allowed_alternatives { if p.route != Some(alt) && !p.allowed_alternatives.contains(&alt) { p.allowed_alternatives.push(alt); } }
            p.daily_limit_micro_usd = rules.daily_limit_micro_usd; p.monthly_limit_micro_usd = rules.monthly_limit_micro_usd;
            p.per_request_limit_micro_usd = rules.per_request_limit_micro_usd; p.project_id = project_id; p.is_paused = rules.paused;
        })
    };
}

#[tauri::command]
async fn restore_defaults(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    choose_quick_bar_shortcut(&app, &runtime, CloakConfig::default().quick_bar_shortcut)?;
    runtime.restore_settings()?;
    runtime.invalidate_sender_client().await;
    let rt = Arc::clone(&runtime);
    let forgotten = tokio::task::spawn_blocking(move || rt.forget_rag_folders()).await.map_err(AppError::from).and_then(std::convert::identity);
    let (moved, login, snapshot) = (runtime.move_door(DEFAULT_DOOR_PORT), login_item::turn(false).map(|_| ()), emit_snapshot(&app, &runtime));
    forgotten.and(moved).and(login).map(|()| snapshot)
}

blocking_rt_cmd!(detect_coding_tools() -> Vec<DetectedCodingToolStatusDto>, |rt| {
    let base = format!("http://127.0.0.1:{}", rt.door_port());
    let mcp_url = format!("{base}/v1/context/mcp");
    let mut combined = LocalToolDetector::detect_installed(&rt.home_dir, &base, &format!("{base}/v1"), None, true);
    let mut seen: HashSet<(String, bool)> = combined.iter().map(|t| (t.id.clone(), t.wsl)).collect();
    for t in LocalToolDetector::detect_wsl_tools() { if seen.insert((t.id.clone(), t.wsl)) { combined.push(t); } }
    let apps = rt.persisted_apps.lock().map(|g| g.clone()).unwrap_or_default();
    let links = rt.tool_app_links.lock().map(|g| g.clone()).unwrap_or_default();
    Ok(combined.into_iter().map(|tool| {
        let context_mcp_wired = !tool.wsl && AgentAutoWirer::is_context_mcp_wired(&tool.id, &mcp_url, &rt.home_dir);
        let supports_context_mcp = !tool.wsl && AgentAutoWirer::supports_native_context_mcp(&tool.id);
        let wired_key = (!tool.wsl).then(|| AgentAutoWirer::wired_api_key(&tool.id, &rt.home_dir)).flatten();
        let by_key = wired_key.as_deref().and_then(|k| apps.iter().find(|r| r.matches_key(k)).map(|r| r.id));
        let linked = by_key.or_else(|| (tool.wired || context_mcp_wired).then(|| {
            links.get(&tool.id).copied().filter(|id| apps.iter().any(|r| r.id == *id))
                .or_else(|| apps.iter().find(|r| r.name.eq_ignore_ascii_case(&tool.name)).map(|r| r.id))
        }).flatten());
        DetectedCodingToolStatusDto { tool, linked_app_id: linked.map(|id| id.to_string()), context_mcp_wired, supports_context_mcp }
    }).collect())
});
blocking_rt_cmd!(get_hermes_status() -> cloak_core::HermesInstallationStatus, |rt| Ok(rt.hermes_status_internal()));
blocking_rt_cmd!(audit_hermes_cloud_migration(profile_name: Option<String>) -> cloak_core::HermesCloudAuditReport, |rt| Ok(rt.audit_hermes_cloud_migration_internal(profile_name)));
blocking_rt_cmd!(export_hermes_cloud_bundle(profile_name: Option<String>, mask_pii: Option<bool>) -> cloak_core::HermesCloudBundleExport, |rt| rt.export_hermes_cloud_bundle_internal(profile_name, mask_pii.unwrap_or(true)));
blocking_rt_cmd!(get_hermes_remote_mcp_status() -> cloak_core::HermesRemoteMcpStatus, |rt| Ok(rt.hermes_remote_mcp_status_internal()));
blocking_rt_cmd!(create_hermes_remote_mcp_lease(label: Option<String>, ttl_minutes: Option<u32>, allow_context_read: Option<bool>, allow_memory: Option<bool>, allow_write_draft: Option<bool>, allow_taskmarket_read: Option<bool>, allow_taskmarket_propose: Option<bool>) -> cloak_core::RemoteMcpCreateOutcome, |rt| rt.create_hermes_remote_mcp_lease_internal(cloak_core::RemoteMcpLeaseOptions { label: label.unwrap_or_else(|| "Cloud Agent".into()), ttl_minutes: ttl_minutes.unwrap_or(60), allow_context_read: allow_context_read.unwrap_or(true), allow_memory: allow_memory.unwrap_or(false), allow_write_draft: allow_write_draft.unwrap_or(false), allow_taskmarket_read: allow_taskmarket_read.unwrap_or(false), allow_taskmarket_propose: allow_taskmarket_propose.unwrap_or(false), ..Default::default() }));
blocking_rt_cmd!(revoke_hermes_remote_mcp_lease(lease_id: Option<String>) -> usize, |rt| rt.revoke_hermes_remote_mcp_lease_internal(lease_id));

rt_cmds! { async
    smart_private_suggestions() -> Vec<SmartPrivateSuggestionDto>, |rt| rt.smart_private_suggestions().await;
    list_connected_apps() -> Vec<ConnectedAppDto>, |rt| Ok(rt.list_connected_apps_dto());
    list_recent_activity() -> Vec<ActivityEntryDto>, |rt| Ok(rt.merged_recent_activity());
    scrub_preview(text: String, mask_entities: bool) -> ScrubPreviewResult, |rt| Ok(rt.scrub_text(&text, mask_entities));
    test_door_connection() -> DoorConnectionCheck, |rt| {
        let (cfg, port) = (rt.door_state.config(), rt.door_port());
        let live = verify_door_connection(port, None).await;
        if !live.ok { return Ok(live); }
        if cfg.door_paused {
            return Ok(DoorConnectionCheck { ok: false, status_code: 503, latency_ms: live.latency_ms, model_count: 0, summary: format!("503 Paused · 127.0.0.1:{port} reachable ({}ms), but Connected Apps are paused.", live.latency_ms) });
        }
        let fw = &cfg.firewall_snapshot;
        let shield = if fw.block_secrets && fw.mask_entities { "Privacy Shield ON" } else if fw.block_secrets { "Secrets blocked · Masking OFF" } else { "Custom Firewall" };
        Ok(DoorConnectionCheck { ok: true, status_code: live.status_code, latency_ms: live.latency_ms, model_count: live.model_count, summary: format!("200 OK · {}ms · 127.0.0.1:{port} · {shield}", live.latency_ms) })
    };
    probe_connected_app(app_id: Option<String>, tool_id: Option<String>) -> DoorConnectionCheck, |rt| {
        let (cfg, port) = (rt.door_state.config(), rt.door_port());
        let app_uuid = app_id.as_deref().and_then(|s| Uuid::parse_str(s.trim()).ok());
        if cfg.door_paused || app_uuid.is_some_and(|id| rt.door_state.list_apps().iter().any(|a| a.id == id && a.policy.is_paused)) {
            return Ok(DoorConnectionCheck { ok: false, status_code: 503, latency_ms: 0, model_count: 0, summary: "Paused · requests blocked".into() });
        }
        let tool_id_clean = tool_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let wired_key = if let Some(tid) = tool_id_clean.clone() {
            let home = rt.home_dir.clone();
            tokio::task::spawn_blocking(move || {
                if tid == "hermes" { cloak_core::wired_hermes_api_key(&home) } else { AgentAutoWirer::wired_api_key(&tid, &home) }
            }).await.ok().flatten()
        } else { None };
        if tool_id_clean.is_some() && wired_key.is_none() {
            return Ok(DoorConnectionCheck {
                ok: false,
                status_code: 401,
                latency_ms: 0,
                model_count: 0,
                summary: "Key missing in tool config · click Reconnect".into(),
            });
        }
        let live = verify_door_connection(port, wired_key.as_deref()).await;
        if !live.ok { return Ok(live); }
        let fw = &cfg.firewall_snapshot;
        let shield = if fw.block_secrets && fw.mask_entities { "Firewall on" } else if fw.block_secrets { "Secrets blocked" } else { "Firewall custom" };
        let models = if live.model_count > 0 { format!(" · {} models", live.model_count) } else { String::new() };
        let label = if wired_key.is_some() { "Working" } else { "Reachable (key stored in app)" };
        Ok(DoorConnectionCheck {
            ok: true,
            status_code: live.status_code,
            latency_ms: live.latency_ms,
            model_count: live.model_count,
            summary: format!("{label} · {}ms{models} · {shield}", live.latency_ms),
        })
    };
}

#[tauri::command]
async fn send_chat_turn(request: ChatTurnRequest, on_reply: Channel<String>, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<ChatTurnResponse, AppError> {
    let (turn, (stop, stopped)) = (request.turn_id, watch::channel(false));
    lock_state(&runtime.chat_turns)?.insert(turn, (request.route, stop));
    let response = answer_chat_turn(request, &on_reply, stopped, &app, &runtime).await;
    lock_state(&runtime.chat_turns)?.remove(&turn);
    response
}

tauri_rt_cmd!(stop_chat_turn(turn_id: Uuid) -> (), |rt| {
    if let Some((_, stop)) = lock_state(&rt.chat_turns)?.get(&turn_id) { stop.send_replace(true); }
    Ok(())
});
async fn stop_pressed(mut stopped: watch::Receiver<bool>) { let _ = stopped.wait_for(|s| *s).await; }
async fn unless_stopped<T>(stopped: &watch::Receiver<bool>, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! { biased; () = stop_pressed(stopped.clone()) => None, done = work => Some(done) }
}

tauri_rt_cmd!(review_chat_turn(request: ChatTurnRequest) -> ChatTurnReviewDto, |rt| {
    if request.route == DoorRoute::Local { return Err(AppError::InvalidInput("Request review is only available for cloud chats.".into())); }
    let cfg = rt.door_state.config();
    let turn = prepare_turn(&request, &cfg, rt).await?;
    if blocks_before_send(&request, cfg.firewall_snapshot.block_secrets, turn.scrub.secret_count) {
        return Ok(ChatTurnReviewDto::Blocked { reason: secret_block_reason(&turn.scrub), neural_pii_blocked: false });
    }
    let cloud = match prepare_cloud_request(&request, &cfg, &turn, &rt.neural_pii)? {
        CloudPrepareOutcome::Ready(c) => c,
        CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => return Ok(ChatTurnReviewDto::Blocked { reason: message, neural_pii_blocked: true }),
    };
    let earlier = protected_earlier(&cloud.body).ok_or_else(unreadable_message)?;
    let mut est_msgs: Vec<String> = earlier.iter().map(|m| m.content.clone()).collect();
    est_msgs.push(cloud.sent.message.clone());
    let (has_v, has_s) = rt.credentials.lock().map(|g| (g.has_venice_key(), g.has_surplus_key())).unwrap_or((false, false));
    Ok(ChatTurnReviewDto::Ready {
        earlier, request: Box::new(cloud.sent), fingerprint: cloud.fingerprint,
        cost_estimate: Some(Box::new(rt.parity.estimate_turn_cost_internal(request.route, &request.model, &est_msgs, &cfg, has_v, has_s))),
        degraded_privacy_reason: cloud.degraded_privacy_reason,
    })
});

struct PreparedTurn<'r> { prompt: &'r str, history: &'r [ChatHistoryMessage], rag_hits: Vec<cloak_core::RagHit>, rag_context: Option<String>, scrub: ScrubPreviewResult }

const BOUNDLESS_BASE_UNAVAILABLE: &str = "Boundless Base payments are unavailable in this build.";

async fn prepare_turn<'r>(request: &'r ChatTurnRequest, cfg: &CloakConfig, runtime: &Arc<CloakRuntime>) -> Result<PreparedTurn<'r>, AppError> {
    if matches!(request.route, DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey) {
        return Err(AppError::InvalidInput(BOUNDLESS_BASE_UNAVAILABLE.into()));
    }
    let trimmed = request.prompt.trim();
    let has_local_img = request.route == DoorRoute::Local && request.attachments.iter().any(|a| a.kind == ChatAttachmentKind::Image && a.image_data_base64.is_some());
    let written: &'r str = if !trimmed.is_empty() { trimmed } else if has_local_img { "Describe what you see in the attached image." } else { return Err(AppError::InvalidInput("Prompt cannot be empty.".into())); };
    if request.route.is_cloud() && cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Cloud routes are disabled while Offline Session is enabled.".into())); }
    if let Some(refusal) = cfg.security_profile().route_refusal(request.route) { return Err(AppError::SecurityProfileBlocked(refusal)); }
    let prompt = sent_text(request.route, written, &request.wording, cfg.firewall_snapshot.rewrite_mode, cfg.security_profile())?;
    if !attachments_stay_local(request) { return Err(AppError::InvalidInput("Attachments require a Local AI chat.".into())); }
    if request.route == DoorRoute::Local { validate_local_image_limits(&request.attachments)?; }
    if request.route.uses_spend_ledger() && runtime.door_state.spend_snapshot().corruption.is_some() {
        return Err(AppError::SecurityProfileBlocked("Paid cloud requests stay blocked until you reset the ledger in Apps & Firewall.".into()));
    }
    let rag_hits = if !request.continued && !request.omit_local_context && request.use_rag {
        let (rt_rag, q, approved) = (Arc::clone(runtime), prompt.to_string(), cfg.active_project().map(|p| p.approved_folders.clone()));
        tokio::task::spawn_blocking(move || rt_rag.search_rag_scoped(&q, 4, approved.as_deref())).await.ok().and_then(Result::ok).unwrap_or_default()
    } else { Vec::new() };
    let rag_context = (!rag_hits.is_empty()).then(|| LocalFolderRagIndex::format_context_block(&rag_hits, MAX_RAG_CONTEXT_CHARS));
    let history = recent_history(&request.history);
    let private_words = if request.omit_local_context { cfg.private_words.clone() } else { cfg.effective_private_words(None) };
    let scrub = scrub_with_cloak_core(&chat_scan_text(prompt, &request.attachments, rag_context.as_deref(), history), cfg.firewall_snapshot.mask_entities, &private_words);
    Ok(PreparedTurn { prompt, history, rag_hits, rag_context, scrub })
}

fn sent_text<'r>(route: DoorRoute, written: &'r str, wording: &'r TurnWording, rewrite_mode: FirewallRewriteMode, profile: SecurityProfile) -> Result<&'r str, AppError> {
    let locked = || AppError::SecurityProfileBlocked(format!("Prompt rewriting is locked ON with the '{}' security profile.", profile.title()));
    match wording {
        TurnWording::Reworded { text } if text.trim().is_empty() => Err(AppError::InvalidInput("Reword it to send.".into())),
        TurnWording::Reworded { text } => Ok(text.trim()),
        TurnWording::Original if profile.enforces_prompt_rewriting() => Err(locked()),
        TurnWording::Original => Ok(written),
        TurnWording::AsWritten if !route.rewords() => Ok(written),
        TurnWording::AsWritten if profile.enforces_prompt_rewriting() => Err(locked()),
        TurnWording::AsWritten if rewrite_mode == FirewallRewriteMode::Off => Ok(written),
        TurnWording::AsWritten => Err(AppError::InvalidInput("Rewording is on, so this message goes only once it is reworded on this PC.".into())),
    }
}

struct CloudRequest { body: Vec<u8>, masked_count: usize, redaction_map: RedactionMap, restores: bool, sent: SentRequestDto, fingerprint: String, pays: VenicePays, degraded_privacy_reason: Option<String> }
enum CloudPrepareOutcome { Ready(Box<CloudRequest>), NeuralPiiBlocked { reason: String, message: String } }

fn prepare_cloud_request(request: &ChatTurnRequest, cfg: &CloakConfig, turn: &PreparedTurn, neural_pii: &cloak_core::NeuralPiiManager) -> Result<CloudPrepareOutcome, AppError> {
    let scrub_secrets = request.allow_scrub_and_send && turn.scrub.secret_count > 0;
    let mut asked = json!({ "model": request.model, "messages": cloud_chat_messages(None, turn.history, turn.prompt, scrub_secrets), "stream": request.route == DoorRoute::Venice });
    if request.route == DoorRoute::Venice {
        asked["venice_parameters"] = json!({ "include_venice_system_prompt": false, "strip_thinking_response": true, "enable_web_search": "off" });
    }
    let raw_body = serde_json::to_vec(&asked).map_err(|_| AppError::InvalidInput("Couldn't send this message. Try again.".into()))?;
    let mut policy = cfg.privacy_shield_policy();
    if request.omit_local_context { policy.private_terms = cloak_core::PrivacyShieldPolicy::parse_private_terms(&cfg.private_words); }
    if request.allow_scrub_and_send { policy.block_secrets = false; }
    if request.allow_degraded_neural { policy.neural_pii_failure_policy = cloak_core::NeuralPIIFailurePolicy::AllowDegradedRegexOnly; }
    if policy.neural_pii && matches!(neural_pii.status(), cloak_core::NeuralPiiStatus::Installed) { let _ = neural_pii.refresh_install_state(true); }
    let mut redaction_map = RedactionMap::new();
    let protected = match PrivacyShield::protect_request_json_with_neural(&raw_body, &mut redaction_map, &policy, Some(neural_pii)) {
        Ok(p) => p,
        Err(PrivacyShieldError::NeuralPiiUnavailable { reason, message }) => return Ok(CloudPrepareOutcome::NeuralPiiBlocked { reason, message }),
        Err(PrivacyShieldError::SecretBlocked { message, .. }) => return Err(AppError::SecurityProfileBlocked(message)),
        Err(other) => return Err(AppError::InvalidInput(other.to_string())),
    };
    let pays = request.pays.unwrap_or(cfg.venice_pays);
    let ((spending_method, spending_detail), note_files) = (request.route.spending(pays), Vec::new());
    let fw = &cfg.firewall_snapshot;
    let sent = SentRequestDto {
        turn_id: request.turn_id.to_string(), sent_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        route: request.route, model: request.model.clone(), destination: request.route.destination_host().into(),
        via_tor: match request.route {
            DoorRoute::Local | DoorRoute::Antseed | DoorRoute::Blackthorn => false,
            DoorRoute::Near => fw.near_tor,
            DoorRoute::Zkapi => true,
            DoorRoute::PrimeInference => cfg.prime_tor,
            DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway => cfg.orbio_tor,
            DoorRoute::Pearl => cfg.pearl_tor,
            DoorRoute::Gray => cfg.gray_via_tor,
            _ => fw.token_tor,
        },
        message: protected_prompt(&protected.data).ok_or_else(unreadable_message)?,
        rewritten_locally: matches!(request.wording, TurnWording::Reworded { .. }),
        masked_count: protected.masked_count as u32, masked_kinds: masked_kinds(&redaction_map),
        secrets_scrubbed: if scrub_secrets { turn.scrub.secret_count as u32 } else { 0 },
        secret_kinds: if scrub_secrets { turn.scrub.secret_kinds.clone() } else { Vec::new() },
        earlier_messages: turn.history.len() as u32, note_files,
        spending_method: spending_method.into(), spending_detail: spending_detail.into(),
    };
    let fingerprint = request_fingerprint(&sent, &protected.data);
    Ok(CloudPrepareOutcome::Ready(Box::new(CloudRequest {
        body: protected.data, masked_count: protected.masked_count, redaction_map, restores: policy.mask_entities,
        sent, fingerprint, pays, degraded_privacy_reason: protected.degraded_privacy_reason,
    })))
}

fn request_fingerprint(sent: &SentRequestDto, body: &[u8]) -> String {
    let mut b = format!("{:?} {} {}\n", sent.route, sent.via_tor, sent.spending_method).into_bytes();
    b.extend_from_slice(body);
    sha256_hex(&b)
}
fn matches_review(request: &ChatTurnRequest, cloud: &CloudRequest) -> bool { request.reviewed.as_ref().is_none_or(|r| *r == cloud.fingerprint) }
fn secret_block_reason(scrub: &ScrubPreviewResult) -> String {
    let s = if scrub.secret_count == 1 { "1 secret".into() } else { format!("{} secrets", scrub.secret_count) };
    format!("Blocked before leaving this PC: detected {s} ({}). Scrub secrets or switch to Local AI.", scrub.secret_kinds.join(", "))
}
fn unreadable_message() -> AppError { AppError::InvalidInput("Could not read the outgoing message.".into()) }
fn append_context_chips(g: &mut Vec<String>, masked: usize, citations: Option<&[RagCitationDto]>) {
    if masked > 0 { g.push(if masked == 1 { "1 personal detail replaced".into() } else { format!("{masked} personal details replaced") }); }
    if let Some(c) = citations { g.push(if c.len() == 1 { "1 Library note".into() } else { format!("{} Library notes", c.len()) }); }
}
fn restore_bytes_if(restores: bool, bytes: Vec<u8>, map: &RedactionMap) -> (Vec<u8>, u32) {
    if restores { let (b, n) = PrivacyShield::restore_completion_json(&bytes, map); (b, n as u32) } else { (bytes, 0) }
}

#[allow(clippy::too_many_arguments)]
fn make_chat_activity(
    id: &str, timestamp: &str, route: DoorRoute, model: &str, status: &str, secrets_blocked: u32, entities_masked: u32,
    secret_kinds: Vec<String>, cost_micro_usd: u64, summary: String, privacy_mode: String, signature_status: Option<String>, redacted_wire_preview: String,
) -> ActivityEntryDto {
    ActivityEntryDto {
        id: id.into(), timestamp: timestamp.into(), app_name: "Cloak Chat".into(), route, model: model.into(),
        status: status.into(), secrets_blocked, entities_masked, secret_kinds, cost_micro_usd, summary,
        destination_host: route.destination_host().into(), privacy_mode, signature_status, redacted_wire_preview,
        prompt_tokens: None, completion_tokens: None, cached_prompt_tokens: None, cache_write_tokens: None,
    }
}

struct CloudTurnCtx<'a> {
    runtime: &'a Arc<CloakRuntime>, app: &'a AppHandle, cfg: &'a CloakConfig, request: &'a ChatTurnRequest,
    body: &'a [u8], redaction_map: &'a RedactionMap, restores: bool, masked_count: usize,
    citations: Option<&'a [RagCitationDto]>, sent_request: &'a SentRequestDto, sent_flag: AtomicBool, stopped: &'a watch::Receiver<bool>,
}
impl CloudTurnCtx<'_> {
    fn chips(&self, base: &[&str]) -> Vec<String> {
        let mut g: Vec<String> = base.iter().map(|s| (*s).to_string()).collect();
        append_context_chips(&mut g, self.masked_count, self.citations);
        g
    }
    fn announce(&self) { self.sent_flag.store(true, Ordering::SeqCst); let _ = self.app.emit(EVENT_CHAT_OUTGOING, self.sent_request); }
    fn stopped(&self, rail: &str, g: Vec<String>) -> CloudReply { CloudReply::stopped(rail, self.sent_flag.load(Ordering::SeqCst), g) }
    fn not_sent(&self, msg: &str, g: Vec<String>, summary: &str) -> CloudReply { CloudReply::failed(ChatTurnFailure::NotSent, msg.into(), g, summary.into()) }
    async fn sender(&self, rail: &str, g: Vec<String>) -> Result<Arc<SenderSidecarClient>, Box<CloudReply>> {
        if self.cfg.firewall_snapshot.token_tor && self.runtime.vm_sender().is_none() { return Err(Box::new(self.not_sent(START_CLOAK_WORDS, g, "Cloak isn't running"))); }
        self.runtime.ensure_sender_client().await.map_err(|_| Box::new(self.not_sent(&format!("{rail} couldn't start on this PC. Restart Cloak, then try again."), g, &format!("{rail} couldn't start"))))
    }
    fn finish_json(&self, rail: &str, raw: Vec<u8>, g: Vec<String>, sig: Option<NearSignatureDto>, att: Option<String>, with_tokens: bool) -> CloudReply {
        let tokens = with_tokens.then(|| completion_tokens(&raw)).flatten();
        let (rb, rc) = restore_bytes_if(self.restores, raw, self.redaction_map);
        CloudReply { tokens, restored_count: rc, ..CloudReply::completed(rail, &self.request.model, extract_assistant_text(&rb), sig, att, g) }
    }
}

async fn resolve_compat_route_auth(
    rt: &CloakRuntime,
    cfg: &CloakConfig,
    route: DoorRoute,
) -> Result<(bool, Option<String>), AppError> {
    if route == DoorRoute::Antseed {
        return Ok((false, Some(String::new())));
    }
    if route == DoorRoute::Blackthorn {
        let saved = lock_state(&rt.credentials)
            .ok()
            .and_then(|c| c.provider_api_key("blackthorn").map(str::to_string))
            .unwrap_or_default();
        return Ok((false, Some(saved)));
    }
    let via_tor = match route {
        DoorRoute::PrimeInference => cfg.prime_tor,
        DoorRoute::OrbioGateway => cfg.orbio_tor,
        DoorRoute::Pearl => cfg.pearl_tor,
        DoorRoute::Gray => cfg.gray_via_tor,
        _ => cfg.firewall_snapshot.token_tor,
    };
    let key = if route == DoorRoute::OrbioGateway {
        let svc = crate::orbio::shared_orbio(
            rt.data_dir.clone(),
            rt.tor_manager.socks_addr().map(|a| format!("socks5h://{a}")),
        );
        match svc.oauth().access_token(cfg.effective_security_profile(), via_tor, Utc::now()).await {
            Ok(tok) => Some((*tok).clone()),
            Err(cloak_core::OrbioError::TorNotQualified(msg)) => return Err(AppError::Runtime(msg)),
            Err(_) => lock_state(&rt.credentials)?.provider_api_key(route.as_str()).map(str::to_string),
        }
    } else {
        lock_state(&rt.credentials)?.provider_api_key(route.as_str()).map(str::to_string)
    };
    Ok((via_tor, key))
}

async fn compat_transport(rt: &CloakRuntime, via_tor: bool, identity: String) -> Result<cloak_door::CompatTransport, AppError> {
    if via_tor { Ok(cloak_door::CompatTransport::via_sender(rt.vm_sender().ok_or_else(|| AppError::Runtime(START_CLOAK_WORDS.into()))?, identity, true)) }
    else if let Ok(s) = rt.helper_sender().await { Ok(cloak_door::CompatTransport::via_sender(s, identity, false)) }
    else { cloak_door::CompatTransport::direct().map_err(|e| AppError::Runtime(e.message)) }
}

const CREDENTIALS_LOCKED_WORDS: &str = "Your saved wallets and API keys are currently locked by your OS keyring. Unlock your keyring and click Retry Unlock to continue.";

async fn dispatch_cloud_route(ctx: &CloudTurnCtx<'_>, on_reply: &Channel<String>, pays: VenicePays) -> Result<CloudReply, AppError> {
    let (rt, cfg, fw, model) = (ctx.runtime, ctx.cfg, &ctx.cfg.firewall_snapshot, &ctx.request.model);
    let profile = cfg.effective_security_profile();
    Ok(match ctx.request.route {
        DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey => ctx.not_sent(BOUNDLESS_BASE_UNAVAILABLE, vec![], "Boundless unavailable"),
        DoorRoute::Near => {
            let (locked, near_key) = { let grd = lock_state(&rt.credentials)?; (grd.is_locked(), grd.near_api_key().map(str::to_string)) };
            let mut g = ctx.chips(&["Encrypted end to end", transport_chip(fw.near_tor)]);
            if locked { return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked")); }
            match (near_key, NearRoute::pick(fw.near_tor, rt.tor_manager.socks_addr()), near_client(DoorRoute::Near).await) {
                (None, _, _) => ctx.not_sent(NEAR_KEY_WORDS, g, "No NEAR key"),
                (Some(_), None, _) => ctx.not_sent(NEAR_TOR_WORDS, g, "Tor isn't running"),
                (Some(key), Some(via), Ok(client)) if fw.near_require_signature => match unless_stopped(ctx.stopped, async {
                    ctx.announce();
                    client.ask(model, &key, ctx.body, via, cfg.proof_freshness.seconds(), false, true).await
                }).await {
                    None => ctx.stopped("NEAR TEE", g),
                    Some(Ok(res)) => {
                        rt.trust_state.check_passed(model, &res.proof, fw.near_tor);
                        let att = res.proof.summary();
                        g.push(att.clone());
                        ctx.finish_json("NEAR TEE", res.reply_bytes, g, Some(res.signature.into()), Some(att), true)
                    }
                    Some(Err(stop)) => {
                        note_failure("near", &stop.failure);
                        if trust_proofs::stop_drops_check(stop.failure.code) { rt.trust_state.check_stopped(model, stop.failure.code); }
                        let f = if stop.sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent };
                        match stop.signature_block {
                            Some(b) => CloudReply { near_signature: Some(b.into()), ..CloudReply::failed(f, "Cloak blocked this NEAR reply before showing it.".into(), g, "NEAR reply blocked by its signature check".into()) },
                            None => CloudReply::failed(f, format!("NEAR stopped before it answered. {}", stop.failure.message), g, "NEAR didn't answer".into()),
                        }
                    }
                },
                (Some(key), Some(via), Ok(client)) => {
                    let streamed_any = Arc::new(AtomicBool::new(false));
                    let sa = Arc::clone(&streamed_any);
                    match unless_stopped(ctx.stopped, async {
                        ctx.announce();
                        let mut handle = client.ask_stream(
                            model, &key, ctx.body, via, cfg.proof_freshness.seconds(), false, false,
                            None,
                        ).await?;
                        let mut shown = StreamingUnscrubber::new(ctx.redaction_map.clone());
                        let (mut raw_text, mut tokens, mut completed, mut failed_msg) = (String::new(), None, false, None::<String>);
                        while let Some(ev) = handle.rx.recv().await {
                            match ev {
                                cloak_door::StreamEvent::TextDelta { text: d } => {
                                    raw_text.push_str(&d);
                                    let display = if ctx.restores { shown.push(&d) } else { d };
                                    if !display.is_empty() {
                                        sa.store(true, Ordering::SeqCst);
                                        let _ = on_reply.send(display);
                                    }
                                }
                                cloak_door::StreamEvent::Completed { usage, .. } => {
                                    completed = true;
                                    tokens = usage.and_then(|u| Some(Tokens { input: u.prompt_tokens?, output: u.completion_tokens? }));
                                }
                                cloak_door::StreamEvent::Failed { message, .. } => {
                                    failed_msg = Some(message);
                                    break;
                                }
                                _ => {}
                            }
                        }
                        let meta = match handle.outcome.await {
                            Ok(Ok(meta)) => meta,
                            Ok(Err(stop)) => return Err(stop),
                            Err(_) => return Err(cloak_door::NearAskStop {
                                failure: cloak_door::DoorFailure::new(reqwest::StatusCode::BAD_GATEWAY, "near_failed", failed_msg.unwrap_or_else(|| "NEAR stream ended before completion.".into())),
                                sent: true, signature_block: None,
                            }),
                        };
                        if !completed {
                            return Err(cloak_door::NearAskStop {
                                failure: cloak_door::DoorFailure::new(reqwest::StatusCode::BAD_GATEWAY, "near_failed", failed_msg.unwrap_or_else(|| "NEAR stream ended before completion.".into())),
                                sent: true, signature_block: None,
                            });
                        }
                        Ok((raw_text, tokens, meta))
                    }).await {
                        None => ctx.stopped("NEAR TEE", g),
                        Some(Ok((raw_ans, tokens, meta))) => {
                            rt.trust_state.check_passed(model, &meta.proof, fw.near_tor);
                            let att = meta.proof.summary();
                            g.push(att.clone());
                            let (ans, rc) = if ctx.restores { ctx.redaction_map.restore_counting(&raw_ans) } else { (raw_ans, 0) };
                            CloudReply { tokens, restored_count: rc as u32, ..CloudReply::completed("NEAR TEE", model, Some(ans).filter(|t| !t.trim().is_empty()), Some(meta.signature.into()), Some(att), g) }
                        }
                        Some(Err(stop)) => {
                            note_failure("near", &stop.failure);
                            if trust_proofs::stop_drops_check(stop.failure.code) { rt.trust_state.check_stopped(model, stop.failure.code); }
                            let f = if stop.sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent };
                            match stop.signature_block {
                                Some(b) if streamed_any.load(Ordering::SeqCst) => CloudReply { near_signature: Some(b.into()), ..CloudReply::failed(f, "Cloak cleared this NEAR reply because its signature check failed after streaming.".into(), g, "NEAR reply cleared after signature check failed".into()) },
                                Some(b) => CloudReply { near_signature: Some(b.into()), ..CloudReply::failed(f, "Cloak blocked this NEAR reply before showing it.".into(), g, "NEAR reply blocked by its signature check".into()) },
                                None => CloudReply::failed(f, format!("NEAR stopped before it answered. {}", stop.failure.message), g, "NEAR didn't answer".into()),
                            }
                        }
                    }
                }
                (Some(_), Some(_), Err(err)) => { note_failure("near", &err); rt.trust_state.check_stopped(model, err.code); ctx.not_sent(&format!("Nothing was sent. {}", err.message), g, "NEAR helper missing") }
            }
        }
        DoorRoute::Phala => {
            let (locked, phala_key) = { let grd = lock_state(&rt.credentials)?; (grd.is_locked(), grd.provider_api_key("phala").map(str::to_string)) };
            let mut g = ctx.chips(&[transport_chip(fw.token_tor), "Verified TEE", "Zero retention"]);
            if locked { return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked")); }
            match (phala_key, NearRoute::pick(fw.token_tor, rt.tor_manager.socks_addr()), near_client(DoorRoute::Phala).await) {
                (None, _, _) => ctx.not_sent(PHALA_KEY_WORDS, g, "No Phala key"),
                (Some(_), None, _) => ctx.not_sent(PHALA_TOR_WORDS, g, "Tor isn't running"),
                (Some(key), Some(via), Ok(client)) => match unless_stopped(ctx.stopped, async { ctx.announce(); client.phala_ask(&key, ctx.body, via, cfg.proof_freshness.seconds()).await }).await {
                    None => ctx.stopped("Phala", g),
                    Some(Ok(res)) => {
                        let att = res.proof.summary();
                        g.push(att.clone());
                        CloudReply { phala_receipt: Some(res.receipt), phala_proof: Some(res.proof), ..ctx.finish_json("Phala", res.reply_bytes, g, None, Some(att), true) }
                    }
                    Some(Err(stop)) => {
                        note_failure("phala", &stop.failure);
                        let f = if stop.sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent };
                        let lead = if stop.failure.code == "phala_receipt_failed" { "Cloak withheld this Phala reply." } else { "Phala stopped before it answered." };
                        CloudReply::failed(f, format!("{lead} {}", stop.failure.message), g, "Phala didn't answer".into())
                    }
                },
                (Some(_), Some(_), Err(err)) => { note_failure("phala", &err); ctx.not_sent(&format!("Nothing was sent. {}", err.message), g, "Phala helper missing") }
            }
        }
        DoorRoute::Venice => {
            let base: &[&str] = if pays == VenicePays::Wallet { &[transport_chip(fw.token_tor), "Zero retention", "Pays per prompt in USDC on Base"] } else { &[transport_chip(fw.token_tor), "Zero retention"] };
            let g = ctx.chips(base);
            let identity = rt.chat_identity(&ctx.request.chat_id, DoorRoute::Venice)?;
            let mut shown = StreamingUnscrubber::new(ctx.redaction_map.clone());
            let mut show = |piece: &str| { let s = if ctx.restores { shown.push(piece) } else { piece.into() }; if !s.is_empty() { let _ = on_reply.send(s); } };
            let answered = |raw: StreamedReply, g: Vec<String>| {
                let (ans, rc) = if ctx.restores { ctx.redaction_map.restore_counting(&raw.text) } else { (raw.text, 0) };
                CloudReply { tokens: raw.tokens, venice_cost: raw.cost, restored_count: rc as u32, ..CloudReply::completed("Direct Venice", model, Some(ans).filter(|t| !t.trim().is_empty()), None, None, g) }
            };
            match pays {
                VenicePays::Key => {
                    let (locked, key) = { let grd = lock_state(&rt.credentials)?; (grd.is_locked(), grd.venice_api_key().map(str::to_string)) };
                    if locked { return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked")); }
                    let Some(key) = key else { return Ok(ctx.not_sent(VENICE_KEY_WORDS, g, "No Venice key")); };
                    let sender = match ctx.sender("Venice", g.clone()).await { Ok(s) => s, Err(r) => return Ok(*r) };
                    match unless_stopped(ctx.stopped, async { ctx.announce(); VeniceClient::new(sender, identity, fw.token_tor).stream_chat_completions(&key, model, ctx.body, &mut show).await }).await {
                        None => ctx.stopped("Direct Venice", g),
                        Some(Ok(raw)) => answered(raw, g),
                        Some(Err(err)) => {
                            note_failure("venice", &err);
                            if matches!(err.code, "venice_unavailable" | "venice_failed" | "venice_stream_failed" | "venice_upstream_error") { rt.forget_chat_identity(&ctx.request.chat_id); }
                            CloudReply::failed(if err.code == "venice_unavailable" { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent }, if err.code == "venice_other_model" { err.message } else { format!("Venice stopped before it answered. {}", err.message) }, g, "Venice didn't answer".into())
                        }
                    }
                }
                VenicePays::Wallet => {
                    funds::ensure_token_wallet(cfg, rt.vm_sender().is_some())?;
                    let (locked, wallet) = { let grd = lock_state(&rt.credentials)?; (grd.is_locked(), grd.wallet_address_for_kind(WalletKind::Venice).zip(grd.wallet_private_key_for_kind(WalletKind::Venice)).map(|(a, k)| (a.to_string(), Zeroizing::new(k.to_string())))) };
                    if locked { return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked")); }
                    let Some((address, key)) = wallet else { return Ok(ctx.not_sent(VENICE_WALLET_WORDS, g, "No Venice wallet")); };
                    let sender = match ctx.sender("Venice", g.clone()).await { Ok(s) => s, Err(r) => return Ok(*r) };
                    let client = VeniceClient::new(Arc::clone(&sender), identity, fw.token_tor);
                    match unless_stopped(ctx.stopped, async { let sign_in = sender.venice_sign_in(&key, &address, &client.chat_url()).await?; ctx.announce(); client.stream_wallet_chat_completions(&sign_in, model, ctx.body, &mut show).await }).await {
                        None => ctx.stopped("Direct Venice", g),
                        Some(Ok(raw)) => answered(raw, g),
                        Some(Err(stop)) => {
                            session_log::note("venice", stop.detail);
                            if matches!(stop.kind, VeniceStopKind::Unreachable | VeniceStopKind::Failed | VeniceStopKind::TorExitBlocked) { rt.forget_chat_identity(&ctx.request.chat_id); }
                            CloudReply::failed(if stop.sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent }, stop.kind.words(fw.token_tor).into(), g, stop.kind.title(fw.token_tor).into())
                        }
                    }
                }
            }
        }
        DoorRoute::Tempo => {
            let g = ctx.chips(&[transport_chip(fw.token_tor), "Pays per prompt in USDC.e on Tempo"]);
            let (locked, key) = { let grd = lock_state(&rt.credentials)?; (grd.is_locked(), grd.wallet_private_key_for_kind(WalletKind::Tempo).map(|k| Zeroizing::new(k.to_string()))) };
            if locked { return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked")); }
            let Some(key) = key else {
                return Ok(ctx.not_sent("Set up your Boundless Tempo wallet.\n\nCreate a local Tempo wallet in **Private Cloud** and add USDC.e to pay per request through Boundless over Tor.", g, "Boundless Tempo wallet required"));
            };
            let sender = match ctx.sender("Boundless", g.clone()).await { Ok(s) => s, Err(r) => return Ok(*r) };
            let Some(_tempo_lock) = unless_stopped(ctx.stopped, rt.tempo_gate.lock()).await else { return Ok(ctx.stopped("Boundless Tempo", g)); };
            if *ctx.stopped.borrow() { return Ok(ctx.stopped("Boundless Tempo", g)); }
            let (deposit, path, identity) = (rt.load_tempo_deposit(), rt.tempo_deposit_path(), rt.chat_identity(&ctx.request.chat_id, DoorRoute::Tempo)?);
            match unless_stopped(ctx.stopped, async {
                ctx.announce();
                sender.boundless_chat_completion(&key, deposit, ctx.body, &identity, fw.boundless_attribution && profile.allows_boundless_attribution(), move |s| write_owner_only_atomically(&path, s).map_err(|e| e.to_string())).await
            }).await {
                None => ctx.stopped("Boundless Tempo", g),
                Some(Ok(raw)) => ctx.finish_json("Boundless Tempo", raw, g, None, None, false),
                Some(Err(err)) => {
                    note_failure("payment", &err);
                    if matches!(err.code, "tor_down" | "tor_exit_blocked" | "sender_failed") { rt.forget_chat_identity(&ctx.request.chat_id); }
                    CloudReply::failed(ChatTurnFailure::MayHaveSent, format!("Boundless stopped before it answered. {}", err.message), g, "Boundless didn't answer".into())
                }
            }
        }
        DoorRoute::Surplus => {
            const UNCERTAIN: &str = "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base USDC balance in Private Cloud and clear the alert before sending again.";
            let mut g = ctx.chips(&[transport_chip(fw.token_tor), if cfg.surplus_require_zdr { "Zero Data Retention" } else { "Surplus marketplace" }]);
            let (locked, api_key, signing_wallet) = {
                let grd = lock_state(&rt.credentials)?;
                (grd.is_locked(), grd.surplus_api_key().map(str::to_string), grd.wallet_address_for_kind(WalletKind::Surplus).zip(grd.wallet_private_key_for_kind(WalletKind::Surplus)).map(|(a, k)| (a.to_string(), cloak_core::WalletSigningKey::new(k.to_string()))))
            };
            if locked { return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked")); }
            if api_key.is_none() && signing_wallet.is_none() && !(fw.token_tor && rt.vm_sender().is_none()) { return Ok(ctx.not_sent(cloak_door::SURPLUS_WALLET_WORDS, g, "No Surplus wallet or key")); }
            let sender = match ctx.sender("Surplus", g.clone()).await { Ok(s) => s, Err(r) => return Ok(*r) };
            let _surplus_lock = rt.surplus_gate.lock().await;
            let live = rt.door_state.config();
            if live.surplus_uncertain_payment.is_some() { return Ok(ctx.not_sent(UNCERTAIN, g, "Surplus uncertain payment guard active")); }
            let client = cloak_door::SurplusClient::new(sender, rt.chat_identity(&ctx.request.chat_id, DoorRoute::Surplus)?, fw.token_tor);
            let signed_guard = Arc::new(AtomicBool::new(false));
            let sg_cb = Arc::clone(&signed_guard);
            let eff_surplus_cap = if live.spend_policy.enabled { live.surplus_max_turn_micro_usd.min(live.spend_policy.per_call_limit_micro_usd) } else { live.surplus_max_turn_micro_usd };
            match unless_stopped(ctx.stopped, async {
                ctx.announce();
                let mut handle = client.chat_completions_stream(
                    ctx.body, Some(model), live.surplus_require_zdr, live.surplus_privacy_level, live.surplus_route_objective,
                    live.surplus_min_discount_pct, live.surplus_provider_pin.as_deref(), api_key.as_deref(),
                    signing_wallet.as_ref().map(|(a, k)| (a.as_str(), k)), eff_surplus_cap, live.surplus_prefer_permit2_upto,
                    Some(&live.spend_policy), ctx.restores.then(|| ctx.redaction_map.clone()),
                    |entry| { sg_cb.store(true, Ordering::SeqCst); rt.update_and_save_cfg(|c| c.surplus_uncertain_payment = Some(entry)).map(|_| ()).map_err(|e| e.to_string()) },
                    |_| {},
                ).await?;
                let (mut text, mut tokens, mut completed) = (String::new(), None, false);
                while let Some(ev) = handle.rx.recv().await {
                    match ev {
                        cloak_door::StreamEvent::TextDelta { text: d } => { text.push_str(&d); let _ = on_reply.send(d); }
                        cloak_door::StreamEvent::Completed { usage, .. } => {
                            completed = true;
                            tokens = usage.and_then(|u| Some(Tokens { input: u.prompt_tokens?, output: u.completion_tokens? }));
                        }
                        cloak_door::StreamEvent::Failed { code, message } => return Err(cloak_door::DoorFailure::new(reqwest::StatusCode::BAD_GATEWAY, "surplus_stream_failed", format!("{code}: {message}"))),
                        _ => {}
                    }
                }
                if !completed { return Err(cloak_door::DoorFailure::new(reqwest::StatusCode::BAD_GATEWAY, "surplus_stream_failed", "Surplus stream ended before completion.")); }
                Ok((text, tokens, handle.receipt))
            }).await {
                None => ctx.stopped("Surplus", g),
                Some(Ok((ans, tokens, receipt))) => {
                    if signed_guard.load(Ordering::SeqCst) && let Err(e) = rt.update_and_save_cfg(|c| c.surplus_uncertain_payment = None) { session_log::note("surplus", format!("failed clearing Surplus guard: {e}")); }
                    if let Some(ref p) = receipt.provider { g.push(format!("Served by {p}")); }
                    if let Some(ref c) = receipt.cost_usd { g.push(format!("Paid {c}")); }
                    CloudReply { tokens, cost_micro_usd: receipt.buyer_cost_micro_usd.unwrap_or(0), surplus_receipt: Some(receipt), ..CloudReply::completed("Surplus", model, Some(ans).filter(|t| !t.trim().is_empty()), None, None, g) }
                }
                Some(Err(err)) => {
                    note_failure("surplus", &err);
                    let f = if matches!(err.code, "surplus_unreachable" | "surplus_cap_exceeded" | "surplus_guard_persist_failed") { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent };
                    CloudReply::failed(f, format!("Surplus stopped before it answered. {}", err.message), g, "Surplus didn't answer".into())
                }
            }
        }
        DoorRoute::Zkapi => {
            let g = ctx.chips(&["Runs in the Sealed VM, which has no network card", "Tor and Cover Traffic always on", "Nothing links to your account or wallet"]);
            if !cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current()) {
                return Ok(ctx.not_sent("zkAPI Anon Inference is not yet available on this platform (requires sealed payment disk support).", g, "zkAPI unavailable on this platform"));
            }
            let Some(zkapi) = rt.current_zkapi_client() else { return Ok(ctx.not_sent("zkAPI Anon Inference needs the Sealed VM. Start it in **Private Cloud**, then try again.", g, "zkAPI sealed VM stopped")); };
            if *ctx.stopped.borrow() { return Ok(ctx.stopped("zkAPI sealed VM", g)); }
            let identity = rt.chat_identity(&ctx.request.chat_id, DoorRoute::Zkapi)?;
            ctx.announce();
            let asked = zkapi.chat_completion(ctx.body, &identity, stop_pressed(ctx.stopped.clone())).await;
            if let Err(err) = &asked && !matches!(err.code, "zkapi_unreachable" | "pay_frame_too_large" | "funding_required" | "withdrawal_pending" | "busy" | "invalid_model" | "model_budget_unavailable" | "invalid_request_error" | "request_cancelled" | "request_stopped") {
                rt.forget_chat_identity(&ctx.request.chat_id);
            }
            match asked {
                Err(_) if *ctx.stopped.borrow() => ctx.stopped("zkAPI sealed VM", g),
                Ok(raw) => ctx.finish_json("zkAPI sealed VM", raw, g, None, None, false),
                Err(err) => { note_failure("zkapi", &err); CloudReply::failed(ChatTurnFailure::MayHaveSent, format!("zkAPI stopped before it answered. {}\n\nCheck that Tor is connected and your zkAPI deposit is funded in **Private Cloud**.", err.message), g, "zkAPI didn't answer".into()) }
            }
        }
        DoorRoute::OrbioIncognito => {
            let via_tor = cfg.orbio_tor;
            let svc = crate::orbio::shared_orbio(rt.data_dir.clone(), rt.tor_manager.socks_addr().map(|a| format!("socks5h://{a}")));
            let mut g = ctx.chips(&[transport_chip(via_tor), "Orbio Incognito · Attested Private Text", "keyCustodyAppraised: false"]);
            let (provider, incognito_model, prompt, max_tokens) = match cloak_door::providers::parse_incognito_door_request(ctx.body) {
                Ok(v) => v, Err(err) => return Ok(ctx.not_sent(&err.message, g, "Unsupported by Orbio Incognito")),
            };
            let op_id = Uuid::new_v4();
            let req = cloak_core::orbio::OrbioPrivateTextRequest {
                provider, model: incognito_model, prompt, max_tokens, via_tor, estimated_cost_micro_usd: None,
                operation_id: Some(op_id), grant_id: None, caller: cloak_core::GrantCaller::NativeChat,
            };
            ctx.announce();
            let (svc_cancel, mut stopped_rx) = (Arc::clone(&svc), ctx.stopped.clone());
            let cancel_watcher = tokio::spawn(async move { if stopped_rx.wait_for(|s| *s).await.is_ok() { svc_cancel.cancel_operation(op_id); } });
            let res = svc.run_private_text_with_sink(profile, &req, &cfg.spend_policy, &rt.door_state, |_| {}).await;
            cancel_watcher.abort();
            if *ctx.stopped.borrow() && res.is_err() {
                ctx.stopped("Orbio Incognito", g)
            } else {
                match res {
                    Ok(res) => {
                        g.extend([format!("Serving provider: {}", res.provider.display_name()), "Evidence verified for this response".into()]);
                        let tokens = res.receipt.prompt_tokens.zip(res.receipt.completion_tokens).map(|(input, output)| Tokens { input, output });
                        CloudReply { tokens, ..CloudReply::completed("Orbio Incognito", model, Some(res.text), None, None, g) }
                    }
                    Err(err) => {
                        use cloak_core::orbio::OrbioError as E;
                        let pre = matches!(err, E::ProfileBlocked(_) | E::CapabilityUnsupported(_) | E::NotConnected | E::ScopeRequired(_) | E::ConsentRequired(_) | E::RefreshUncertain(_) | E::WorkerUnavailable(_) | E::BrokerBlocked(_) | E::TorNotQualified(_) | E::TrustPolicyOutdated(_) | E::BudgetRejected(_));
                        CloudReply::failed(if pre { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent }, if pre { err.to_string() } else { format!("{} ({err})", cloak_core::orbio::AMBIGUOUS_CHARGE_NOTICE) }, g, "Orbio Incognito didn't verify".into())
                    }
                }
            }
        }
        route
        @ (DoorRoute::PrimeInference
        | DoorRoute::OpenRouter
        | DoorRoute::Engy
        | DoorRoute::DeepInfra
        | DoorRoute::AkashMl
        | DoorRoute::Dolphin
        | DoorRoute::Fireworks
        | DoorRoute::Lutheos
        | DoorRoute::Morph
        | DoorRoute::Malibu
        | DoorRoute::Antseed
        | DoorRoute::Chutes
        | DoorRoute::OrbioGateway
        | DoorRoute::Pearl
        | DoorRoute::Blackthorn
        | DoorRoute::Gray) => {
            let pid = route.as_str();
            let (via_tor, key) = match resolve_compat_route_auth(rt, cfg, route).await {
                Ok(v) => v,
                Err(AppError::Runtime(msg)) => {
                    let g = ctx.chips(&[transport_chip(cfg.orbio_tor), "Standard Cloud Gateway (not Incognito attested)"]);
                    return Ok(ctx.not_sent(&msg, g, "Tor isn't running"));
                }
                Err(err) => return Err(err),
            };
            let transport_label = if route == DoorRoute::Antseed {
                "Local P2P buyer (127.0.0.1:8377)"
            } else if route == DoorRoute::Blackthorn {
                "Local Blackthorn GPU-CC bridge (127.0.0.1)"
            } else {
                transport_chip(via_tor)
            };
            let mut base = vec![transport_label];
            if route == DoorRoute::Chutes { base.push("Standard HTTPS (not client-encrypted)"); }
            if route == DoorRoute::OrbioGateway { base.push("Standard Cloud Gateway (not Incognito attested)"); }
            if route == DoorRoute::AkashMl { base.push("Transient · 30d error-log exception"); }
            if route == DoorRoute::Malibu { base.push("Apple Silicon pool · weight hashes only (no compute proof)"); }
            if route == DoorRoute::Gray { base.push("Intel TDX gateway · serving hosts see plaintext"); }
            if route == DoorRoute::Pearl {
                base.push(cfg.pearl_residency.label());
                base.push(cloak_core::load_pearl_state(&rt.data_dir).profile.store_prompts.honesty_label());
            }
            if route == DoorRoute::Antseed { base.push("P2P peer sees plaintext · Base USDC buyer deposit"); }
            let g = ctx.chips(&base);
            match key {
                None if lock_state(&rt.credentials)?.is_locked() => ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked"),
                None => ctx.not_sent(&if route == DoorRoute::OrbioGateway { "Connect your Orbio account in Private Cloud → Orbio.".into() } else { format!("Add your {} API key in Private Cloud.", route.display_name()) }, g, &format!("No {} key", route.display_name())),
                Some(_) if via_tor && rt.vm_sender().is_none() => ctx.not_sent(START_CLOAK_WORDS, g, "Cloak isn't running"),
                Some(key) => {
                    let mut pearl_guard = if route == DoorRoute::Pearl {
                        match crate::pearl::reserve_pearl_chat_turn(&rt.data_dir, model, ctx.body.len()) {
                            Ok(guard) => Some(guard),
                            Err(reason) => return Ok(ctx.not_sent(&reason, g, "Pearl spend cap reached")),
                        }
                    } else {
                        None
                    };
                    match if matches!(route, DoorRoute::Antseed | DoorRoute::Blackthorn) {
                        cloak_door::CompatTransport::direct().map_err(|e| AppError::Runtime(e.message))
                    } else {
                        compat_transport(rt, via_tor, rt.chat_identity(&ctx.request.chat_id, route)?).await
                    } {
                        Err(_) => {
                            crate::pearl::release_pearl_chat_turn_pre_charge(&mut pearl_guard);
                            ctx.not_sent(&format!("{} couldn't start on this PC. Restart Cloak, then try again.", route.display_name()), g, &format!("{} couldn't start", route.display_name()))
                        }
                        Ok(tr) => {
                            let settings = CloudRouteSettings::from_config(cfg);
                            if let Some(ref mut guard) = pearl_guard { guard.mark_sent(); }
                            let pearl_progress = std::sync::Mutex::new((
                                String::new(),
                                Option::<String>::None,
                                Option::<String>::None,
                                Option::<cloak_core::NormalizedTokenUsage>::None,
                            ));
                            let emit_pearl_update = || {
                                if let Some(app) = rt.app_handle.get() {
                                    let _ = app.emit("cloak://pearl-state-updated", ());
                                }
                            };
                            match unless_stopped(ctx.stopped, async {
                                ctx.announce();
                                let mut rx = cloak_door::compat_stream(route, &settings, &key, ctx.body.to_vec(), ctx.restores.then(|| ctx.redaction_map.clone()), tr).await?;
                                let (mut text, mut tokens, mut served_host, mut request_id, mut norm_usage) = (String::new(), None, None, None, None);
                                while let Some(ev) = rx.recv().await {
                                    match ev {
                                        cloak_door::StreamEvent::Started { upstream_request_id, served_host: h, .. } => {
                                            if !h.is_empty() { served_host = Some(h.clone()); }
                                            if upstream_request_id.is_some() { request_id = upstream_request_id.clone(); }
                                            if let Ok(mut g) = pearl_progress.lock() {
                                                if !h.is_empty() { g.1 = Some(h); }
                                                if upstream_request_id.is_some() { g.2 = upstream_request_id; }
                                            }
                                        }
                                        cloak_door::StreamEvent::TextDelta { text: d } => {
                                            text.push_str(&d);
                                            if let Ok(mut g) = pearl_progress.lock() { g.0.push_str(&d); }
                                            let _ = on_reply.send(d);
                                        }
                                        cloak_door::StreamEvent::UsageUpdate { usage, .. } => {
                                            tokens = usage.prompt_tokens.zip(usage.completion_tokens).map(|(input, output)| Tokens { input, output });
                                            if let Ok(mut g) = pearl_progress.lock() { g.3 = Some(usage.clone()); }
                                            norm_usage = Some(usage);
                                        }
                                        cloak_door::StreamEvent::Completed { usage: Some(u), .. } => {
                                            tokens = u.prompt_tokens.zip(u.completion_tokens).map(|(input, output)| Tokens { input, output });
                                            if let Ok(mut g) = pearl_progress.lock() { g.3 = Some(u.clone()); }
                                            norm_usage = Some(u);
                                        }
                                        cloak_door::StreamEvent::Failed { code, message } => {
                                            if route == DoorRoute::Pearl && !text.is_empty() {
                                                crate::pearl::settle_pearl_chat_turn(&mut pearl_guard, &rt.data_dir, model, served_host.as_deref(), request_id.as_deref(), norm_usage.as_ref(), "partial_stream", true, false, &format!("Partial stream via Pearl: {message}"));
                                            }
                                            return Err(cloak_door::DoorFailure::new(reqwest::StatusCode::BAD_GATEWAY, "provider_stream_failed", format!("{code}: {message}")));
                                        }
                                        _ => {}
                                    }
                                }
                                Ok((text, tokens, served_host, request_id, norm_usage))
                            }).await {
                                None => {
                                    if route == DoorRoute::Pearl {
                                        let (partial_txt, s_host, req_id, u) = pearl_progress.lock().map(|g| g.clone()).unwrap_or_default();
                                        crate::pearl::settle_pearl_chat_turn(&mut pearl_guard, &rt.data_dir, model, s_host.as_deref(), req_id.as_deref(), u.as_ref(), "client_stopped", !partial_txt.is_empty(), true, "Client stream stopped via Pearl");
                                        emit_pearl_update();
                                    }
                                    ctx.stopped(route.display_name(), g)
                                }
                                Some(Ok((ans, tokens, served_host, request_id, norm_usage))) => {
                                    if route == DoorRoute::Pearl {
                                        crate::pearl::settle_pearl_chat_turn(&mut pearl_guard, &rt.data_dir, model, served_host.as_deref(), request_id.as_deref(), norm_usage.as_ref(), "completed", false, false, &format!("Completed via Pearl {}", cfg.pearl_residency.label()));
                                        emit_pearl_update();
                                    }
                                    CloudReply { tokens, ..CloudReply::completed(route.display_name(), model, Some(ans).filter(|t| !t.trim().is_empty()), None, None, g) }
                                }
                                Some(Err(err)) => {
                                    note_failure(pid, &err);
                                    let (partial_txt, s_host, req_id, u) = pearl_progress.lock().map(|g| g.clone()).unwrap_or_default();
                                    let had_partial = !partial_txt.is_empty();
                                    let pre_charge = !had_partial
                                        && (matches!(err.code, "provider_unreachable" | "engy_no_eligible_worker" | "chutes_attestation_failed" | "chutes_e2ee_not_configured")
                                            || (route == DoorRoute::Pearl && crate::pearl::is_pearl_pre_charge_code(err.code)));
                                    if route == DoorRoute::Pearl {
                                        if pre_charge {
                                            crate::pearl::release_pearl_chat_turn_pre_charge(&mut pearl_guard);
                                        } else {
                                            crate::pearl::settle_pearl_chat_turn(&mut pearl_guard, &rt.data_dir, model, s_host.as_deref(), req_id.as_deref(), u.as_ref(), if had_partial { "partial_stream" } else { "failed" }, had_partial, false, &format!("Ambiguous Pearl failure: {}", err.message));
                                        }
                                        emit_pearl_update();
                                    }
                                    let f = if pre_charge { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent };
                                    let summary_msg = if had_partial {
                                        format!("{} stream ended early after emitting partial output. {}", route.display_name(), err.message)
                                    } else {
                                        format!("{} stopped before it answered. {}", route.display_name(), err.message)
                                    };
                                    CloudReply::failed(f, summary_msg, g, if had_partial { format!("{} stream ended early", route.display_name()) } else { format!("{} didn't answer", route.display_name()) })
                                }
                            }
                        }
                    }
                }
            }
        }
        route @ (DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified) => {
            let via_tor = fw.token_tor;
            let base = if route == DoorRoute::OpenGradientPrivate {
                vec![transport_chip(via_tor), "Confidential OHTTP (HPKE)", "RSA-PSS Verified Locally"]
            } else {
                vec![transport_chip(via_tor), "Pinned TEE TLS · Base $OPG x402", "RSA-PSS Verified Locally"]
            };
            let g = ctx.chips(&base);
            if via_tor && rt.tor_manager.socks_addr().is_none() {
                return Ok(ctx.not_sent("Tor isn't running. Start Tor in Cloud AI or disable Tor routing.", g, "Tor isn't running"));
            }
            let body_val: Value = serde_json::from_slice(ctx.body).unwrap_or_else(|_| json!({}));
            let svc = opengradient::opengradient_service(rt);
            let res = if route == DoorRoute::OpenGradientPrivate {
                unless_stopped(ctx.stopped, async {
                    ctx.announce();
                    svc.run_private_ohttp(profile, &body_val, via_tor, &cfg.spend_policy, Some(&rt.door_state)).await
                }).await
            } else {
                if lock_state(&rt.credentials)?.is_locked() {
                    return Ok(ctx.not_sent(CREDENTIALS_LOCKED_WORDS, g, "Saved credentials locked"));
                }
                let Some((addr, key)) = opengradient::opengradient_wallet(rt)? else {
                    return Ok(ctx.not_sent("Create and fund an OpenGradient Base $OPG wallet in Cloud AI → OpenGradient first.", g, "No OpenGradient wallet"));
                };
                unless_stopped(ctx.stopped, async {
                    ctx.announce();
                    svc.run_verified_x402(profile, &body_val, &key, &addr, None, via_tor, &cfg.spend_policy, Some(&rt.door_state)).await
                }).await
            };
            match res {
                None => ctx.stopped(route.display_name(), g),
                Some(Ok(ok)) => {
                    let ans = if !ok.text.is_empty() { ok.text } else { ok.body.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").to_string() };
                    if !ans.is_empty() { let _ = on_reply.send(ans.clone()); }
                    let tokens = ok.body.get("usage").and_then(|u| Some(Tokens { input: u.get("prompt_tokens")?.as_u64()?, output: u.get("completion_tokens")?.as_u64()? }));
                    CloudReply { tokens, ..CloudReply::completed(route.display_name(), model, Some(ans).filter(|t| !t.trim().is_empty()), None, None, g) }
                }
                Some(Err(err)) => {
                    let pre_dispatch = err.is_definite_pre_dispatch();
                    let df = cloak_door::providers::map_opengradient_error(err);
                    note_failure(route.as_str(), &df);
                    let f = if pre_dispatch { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent };
                    CloudReply::failed(f, format!("{} stopped before it answered. {}", route.display_name(), df.message), g, format!("{} didn't answer", route.display_name()))
                }
            }
        }
        DoorRoute::Local => unreachable!(),
    })
}

fn record_cloud_usage_receipt(rt: &CloakRuntime, turn_id: &str, route: DoorRoute, model: &str, pays: VenicePays, cloud: &CloudReply) -> Option<cloak_core::CloudUsageReceipt> {
    if cloud.failure.is_some() || cloud.stopped { return None; }
    let (pt, ct) = (cloud.tokens.as_ref().map(|t| t.input), cloud.tokens.as_ref().map(|t| t.output));
    let total_tokens = match (pt, ct) { (Some(p), Some(c)) => Some(p.saturating_add(c)), (p, c) => p.or(c) };
    let nz = (cloud.cost_micro_usd > 0).then_some(cloud.cost_micro_usd);
    use cloak_core::{CloudCostSource as CS, CloudFundingKind as FK};
    let (fk, cs, cm, rl) = match route {
        DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey => return None,
        DoorRoute::Surplus => (FK::WalletPayment, if nz.is_some() { CS::Reported } else { CS::Unknown }, nz, "Base USDC (Surplus)"),
        DoorRoute::Venice => match pays { VenicePays::Key => (FK::AccountCredit, CS::Unknown, nz, "Venice API Key"), VenicePays::Wallet => (FK::WalletPayment, CS::Unknown, nz, "Base USDC (Venice)") },
        DoorRoute::Tempo => (FK::WalletPayment, CS::Unknown, nz, "Tempo USDC.e"),
        DoorRoute::Zkapi => (FK::WalletPayment, CS::Unknown, None, "zkAPI ETH"),
        DoorRoute::Near => (FK::AccountCredit, CS::Unknown, None, "NEAR TEE"),
        DoorRoute::Phala => (FK::AccountCredit, CS::Unknown, nz, "Phala"),
        DoorRoute::Pearl => (FK::AccountCredit, CS::Unknown, nz, "Pearl Inference"),
        DoorRoute::Blackthorn => (FK::AccountCredit, CS::Unknown, nz, "Arcium Blackthorn"),
        DoorRoute::PrimeInference => (FK::AccountCredit, CS::Unknown, nz, "Prime Inference"),
        DoorRoute::OpenRouter => (FK::AccountCredit, CS::Unknown, nz, "OpenRouter"),
        DoorRoute::Engy => (FK::AccountCredit, CS::Unknown, nz, "Engy (SN53)"),
        DoorRoute::DeepInfra => (FK::AccountCredit, CS::Unknown, nz, "DeepInfra"),
        DoorRoute::AkashMl => (FK::AccountCredit, CS::Unknown, nz, "AkashML"),
        DoorRoute::Dolphin => (FK::AccountCredit, CS::Unknown, nz, "Dolphin"),
        DoorRoute::Fireworks => (FK::AccountCredit, CS::Unknown, nz, "Fireworks"),
        DoorRoute::Lutheos => (FK::AccountCredit, CS::Unknown, nz, "Lutheos"),
        DoorRoute::Morph => (FK::AccountCredit, CS::Unknown, nz, "Morph"),
        DoorRoute::Malibu => (FK::AccountCredit, CS::Unknown, nz, "Malibu"),
        DoorRoute::Gray => (FK::AccountCredit, CS::Unknown, nz, "Gray.ai gCREDIT"),
        DoorRoute::Antseed => (FK::WalletPayment, CS::Unknown, nz, "Antseed P2P (Base USDC)"),
        DoorRoute::Chutes => (FK::AccountCredit, CS::Unknown, nz, "Chutes (SN64)"),
        DoorRoute::OrbioIncognito => (FK::AccountCredit, CS::Unknown, nz, "Orbio Incognito (Attested)"),
        DoorRoute::OrbioGateway => (FK::AccountCredit, CS::Unknown, nz, "Orbio Gateway"),
        DoorRoute::OpenGradientPrivate => (FK::AccountCredit, CS::Unknown, nz, "OpenGradient Private (OHTTP)"),
        DoorRoute::OpenGradientVerified => (FK::WalletPayment, CS::Unknown, nz, "OpenGradient Verified (Base $OPG)"),
        DoorRoute::Local => (FK::AccountCredit, CS::Unknown, Some(0), "Local PC"),
    };
    let note = cloud.surplus_receipt.as_ref().and_then(|r| r.provider.as_ref()).map(|p| format!("Served by {p}"));
    let receipt = cloak_core::CloudUsageReceipt {
        funding_kind: fk, cost_source: cs, status: cloak_core::CloudUsageStatus::Settled, prompt_tokens: pt, completion_tokens: ct,
        total_tokens, cached_input_tokens: None, reasoning_tokens: None, compute_value_micro_usd: cm, diem_credits_micro_usd: None,
        usd_credits_micro_usd: None, eth_spent_gwei: None, rail_label: Some(rl.into()), note: note.clone(),
        upstream_request_id: None, cancellation_confirmed: None, metering_delay_warning: false,
    };
    rt.parity.record_cloud_activity(cloak_core::CloudActivityEvent {
        id: turn_id.into(), timestamp: Utc::now(), source: "chat".into(), app_name: "Cloak Chat".into(),
        provider: route.display_name().into(), model: model.into(), funding_kind: fk, cost_source: cs, status: receipt.status,
        prompt_tokens: pt, completion_tokens: ct, compute_value_micro_usd: cm, diem_credits_micro_usd: None,
        usd_credits_micro_usd: None, eth_spent_gwei: None, rail_label: rl.into(), note,
    });
    Some(receipt)
}

fn authorize_chat_spend(rt: &CloakRuntime, cfg: &CloakConfig, req: &ChatTurnRequest, pays: VenicePays, body_len: usize) -> Result<Option<(Uuid, u64)>, String> {
    if !req.route.uses_spend_ledger() || req.route == DoorRoute::OrbioIncognito { return Ok(None); }
    use cloak_core::{PaymentNetworkId as Net, SpendDecision as SD, SpendFundingKind as FK, orbio::OrbioSpendSink};
    let (fk, net, prov, asset) = match (req.route, pays) {
        (DoorRoute::Zkapi, _) => (FK::WalletPayment, Some(Net::Ethereum), "zkapi", "ETH"), (DoorRoute::Venice, VenicePays::Key) => (FK::AccountCredit, None, "venice", "Venice credits"),
        (DoorRoute::Venice, VenicePays::Wallet) => (FK::WalletPayment, Some(Net::Base), "venice", "USDC"), (DoorRoute::Surplus, _) => (FK::WalletPayment, Some(Net::Base), "surplus", "USDC"),
        (DoorRoute::Tempo | DoorRoute::Local, _) => (FK::WalletPayment, Some(Net::Tempo), "boundless", "USDC.e"), (r, _) => (FK::AccountCredit, None, r.as_str(), "account credits"),
    };
    let est = (((body_len as u64).saturating_add(2) / 3).max(1).saturating_mul(5).saturating_add(61_440)).max(50_000);
    let max_micro_usd = if req.route == DoorRoute::Surplus { (if cfg.spend_policy.enabled { cfg.surplus_max_turn_micro_usd.min(cfg.spend_policy.per_call_limit_micro_usd) } else { cfg.surplus_max_turn_micro_usd }).max(1) } else { est };
    let quote = cloak_core::SpendQuote { idempotency_key: format!("chat:{}:{}:{}:{}", req.turn_id, req.route.as_str(), req.model, Utc::now().timestamp_millis()), app_id: None, service: "chat".into(), provider: prov.into(), recipient: None, network: net, expected_chain_id: net.map(Net::chain_id), asset: asset.into(), max_micro_usd, leaves_this_device: format!("Cloak Chat · {}", req.route.display_name()), funding_kind: fk };
    match OrbioSpendSink::authorize(&rt.door_state, &quote, &cfg.spend_policy, Utc::now()) { SD::Approved { reservation_id } => Ok(Some((reservation_id, est))), SD::IdempotentReplay { .. } => Ok(None), SD::Rejected(rej) => Err(rej.to_string()) }
}

async fn answer_chat_turn(
    mut request: ChatTurnRequest, on_reply: &Channel<String>, stopped: watch::Receiver<bool>, app: &AppHandle, runtime: &Arc<CloakRuntime>,
) -> Result<ChatTurnResponse, AppError> {
    if request.omit_local_context { request.use_rag = false; }
    let cfg = runtime.door_state.config();
    let mut turn = prepare_turn(&request, &cfg, runtime).await?;
    let mut citations = (!turn.rag_hits.is_empty()).then(|| turn.rag_hits.iter().map(RagCitationDto::from).collect::<Vec<_>>());
    let (fw, now, turn_id) = (&cfg.firewall_snapshot, Utc::now().to_rfc3339(), request.turn_id.to_string());

    if blocks_before_send(&request, fw.block_secrets, turn.scrub.secret_count) {
        let decision = if fw.tripwire_hud {
            let _tw_gate = runtime.tripwire_gate.lock().await;
            let (tx, rx) = oneshot::channel();
            if let Ok(mut slot) = lock_state(&runtime.active_tripwire_reply) { *slot = Some((turn_id.clone(), tx)); }
            let d = if present_tripwire_hud(app, runtime, TripwirePromptEvent { id: turn_id.clone(), app_name: "Cloak Chat".into(), destination: request.route.display_name().into(), secret_kinds: turn.scrub.secret_kinds.clone(), can_reroute_local: true, timeout_seconds: 8 }).is_ok() {
                match tokio::time::timeout(Duration::from_secs(9), rx).await { Ok(Ok(d)) => d, _ => TripwireDecision::Block }
            } else { TripwireDecision::Block };
            if let Ok(mut slot) = lock_state(&runtime.active_tripwire_reply) && slot.as_ref().is_some_and(|(id, _)| id == &turn_id) { slot.take(); }
            if let Ok((Some(_), has_newer)) = take_matching_tripwire(&runtime.active_tripwire, &turn_id) && !has_newer { hide_and_hibernate(app, "tripwire", None); }
            d
        } else { TripwireDecision::Block };
        match decision {
            TripwireDecision::ScrubAndSend => {
                drop(turn);
                request.allow_scrub_and_send = true;
                turn = prepare_turn(&request, &cfg, runtime).await?;
            }
            TripwireDecision::RerouteLocal => {
                drop(turn);
                request.route = DoorRoute::Local;
                request.model = cfg.default_model.clone();
                turn = prepare_turn(&request, &cfg, runtime).await?;
                citations = (!turn.rag_hits.is_empty()).then(|| turn.rag_hits.iter().map(RagCitationDto::from).collect::<Vec<_>>());
            }
            TripwireDecision::Block => {
                let reason = secret_block_reason(&turn.scrub);
                let scrub = turn.scrub;
                let summary = match scrub.secret_count { 1 => format!("Blocked 1 secret before {}", request.route.display_name()), n => format!("Blocked {n} secrets before {}", request.route.display_name()) };
                runtime.record_ui_activity(make_chat_activity(&turn_id, &now, request.route, &request.model, "blocked", scrub.secret_count as u32, scrub.entity_count as u32, scrub.secret_kinds.clone(), 0, summary, "Blocked before sending".into(), None, format!("Found {}. Nothing was sent.", scrub.secret_kinds.join(", "))));
                emit_snapshot(app, runtime);
                return Ok(ChatTurnResponse {
                    id: turn_id, route: request.route, model: request.model, reply: reason.clone(), blocked: true, block_reason: Some(reason),
                    secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds, entities_masked: scrub.entity_count as u32,
                    guarantees: vec!["Nothing sent".into(), "Secret never saved".into()], timestamp: now, citations, ..Default::default()
                });
            }
        }
    }

    if request.route == DoorRoute::Local {
        let scrub = turn.scrub;
        let needs_vision = sent_images(&request.attachments).next().is_some() || turn.history.iter().any(|m| sent_images(&m.attachments).next().is_some());
        if request.local_server_url != cfg.local_server_url {
            return Ok(ChatTurnResponse {
                id: turn_id, route: DoorRoute::Local, model: request.model, timestamp: now, failure: Some(ChatTurnFailure::NotSent),
                reply: "The Local AI destination changed. Check the selected model and ask again.".into(), ..Default::default()
            });
        }
        if needs_vision && cfg.local_server_url.is_none() {
            let st = runtime.managed_llama.status();
            if st.running && !st.has_vision_mmproj && let Some(mid) = st.model_id.as_deref()
                && let Ok(spec) = find_curated_model(mid, None) && inspect_model_on_disk(&default_models_dir(&runtime.data_dir), spec).mmproj_path.is_some()
                && let Err(err) = start_managed_llama_internal(runtime, mid, true).await
            {
                return Ok(ChatTurnResponse {
                    id: turn_id, route: DoorRoute::Local, model: request.model, timestamp: now, failure: Some(ChatTurnFailure::NotSent),
                    reply: format!("Could not load vision support within memory limits: {err}"), ..Default::default()
                });
            }
        }
        let local_ctx = if request.omit_local_context { None } else { local_memory::build_local_context_prefix(&runtime.data_dir, &cfg) };
        let messages = local_chat_messages(local_ctx.as_deref(), turn.rag_context.as_deref(), turn.history, turn.prompt, &request.attachments);
        let LocalReply { reply, model: used_model, mut guarantees, failure, stopped: local_stopped } =
            unless_stopped(&stopped, dispatch_local_loopback(runtime, &cfg, &request.model, &messages, scrub.secret_count, |p| { let _ = on_reply.send(p.into()); })).await.unwrap_or_else(|| LocalReply::stopped(&request.model));
        append_context_chips(&mut guarantees, 0, citations.as_deref());
        let summary = match (local_stopped, failure) { (true, _) => "Stopped before Local AI finished", (false, None) => "Local AI answered · $0.00", (false, Some(_)) => "Local AI did not answer" };
        let (destination, preview) = match (failure, cfg.local_server_url.is_some()) {
            (Some(ChatTurnFailure::NotSent), _) => ("None", "Nothing was sent."),
            (_, true) => ("Local server", "Processing location unverified. The server may have forwarded the request."),
            (_, false) => ("This PC", STAYED_LOCAL),
        };
        let mut activity = make_chat_activity(&turn_id, &now, DoorRoute::Local, &used_model, "allowed", 0, 0, Vec::new(), 0, summary.into(), guarantees.join(" · "), None, preview.into());
        activity.destination_host = destination.into();
        runtime.record_ui_activity(activity);
        emit_snapshot(app, runtime);
        return Ok(ChatTurnResponse { id: turn_id, route: DoorRoute::Local, model: used_model, reply, failure, stopped: local_stopped, secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds, guarantees, timestamp: now, citations, ..Default::default() });
    }

    let prepared = match prepare_cloud_request(&request, &cfg, &turn, &runtime.neural_pii)? {
        CloudPrepareOutcome::Ready(p) => p,
        CloudPrepareOutcome::NeuralPiiBlocked { reason, message } => {
            let scrub = turn.scrub;
            runtime.record_ui_activity(make_chat_activity(&turn_id, &now, request.route, &request.model, "blocked", 0, 0, Vec::new(), 0, format!("Blocked before {} (Smart masking unavailable)", request.route.display_name()), "Smart masking unavailable · Blocked".into(), None, format!("{reason} Nothing was sent.")));
            emit_snapshot(app, runtime);
            return Ok(ChatTurnResponse {
                id: turn_id, route: request.route, model: request.model, reply: message.clone(), blocked: true, block_reason: Some(message),
                failure: Some(ChatTurnFailure::NotSent), secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds,
                guarantees: vec!["Nothing sent".into(), "Smart masking unavailable".into()], timestamp: now, citations,
                neural_pii_blocked: true, degraded_privacy_reason: Some(reason), ..Default::default()
            });
        }
    };
    if !matches_review(&request, &prepared) { return Err(AppError::InvalidInput(REVIEW_CHANGED.into())); }
    let scrub = turn.scrub;
    let CloudRequest { body, masked_count, redaction_map, restores, sent: mut sent_request, pays, degraded_privacy_reason, .. } = *prepared;
    let spend_hold = match authorize_chat_spend(runtime, &cfg, &request, pays, body.len()) {
        Ok(h) => h,
        Err(reason) => {
            runtime.record_ui_activity(make_chat_activity(&turn_id, &now, request.route, &request.model, "blocked", 0, masked_count as u32, Vec::new(), 0, format!("Blocked by Spend Guardrails before {}", request.route.display_name()), "Spend Guardrails · Blocked".into(), None, reason.clone()));
            emit_snapshot(app, runtime);
            return Ok(ChatTurnResponse { id: turn_id, route: request.route, model: request.model, reply: reason.clone(), blocked: true, block_reason: Some(reason), failure: Some(ChatTurnFailure::NotSent), secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds, entities_masked: masked_count as u32, guarantees: vec!["Nothing sent".into(), "Spend cap enforced".into()], timestamp: now, citations, ..Default::default() });
        }
    };
    let ctx = CloudTurnCtx { runtime, app, cfg: &cfg, request: &request, body: &body, redaction_map: &redaction_map, restores, masked_count, citations: citations.as_deref(), sent_request: &sent_request, sent_flag: AtomicBool::new(false), stopped: &stopped };
    let cloud = dispatch_cloud_route(&ctx, on_reply, pays).await?;

    let reported_cost = cloud.venice_cost.and_then(|c| c.total_compute_micro_usd()).unwrap_or(0);
    if let Some(cost) = cloud.venice_cost {
        let mut parts = Vec::new();
        if let Some(d) = cost.diem_micro_units() { parts.push(format_diem(d)); }
        if let Some(u) = cost.usd_micro_units() { parts.push(format!("{} USD credit", format_micro_usd(u))); }
        if !parts.is_empty() { sent_request.spending_detail = format!("Reported usage: {} ({} compute value).", parts.join(" + "), format_micro_usd(reported_cost)); }
    }
    let usage_receipt = record_cloud_usage_receipt(runtime, &turn_id, request.route, &request.model, pays, &cloud);
    let effective_cost = if cloud.cost_micro_usd > 0 { cloud.cost_micro_usd } else { reported_cost };
    if let Some((res_id, est_cost)) = spend_hold {
        use cloak_core::{SpendCostSource as CS, orbio::OrbioSpendSink as Sink};
        if cloud.failure == Some(ChatTurnFailure::NotSent) { Sink::release(&runtime.door_state, res_id, false); }
        else if cloud.failure.is_some() || cloud.stopped { Sink::mark_ambiguous(&runtime.door_state, res_id, None); }
        else { let (a, s) = if effective_cost > 0 { (effective_cost, CS::Reported) } else { (cloud.tokens.as_ref().map_or(est_cost, |t| (t.input.saturating_mul(5) + t.output.saturating_mul(15)).max(1)), CS::Estimated) }; Sink::settle(&runtime.door_state, res_id, a, s, None); }
    }
    let status = if scrub.secret_count > 0 || masked_count > 0 { "scrubbed" } else { "allowed" };
    runtime.record_ui_activity(make_chat_activity(&turn_id, &now, request.route, &request.model, status, scrub.secret_count as u32, masked_count as u32, scrub.secret_kinds.clone(), effective_cost, cloud.activity_summary, cloud.guarantees.join(" · "), cloud.near_signature.as_ref().map(|s| s.title().into()), truncate_preview(&scrub.scrubbed, 260)));
    emit_snapshot(app, runtime);
    let sent_request_out = (cloud.failure != Some(ChatTurnFailure::NotSent)).then_some(sent_request);
    if let Some(ref sent_record) = sent_request_out {
        let usage = trust_proofs::build_turn_usage(request.route, pays, cloud.venice_cost.as_ref(), cloud.failure.is_some() || cloud.stopped);
        let mut entry = trust_proofs::receipt_entry_from_sent_with_usage(sent_record, cloud.near_signature.as_ref(), cloud.restored_count, Some(usage))?;
        entry.phala = cloud.phala_proof.as_ref().zip(cloud.phala_receipt.as_ref()).and_then(|(p, r)| trust_proofs::phala_summary(p, r));
        runtime.trust_state.record_receipt(entry);
    }
    let mut final_guarantees = cloud.guarantees;
    if degraded_privacy_reason.is_some() { final_guarantees.push("Regex-only (Smart masking unavailable)".into()); }
    Ok(ChatTurnResponse {
        id: turn_id, route: request.route, model: request.model, reply: cloud.reply, failure: cloud.failure, stopped: cloud.stopped,
        secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds, entities_masked: masked_count as u32,
        cost_micro_usd: effective_cost, tokens: cloud.tokens, restored_count: cloud.restored_count, near_signature: cloud.near_signature,
        sent_request: sent_request_out, guarantees: final_guarantees, timestamp: now, citations, attestation_summary: cloud.attestation_summary,
        surplus_receipt: cloud.surplus_receipt, usage_receipt, degraded_privacy_reason, phala_receipt: cloud.phala_receipt, phala_proof: cloud.phala_proof, ..Default::default()
    })
}

#[derive(Default)]
struct CloudReply {
    reply: String, tokens: Option<Tokens>, venice_cost: Option<VeniceCost>, restored_count: u32, cost_micro_usd: u64,
    surplus_receipt: Option<cloak_core::SurplusTurnReceipt>, near_signature: Option<NearSignatureDto>, attestation_summary: Option<String>,
    phala_receipt: Option<cloak_door::PhalaReceipt>, phala_proof: Option<cloak_door::PhalaProof>,
    guarantees: Vec<String>, activity_summary: String, failure: Option<ChatTurnFailure>, stopped: bool,
}
impl CloudReply {
    fn completed(rail: &str, model: &str, answer: Option<String>, near_signature: Option<NearSignatureDto>, attestation_summary: Option<String>, guarantees: Vec<String>) -> Self {
        Self {
            failure: answer.is_none().then_some(ChatTurnFailure::MayHaveSent),
            activity_summary: if answer.is_some() { format!("Answered by {rail} ({model})") } else { format!("{rail} didn't answer ({model})") },
            reply: answer.unwrap_or_else(|| format!("{rail} sent an empty reply. Try again.")),
            near_signature, attestation_summary, guarantees, ..Self::default()
        }
    }
    fn failed(failure: ChatTurnFailure, reply: String, guarantees: Vec<String>, activity_summary: String) -> Self { Self { reply, guarantees, activity_summary, failure: Some(failure), ..Self::default() } }
    fn stopped(rail: &str, sent: bool, guarantees: Vec<String>) -> Self {
        Self { reply: "You stopped this message.".into(), guarantees, activity_summary: format!("Stopped before {rail} answered"), failure: Some(if sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent }), stopped: true, ..Self::default() }
    }
}
fn transport_chip(via_tor: bool) -> &'static str { if via_tor { "Over Tor" } else { "Direct connection" } }

struct LocalReply { reply: String, model: String, guarantees: Vec<String>, failure: Option<ChatTurnFailure>, stopped: bool }
impl LocalReply {
    fn stopped(model: &str) -> Self { Self { reply: String::new(), model: model.into(), guarantees: vec!["Stopped".into(), "$0.00".into()], failure: Some(ChatTurnFailure::MayHaveSent), stopped: true } }
}

fn extract_assistant_text(bytes: &[u8]) -> Option<String> { serde_json::from_slice::<Value>(bytes).ok()?.get("choices")?.as_array()?.first()?.get("message")?.get("content")?.as_str().map(str::to_string) }
fn completion_tokens(bytes: &[u8]) -> Option<Tokens> { Tokens::from_usage(serde_json::from_slice::<Value>(bytes).ok()?.get("usage")?) }
fn protected_prompt(body: &[u8]) -> Option<String> { serde_json::from_slice::<Value>(body).ok()?.get("messages")?.as_array()?.last()?.get("content")?.as_str().map(str::to_string) }
fn protected_earlier(body: &[u8]) -> Option<Vec<ReviewMessageDto>> {
    let val = serde_json::from_slice::<Value>(body).ok()?;
    val.get("messages")?.as_array()?.split_last()?.1.iter().filter(|m| m.get("role").and_then(Value::as_str) != Some("system"))
        .map(|m| Some(ReviewMessageDto { role: serde_json::from_value(m.get("role")?.clone()).ok()?, content: m.get("content")?.as_str()?.into() })).collect()
}
fn masked_kinds(map: &RedactionMap) -> Vec<String> {
    let mut k: Vec<String> = map.aliases().keys().filter_map(|a| a.strip_prefix('[')?.strip_suffix(']')?.rsplit_once('_').map(|(k, _)| k.into())).collect();
    k.sort(); k.dedup(); k
}
fn recent_history(history: &[ChatHistoryMessage]) -> &[ChatHistoryMessage] {
    let mut used = 0;
    let kept = history.iter().rev().take_while(|m| { used += m.sent().chars().count() + m.attachments.iter().map(|f| f.text.chars().count()).sum::<usize>(); used <= MAX_CHAT_HISTORY_CHARS }).count();
    &history[history.len() - kept..]
}
fn chat_scan_text(prompt: &str, attachments: &[ChatAttachment], notes: Option<&str>, history: &[ChatHistoryMessage]) -> String {
    std::iter::once(prompt).chain(attachments.iter().map(|f| f.text.as_str())).chain(notes)
        .chain(history.iter().flat_map(|m| std::iter::once(m.sent()).chain(m.attachments.iter().map(|f| f.text.as_str())))).collect::<Vec<_>>().join("\n\n")
}
fn attachments_stay_local(r: &ChatTurnRequest) -> bool { r.route == DoorRoute::Local || (r.attachments.is_empty() && r.history.iter().all(|m| m.attachments.is_empty())) }
fn sent_images(attachments: &[ChatAttachment]) -> impl Iterator<Item = (&str, &str)> {
    attachments.iter().filter(|a| a.kind == ChatAttachmentKind::Image).filter_map(|a| Some((a.image_mime_type.as_deref().unwrap_or("image/png"), a.image_data_base64.as_deref()?))).take(4)
}
fn validate_local_image_limits(attachments: &[ChatAttachment]) -> Result<(), AppError> {
    if sent_images(attachments).fold(0usize, |t, (_, b)| t.saturating_add(b.len())) > 8 * 1024 * 1024 { return Err(AppError::InvalidInput("Attached images exceed the 8 MB per-message limit.".into())); }
    Ok(())
}
fn with_attachments(content: &str, attachments: &[ChatAttachment]) -> String {
    let files: Vec<String> = attachments.iter().filter(|f| !f.text.is_empty()).map(|f| format!("### {}{}\n{}", f.name, if f.truncated { " (truncated)" } else { "" }, f.text)).collect();
    if files.is_empty() { content.into() } else { format!("[Local Context — use when relevant to answer the user's request]\n## Attached Local Files\n{}\n[/Local Context]\n\nUser message:\n{content}", files.join("\n\n")) }
}
fn local_message_content(content: &str, attachments: &[ChatAttachment]) -> Value {
    let (text, images): (_, Vec<_>) = (with_attachments(content, attachments), sent_images(attachments).collect());
    if images.is_empty() { return Value::String(text); }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images.into_iter().map(|(mime, b64)| json!({ "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } })));
    Value::Array(parts)
}
fn local_chat_messages(local_context: Option<&str>, notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str, attachments: &[ChatAttachment]) -> Vec<Value> {
    let mut out = Vec::new();
    let sys = match (local_context, notes) { (Some(lc), Some(n)) => Some(format!("{lc}\n\n{n}")), (a, b) => a.or(b).map(str::to_string) };
    if let Some(s) = sys { out.push(json!({ "role": "system", "content": s })); }
    for m in history {
        let content = if m.role == ChatRole::User { local_message_content(&m.content, &m.attachments) } else { Value::String(with_attachments(&m.content, &m.attachments)) };
        out.push(json!({ "role": m.role, "content": content }));
    }
    out.push(json!({ "role": "user", "content": local_message_content(prompt, attachments) }));
    out
}
fn blocks_before_send(r: &ChatTurnRequest, block_secrets: bool, secrets: usize) -> bool { r.route != DoorRoute::Local && block_secrets && secrets > 0 && !r.allow_scrub_and_send }
fn chat_messages(notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str) -> Vec<Value> {
    notes.map(|c| json!({ "role": "system", "content": c })).into_iter()
        .chain(history.iter().map(|m| json!({ "role": m.role, "content": with_attachments(m.sent(), &m.attachments) })))
        .chain([json!({ "role": "user", "content": prompt })]).collect()
}
fn cloud_chat_messages(notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str, scrub_secrets: bool) -> Vec<Value> {
    if !scrub_secrets { return chat_messages(notes, history, prompt); }
    let scrub = |t: &str| PrivacyShield::scrub_secrets(t).0;
    let cleaned: Vec<_> = history.iter().map(|m| ChatHistoryMessage { role: m.role, content: scrub(m.sent()), reworded: None, attachments: Vec::new() }).collect();
    chat_messages(notes.map(scrub).as_deref(), &cleaned, &scrub(prompt))
}
fn local_request_body(model: &str, messages: &[Value], effort: ResponseEffort, built_in: bool) -> Value {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if takes_response_effort(model) {
        if built_in { body["chat_template_kwargs"] = json!({ "reasoning_effort": effort }); } else { body["reasoning_effort"] = json!(effort); }
    }
    body
}
async fn dispatch_local_loopback(runtime: &CloakRuntime, cfg: &CloakConfig, requested_model: &str, messages: &[Value], local_secret_count: usize, on_text: impl FnMut(&str)) -> LocalReply {
    let target = match cfg.local_server_url.as_deref() {
        Some(url) => is_loopback_url(url).then(|| ("Local server".into(), url.into(), requested_model.into(), false)),
        None => {
            let m = runtime.managed_llama.status();
            m.base_url.filter(|_| m.running).map(|u| (format!("Built-in model ({})", m.gpu_backend.label()), u, m.model_name.unwrap_or_else(|| requested_model.into()), true))
        }
    };
    if let Some((kind, base_url, model, built_in)) = target && let Ok(client) = LocalLoopbackClient::new(&base_url) {
        let mut _lease = None;
        if built_in {
            let st = runtime.managed_llama.status();
            let mid = st.model_id.as_deref().unwrap_or(&model);
            let est = find_curated_model(mid, None).map_or(4_294_967_296, |s| (s.memory_gib.max(1.0) * 1_073_741_824.0) as u64);
            match HeavyLeaseGuard::try_acquire(Arc::clone(&runtime.memory_governor), cloak_core::HeavyModelKind::LocalChat, mid, est) {
                LeaseOutcome::Admitted(guard, plan) => {
                    if let Err(reason) = runtime.apply_eviction_plan(&plan.evict_model_reservations, &plan.evict_auxiliary_reservations) {
                        return LocalReply { reply: reason, model, guarantees: vec![STAYED_LOCAL.into(), kind, "$0.00".into()], failure: Some(ChatTurnFailure::NotSent), stopped: false };
                    }
                    _lease = Some(guard);
                }
                LeaseOutcome::Denied { reason } | LeaseOutcome::Unavailable(reason) => {
                    return LocalReply { reply: reason, model, guarantees: vec![STAYED_LOCAL.into(), kind, "$0.00".into()], failure: Some(ChatTurnFailure::NotSent), stopped: false };
                }
            }
        }
        let body = serde_json::to_vec(&local_request_body(&model, messages, cfg.response_effort, built_in)).unwrap_or_default();
        let location = if built_in { STAYED_LOCAL } else { "Location unverified" };
        let guarantees = vec![location.into(), kind.clone(), "$0.00".into()];
        return match client.stream_chat_completions(&body, on_text).await {
            Ok(text) => {
                let ans = Some(text).filter(|t| !t.trim().is_empty());
                LocalReply { failure: ans.is_none().then_some(ChatTurnFailure::MayHaveSent), reply: ans.unwrap_or_else(|| "The model returned an empty reply. Try again.".into()), model, guarantees, stopped: false }
            }
            Err(err) => { session_log::note("model", format!("{kind} could not answer: {err:?}")); LocalReply { reply: "The model couldn't answer. Try again, or check it in Local Models.".into(), model, guarantees, failure: Some(ChatTurnFailure::MayHaveSent), stopped: false } }
        };
    }
    let secret_note = match local_secret_count { 0 => String::new(), 1 => " The secret Cloak found stayed on this PC.".into(), n => format!(" The {n} secrets Cloak found stayed on this PC.") };
    LocalReply {
        reply: format!("No model on this PC is running.{secret_note}\n\nStart one in **Local Models**, or choose one there from a server on this PC such as Ollama or LM Studio."),
        model: requested_model.into(), guarantees: vec![STAYED_LOCAL.into(), "No local server yet".into(), "$0.00".into()], failure: Some(ChatTurnFailure::NotSent), stopped: false,
    }
}
fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

tauri_emit_cmd!(set_local_server(base_url: Option<String>, model: Option<String>) -> AppStateSnapshot, |_app, rt| rt.set_local_server_internal(base_url, model));
tauri_emit_cmd!(execute_chain_bridge(request: BridgeExecuteRequestDto) -> BridgeTransferRecordDto, |app, rt| {
    let prompt = rt.preflight_chain_bridge_prompt(&request)?;
    funds::require_owner(&app, &prompt, "Owner verification was canceled, so the cross-rail bridge was not sent.").await?;
    funds::ensure_wallet_terms(&rt.door_state.config())?;
    rt.execute_chain_bridge_internal(request).await
});

rt_cmds! { blocking
    list_rag_folders() -> Vec<RagFolderDto>, |rt| rt.list_rag_folders_internal();
    add_rag_folder(path: String) -> RagFolderDto, |rt| rt.add_rag_folder_internal(&path);
    remove_rag_folder(folder_id: String) -> bool, |rt| rt.remove_rag_folder_internal(&folder_id);
    reindex_rag_folder(folder_id: String) -> RagFolderDto, |rt| rt.reindex_rag_folder_internal(&folder_id);
    get_rag_index_size() -> RagIndexSize, |rt| rt.rag_index_size_internal();
    clear_rag_index() -> RagIndexSize, |rt| rt.clear_rag_index_internal();
    get_provider_credentials_status() -> ProviderCredentialsStatusDto, |rt| rt.provider_credentials_status();
    search_rag(query: String, limit: Option<usize>) -> Vec<RagHitDto>, |rt| rt.search_rag_scoped(&query, limit.unwrap_or(6).clamp(1, 50), None);
    set_near_api_key(api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| { rt.workspace_runs.invalidate(); lock_state(&rt.credentials)?.set_near_api_key(api_key).map_err(|e| AppError::Storage(e.to_string()))?; rt.provider_credentials_status() };
    create_local_wallet(kind: String, label: String) -> VaultWalletDto, |rt| {
        funds::ensure_wallet_terms(&rt.door_state.config())?;
        if kind.eq_ignore_ascii_case("zkapi") { return Err(AppError::InvalidInput("zkAPI uses a sealed LUKS2 payment disk inside the Phase-3 Hyper-V microVM rather than a host .cloakvault wallet. Create a Tempo, Venice, Surplus, or Arc wallet here.".into())); }
        let k: WalletKind = serde_json::from_value(Value::String(kind)).map_err(|_| AppError::InvalidInput("Unknown wallet kind.".into()))?;
        let clean_label = label.trim();
        if clean_label.chars().count() > 80 { return Err(AppError::InvalidInput("Wallet label must be 80 characters or fewer.".into())); }
        lock_state(&rt.credentials)?.create_wallet(k, clean_label).map_err(|e| AppError::Vault(e.to_string()))
    };
    import_cloakvault(source_path: String, passphrase: String) -> VaultImportResultDto, |rt| {
        funds::ensure_wallet_terms(&rt.door_state.config())?;
        let p = source_path.trim(); if p.is_empty() { return Err(AppError::InvalidInput(NO_BACKUP_FILE.into())); }
        lock_state(&rt.credentials)?.import_cloakvault(Path::new(p), &passphrase).map_err(|e| AppError::Vault(e.to_string()))
    };
    list_gguf_catalog() -> GgufCatalogSnapshotDto, |rt| rt.list_gguf_catalog_internal();
    get_local_models_enhanced() -> LocalModelsEnhancedDto, |rt| rt.local_models_enhanced_internal();
    toggle_pin_local_model(model_id: String) -> Vec<String>, |rt| rt.toggle_pin_local_model_internal(&model_id);
    set_kv_cache_persistent(persistent: bool) -> EncryptedKvCacheStatus, |rt| rt.set_kv_cache_persistent_internal(persistent);
    list_pinned_model_artifacts() -> cloak_core::PinnedArtifactStoreData, |rt| Ok(cloak_core::PinnedArtifactStore::open(&rt.data_dir).data);
    pin_model_artifact(artifact: cloak_core::ModelArtifact) -> cloak_core::PinnedArtifactStoreData, |rt| {
        let mut store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        store.pin_artifact(artifact, None, None, None).map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(store.data)
    };
    remove_pinned_model_artifact(artifact_id: String) -> cloak_core::PinnedArtifactStoreData, |rt| {
        let mut store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        store.remove_artifact(&artifact_id).map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(store.data)
    };
    set_active_pinned_model_artifact(artifact_id: Option<String>) -> cloak_core::PinnedArtifactStoreData, |rt| {
        let mut store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        store.set_active(artifact_id).map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(store.data)
    };
    export_model_recipe_bundle(artifact_id: String) -> String, |rt| {
        let store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        let recipe = cloak_core::export_model_recipe_bundle(&store, &artifact_id, platform_io::platform_wire_name())
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        serde_json::to_string_pretty(&recipe).map_err(|e| AppError::Storage(e.to_string()))
    };
    import_model_recipe_bundle(recipe_json: String) -> cloak_core::PinnedArtifactStoreData, |rt| {
        let mut store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        cloak_core::import_model_recipe_bundle(&mut store, &recipe_json)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        Ok(store.data)
    };
    build_owned_device_scope(selected_device_ids: Vec<String>) -> cloak_core::OwnedDeviceScope, |rt| {
        let profile = rt.door_state.config().security_profile();
        let status = rt.regents_account.status(profile)?;
        let acct = status.account.ok_or_else(|| AppError::InvalidInput("Connect a Regents Account in Cloud allowed mode to build an owned-device scope.".into()))?;
        cloak_core::build_owned_device_scope_from_regents_account(profile, &acct, &selected_device_ids).map_err(|e| match e {
            cloak_core::StudioError::PolicyBlocked(m) => AppError::SecurityProfileBlocked(m),
            other => AppError::InvalidInput(other.to_string()),
        })
    };
    check_local_offline_readiness(workflow_name: String, requires_rag_folders: Option<bool>, requires_offline_dataset: Option<bool>) -> cloak_core::OfflineReadinessReport, |rt| {
        let cfg = rt.door_state.config();
        let store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        let pinned_verified = store.data.active_artifact_id.as_deref()
            .and_then(|id| store.data.artifacts.iter().find(|a| a.artifact_id == id && a.files_verified))
            .or_else(|| store.data.artifacts.iter().find(|a| a.files_verified));
        let curated_installed = scan_installed_models(&default_models_dir(&rt.data_dir), None)
            .unwrap_or_default().into_iter().find(|m| m.installed);
        let has_verified_local_model = pinned_verified.is_some() || curated_installed.is_some();
        let active_model_label = pinned_verified.map(|a| a.display_name.clone())
            .or_else(|| curated_installed.map(|m| m.spec.display_name));
        let offline_root = rt.data_dir.join("offline-data");
        let offline_dataset_count = fs::read_dir(&offline_root).into_iter().flatten().filter_map(|e| e.ok()).filter(|e| {
            e.path().is_dir() && fs::read_dir(e.path()).into_iter().flatten().filter_map(|f| f.ok())
                .any(|f| f.file_name().to_str().is_some_and(|n| !n.ends_with(".part") && !n.starts_with('.')))
        }).count();
        Ok(cloak_core::check_offline_readiness(&cloak_core::OfflineReadinessInput {
            workflow_name,
            security_profile: cfg.security_profile(),
            offline_session_enforced: cfg.offline_session_enforced,
            has_verified_local_model,
            active_model_label,
            local_engine_available: locate_llama_server().is_some() || cfg.local_server_url.is_some(),
            rag_folder_count: rt.list_rag_folders_internal().map(|v| v.len()).unwrap_or(0),
            requires_rag_folders: requires_rag_folders.unwrap_or(false),
            offline_dataset_count,
            requires_offline_dataset: requires_offline_dataset.unwrap_or(false),
        }))
    };
    get_phase3_runtime_status() -> Phase3RuntimeStatusDto, |rt| Ok(rt.phase3_runtime_status());
}

#[tauri::command]
async fn export_cloakvault(passphrase: String, destination_path: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<VaultExportResultDto, AppError> {
    funds::ensure_wallet_terms(&runtime.door_state.config())?;
    let p = destination_path.trim().to_string();
    if p.is_empty() { return Err(AppError::InvalidInput("Choose where to save the backup.".into())); }
    if lock_state(&runtime.credentials)?.is_locked() {
        return Err(AppError::Vault(CREDENTIALS_LOCKED_WORDS.into()));
    }
    funds::require_owner(&app, "Confirm it's you to export your Cloak wallet backup.", "Backup cancelled — owner confirmation was not completed.").await?;
    funds::ensure_wallet_terms(&runtime.door_state.config())?;
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || lock_state(&rt.credentials)?.export_cloakvault(&passphrase, Path::new(&p)).map_err(|e| AppError::Vault(e.to_string()))).await?
}

tauri_async_cmd!(inspect_cloakvault(source_path: String, passphrase: String) -> Result<VaultInspectResultDto, AppError> => {
    let p = source_path.trim().to_string();
    if p.is_empty() { return Err(AppError::InvalidInput(NO_BACKUP_FILE.into())); }
    tokio::task::spawn_blocking(move || EncryptedCredentialStore::inspect_cloakvault(Path::new(&p), &passphrase).map_err(|e| AppError::Vault(e.to_string()))).await?
});

rt_cmds! { async
    discover_local_servers() -> Vec<DiscoveredLocalServerDto>, |rt| {
        let active_url = rt.door_state.config().local_server_url;
        Ok(discover_loopback_servers(Duration::from_millis(800)).await.into_iter().map(|s| DiscoveredLocalServerDto {
            active: active_url.as_deref() == Some(s.base_url.as_str()),
            effort_models: s.models.iter().filter(|m| takes_response_effort(m)).cloned().collect(),
            execution_locality: match s.execution_locality { cloak_door::ExecutionLocality::VerifiedOnDevice => "verifiedOnDevice", cloak_door::ExecutionLocality::ExternalLoopbackUnverified => "externalLoopbackUnverified" }.into(),
            kind: s.kind, base_url: s.base_url, models: s.models, locality_note: s.locality_note, target_evidence: s.target_evidence,
        }).collect())
    };
    set_venice_api_key(api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
        let clearing = api_key.as_deref().map(str::trim).is_none_or(str::is_empty);
        let r = Arc::clone(rt);
        let status = tokio::task::spawn_blocking(move || { lock_state(&r.credentials)?.set_venice_api_key(api_key).map_err(|e| AppError::Storage(e.to_string()))?; r.provider_credentials_status() }).await??;
        if clearing { expiry_care::sync_venice_key_expiry(rt, None).await; }
        Ok(status)
    };
    verify_near_tee(model: Option<String>) -> NearAttestationResultDto, |rt| {
        let cfg = rt.door_state.config();
        if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("NEAR hardware checks are disabled while Offline Session is enabled.".into())); }
        if let Some(refusal) = cfg.security_profile().route_refusal(DoorRoute::Near) { return Err(AppError::SecurityProfileBlocked(refusal)); }
        let target = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty() && m != "cloak-local")
            .or_else(|| cfg.chat_models.get(&DoorRoute::Near).map(|m| m.trim().to_string()).filter(|m| !m.is_empty())).unwrap_or_else(|| DEFAULT_NEAR_MODEL.into());
        let failed = |summary: String| NearAttestationResultDto { ok: false, model: target.clone(), summary, ..Default::default() };
        let Some(via) = NearRoute::pick(cfg.firewall_snapshot.near_tor, rt.tor_manager.socks_addr()) else { return Ok(failed("Tor is stopped. Start Tor to check NEAR hardware through Tor, or turn off Tor for NEAR AI.".into())); };
        let checked = match near_client(DoorRoute::Near).await { Ok(c) => c.check(&target, via, cfg.proof_freshness.seconds(), false).await, Err(e) => Err(e) };
        match checked {
            Ok(p) => {
                rt.trust_state.check_passed(&target, &p, cfg.firewall_snapshot.near_tor);
                let (summary, fp) = (p.summary(), |s: &str| Some(format!("{}…", s.chars().take(16).collect::<String>())));
                Ok(NearAttestationResultDto { ok: true, model: target, model_servers: p.model_servers, gpus: p.gpus, model_key_fingerprint: fp(&p.model_key), gateway_tls_sha256: fp(&p.gateway_tls_key_sha256), tls_protocol: p.tls_protocol, tls_key_exchange: p.tls_key_exchange, hybrid_pqc: p.hybrid_pqc, summary })
            }
            Err(err) => { note_failure("near", &err); rt.trust_state.check_stopped(&target, err.code); Ok(failed(err.message)) }
        }
    };
    verify_phala() -> PhalaCheckResultDto, |rt| {
        let cfg = rt.door_state.config();
        if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Phala hardware checks are disabled while Offline Session is enabled.".into())); }
        if let Some(refusal) = cfg.security_profile().route_refusal(DoorRoute::Phala) { return Err(AppError::SecurityProfileBlocked(refusal)); }
        let failed = |summary: String| PhalaCheckResultDto { ok: false, summary, proof: None };
        let Some(via) = NearRoute::pick(cfg.firewall_snapshot.token_tor, rt.tor_manager.socks_addr()) else { return Ok(failed("Tor is stopped. Start Tor to check Phala through Tor, or turn off Tor for cloud providers.".into())); };
        let checked = match near_client(DoorRoute::Phala).await { Ok(c) => c.phala_check(via, cfg.proof_freshness.seconds()).await, Err(e) => Err(e) };
        match checked {
            Ok(p) => Ok(PhalaCheckResultDto { ok: true, summary: p.summary(), proof: Some(p) }),
            Err(err) => { note_failure("phala", &err); Ok(failed(err.message)) }
        }
    };
    test_venice_connection() -> VeniceConnectionCheckDto, |rt| {
        let cfg = rt.door_state.config();
        if cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Venice connection checks are disabled while Offline Session is enabled.".into())); }
        if let Some(refusal) = cfg.security_profile().route_refusal(DoorRoute::Venice) { return Err(AppError::SecurityProfileBlocked(refusal)); }
        let (key, use_tor) = (lock_state(&rt.credentials)?.venice_api_key().map(str::to_string), cfg.firewall_snapshot.token_tor);
        let fail = |summary: String| VeniceConnectionCheckDto { ok: false, model_count: 0, sample_models: Vec::new(), via_tor: use_tor, latency_ms: 0, summary };
        let Some(api_key) = key else { return Ok(fail("No Venice API key saved yet. Enter your Venice key above and click Save key.".into())); };
        let sender = match rt.ensure_sender_client().await { Ok(s) => s, Err(e) => return Ok(fail(e.to_string())) };
        match VeniceClient::new(sender, fresh_64_hex_identity(), use_tor).fetch_models(&api_key).await {
            Ok(r) => { let count = r.model_ids.len(); Ok(VeniceConnectionCheckDto { ok: true, model_count: count, sample_models: r.model_ids.into_iter().take(6).collect(), via_tor: r.via_tor, latency_ms: r.latency_ms, summary: format!("Connected to Venice ({} · {}ms · {count} models available)", if r.via_tor { "Tor" } else { "Direct HTTPS" }, r.latency_ms) }) }
            Err(err) => { note_failure("venice", &err); Ok(fail(err.message)) }
        }
    };
    list_provider_models(route: DoorRoute) -> Value, |rt| {
        let cfg = rt.door_state.config();
        if route.is_cloud() && cfg.offline_session_enforced { return Err(AppError::SecurityProfileBlocked("Cloud model lists are disabled while Offline Session is enabled.".into())); }
        if let Some(refusal) = cfg.security_profile().route_refusal(route) { return Err(AppError::SecurityProfileBlocked(refusal)); }
        let fw = &cfg.firewall_snapshot;
        let need_vm = |msg: &str| if fw.token_tor && rt.vm_sender().is_none() { Err(AppError::Runtime(msg.into())) } else { Ok(()) };
        let listed = match route {
            DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey => return Err(AppError::InvalidInput(BOUNDLESS_BASE_UNAVAILABLE.into())),
            DoorRoute::Local => return Err(AppError::InvalidInput("Local AI models are found on this PC, not listed by a provider.".into())),
            DoorRoute::Near => near_client(DoorRoute::Near).await.map_err(|e| { note_failure("near", &e); AppError::Runtime(e.message) })?.models(NearRoute::pick(fw.near_tor, rt.tor_manager.socks_addr()).ok_or_else(|| AppError::Runtime("Tor isn't running. Start Tor in Private Cloud.".into()))?, false).await,
            DoorRoute::Phala => near_client(DoorRoute::Phala).await.map_err(|e| { note_failure("phala", &e); AppError::Runtime(e.message) })?.phala_models(NearRoute::pick(fw.token_tor, rt.tor_manager.socks_addr()).ok_or_else(|| AppError::Runtime("Tor isn't running. Start Tor in Private Cloud.".into()))?).await,
            DoorRoute::Venice => { need_vm("Start Cloak to load Venice models.")?; VeniceClient::new(rt.ensure_sender_client().await?, fresh_64_hex_identity(), fw.token_tor).fetch_text_models().await }
            DoorRoute::Tempo => {
                if lock_state(&rt.credentials)?.wallet_private_key_for_kind(WalletKind::Tempo).is_none() { return Err(AppError::Runtime("Boundless lists its models once a Tempo wallet is set up in Funds.".into())); }
                need_vm("Start Cloak to load the Boundless models.")?;
                rt.ensure_sender_client().await?.list_boundless_models().await
            }
            DoorRoute::Surplus => {
                need_vm("Start Cloak to load Surplus models over Tor.")?;
                let key = lock_state(&rt.credentials)?.surplus_api_key().map(str::to_string);
                let (raw, models) = cloak_door::SurplusClient::new(rt.ensure_sender_client().await?, fresh_64_hex_identity(), fw.token_tor).fetch_catalog(key.as_deref()).await.map_err(|e| { note_failure("surplus", &e); AppError::Runtime(e.message) })?;
                rt.parity.set_surplus_catalog(models);
                Ok(raw)
            }
            DoorRoute::Zkapi => {
                if !cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current()) {
                    return Err(AppError::Runtime("zkAPI Anon Inference is not yet available on this platform (requires sealed payment disk support).".into()));
                }
                rt.current_zkapi_client().ok_or_else(|| AppError::Runtime("zkAPI lists its models once Tor and the Sealed VM are running.".into()))?.list_models().await
            }
            DoorRoute::OrbioIncognito => {
                let svc = crate::orbio::shared_orbio(rt.data_dir.clone(), rt.tor_manager.socks_addr().map(|a| format!("socks5h://{a}")));
                let data: Vec<Value> = svc.list_private_models(cfg.effective_security_profile(), cfg.orbio_tor).await.map_err(|e| AppError::Runtime(e.to_string()))?.into_iter()
                    .map(|m| json!({ "id": cloak_core::orbio::qualified_incognito_model_id(m.provider, &m.id), "object": "model", "owned_by": format!("orbio-incognito:{}", m.provider.as_str()), "name": m.name })).collect();
                Ok(serde_json::to_vec(&json!({ "object": "list", "data": data })).unwrap_or_default())
            }
            route
            @ (DoorRoute::PrimeInference
            | DoorRoute::OpenRouter
            | DoorRoute::Engy
            | DoorRoute::DeepInfra
            | DoorRoute::AkashMl
            | DoorRoute::Dolphin
            | DoorRoute::Fireworks
            | DoorRoute::Lutheos
            | DoorRoute::Morph
            | DoorRoute::Malibu
            | DoorRoute::Antseed
            | DoorRoute::Chutes
            | DoorRoute::OrbioGateway
            | DoorRoute::Pearl
            | DoorRoute::Blackthorn
            | DoorRoute::Gray) => {
                let (via_tor, api_key) = resolve_compat_route_auth(rt, &cfg, route).await?;
                if via_tor && rt.vm_sender().is_none() { return Err(AppError::Runtime(format!("Start Cloak to load {} models over Tor.", route.display_name()))); }
                let tr = if matches!(route, DoorRoute::Antseed | DoorRoute::Blackthorn) {
                    cloak_door::CompatTransport::direct()
                        .map_err(|e| AppError::Runtime(e.message))?
                } else {
                    compat_transport(rt, via_tor, fresh_64_hex_identity()).await?
                };
                cloak_door::compat_list_models(route, &CloudRouteSettings::from_config(&cfg), api_key.as_deref(), tr).await
            }
            DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified => Ok(cloak_door::providers::opengradient_models_openai_json()),
        }.map_err(|e| { note_failure("model", &e); AppError::Runtime(e.message) })?;
        serde_json::from_slice(&listed).map_err(|_| { session_log::note("model", "the provider's model list is not JSON"); AppError::Runtime("Cloak couldn't read the provider's model list. Try again.".into()) })
    };
    set_provider_api_key(provider_id: String, api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
        let pid = cloak_core::ProviderId::parse(&provider_id);
        lock_state(&rt.credentials)?.set_provider_api_key(pid.as_str(), api_key).map_err(|e| AppError::Vault(e.to_string()))?;
        if pid == cloak_core::ProviderId::Pearl {
            let _ = cloak_core::clear_pearl_cached_catalog(&rt.data_dir);
        }
        rt.door_state.invalidate_models_cache(pid.door_route());
        rt.provider_credentials_status()
    };
    list_vault_wallets() -> Vec<VaultWalletDto>, |rt| Ok(lock_state(&rt.credentials)?.list_wallets());
    get_wallet_balances() -> ChainBalanceSummaryDto, |rt| rt.compute_wallet_balances().await;
    quote_chain_bridge(request: BridgeQuoteRequestDto) -> BridgeQuoteDto, |rt| { funds::ensure_wallet_terms(&rt.door_state.config())?; rt.quote_chain_bridge_internal(request).await };
    list_bridge_transfers() -> Vec<BridgeTransferRecordDto>, |rt| rt.list_bridge_transfers_internal();
    refresh_bridge_transfer_status(request_id: String) -> BridgeTransferRecordDto, |rt| rt.refresh_bridge_transfer_status_internal(&request_id).await;
    check_local_model_updates() -> Vec<ModelUpdateInfo>, |rt| rt.check_local_model_updates_internal(DEFAULT_HUGGINGFACE_BASE_URL).await;
    resolve_model_matrix() -> cloak_core::MachineMatrixResolution, |rt| {
        let (dir, query) = (rt.data_dir.clone(), rt.machine_spec_query());
        tokio::task::spawn_blocking(move || { let (a, r) = ModelMatrixStore::new(&dir).load_verified(); resolve_machine_model_matrix(&a, &r, &query) }).await.map_err(AppError::from)
    };
    refresh_model_matrix(known_model_ids: Vec<String>) -> cloak_core::ModelMatrixRefreshResult, |rt| {
        let cfg = rt.door_state.config();
        let (store, query) = (ModelMatrixStore::new(&rt.data_dir), rt.machine_spec_query());
        Ok(refresh_model_matrix_ota(&store, cfg.security_profile(), cfg.offline_session_enforced, &query, &known_model_ids, None).await)
    };
    get_kv_cache_status() -> EncryptedKvCacheStatus, |rt| Ok(rt.kv_cache_status_internal());
    shred_kv_cache() -> ShredKvCacheOutcomeDto, |rt| Ok(ShredKvCacheOutcomeDto { shredded_count: rt.shred_kv_cache_internal()?, status: rt.kv_cache_status_internal() });
    pause_gguf_download(model_id: String) -> bool, |rt| rt.stop_download(&model_id, DownloadStop::Pause);
    cancel_gguf_download(model_id: String) -> bool, |rt| rt.stop_download(&model_id, DownloadStop::Cancel);
    started_commands() -> Vec<Vec<String>>, |rt| Ok([rt.tor_manager.command(), rt.managed_llama.command()].into_iter().flatten().collect());
    get_managed_llama_status() -> ManagedLlamaStatusDto, |rt| Ok(rt.managed_llama_status_dto(rt.managed_llama.status()));
    inspect_local_gguf(path: String) -> cloak_core::ModelArtifact, |rt| {
        let models_dir = default_models_dir(&rt.data_dir);
        let ram = cloak_core::detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824);
        let free = memory::available_disk_bytes(&models_dir);
        tokio::task::spawn_blocking(move || cloak_core::inspect_local_gguf_file(Path::new(&path), ram, free).map_err(|e| AppError::InvalidInput(e.to_string()))).await?
    };
    inspect_hf_gguf_repo(repo_ref: String, preferred_file: Option<String>, bearer_token: Option<String>) -> cloak_core::HfRepoInspection, |rt| {
        let hcfg = build_hf_inspect_config(rt, bearer_token, true);
        cloak_core::inspect_hf_gguf_repo(&repo_ref, preferred_file.as_deref(), &hcfg).await.map_err(map_studio_err)
    };
    search_hf_gguf_repos(query: String, limit: Option<usize>) -> cloak_core::HfSearchResponse, |rt| {
        let hcfg = build_hf_inspect_config(rt, None, false);
        cloak_core::search_hf_gguf_repos(&query, limit.unwrap_or(8), &hcfg).await.map_err(map_studio_err)
    };
    run_local_model_smoke_check(base_url: String, model_id: String, artifact_id: String, run_json_fixture: Option<bool>) -> cloak_core::EvaluationRun, |rt| {
        let mut store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        let profile = store.evaluation_profile(&artifact_id);
        let run = cloak_core::run_loopback_smoke_check(cloak_core::SmokeCheckRequest {
            base_url, model_id, artifact_id, profile, hardware_summary: local_hardware_summary(),
            cold_load: false, timeout_secs: None, run_json_fixture: run_json_fixture.unwrap_or(true),
        }).await.map_err(|e| AppError::Runtime(e.to_string()))?;
        store.record_evaluation(run.clone()).map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(run)
    };
    run_local_model_extended_eval(base_url: String, model_id: String, artifact_id: String) -> cloak_core::ExtendedEvalSummary, |rt| {
        let mut store = cloak_core::PinnedArtifactStore::open(&rt.data_dir);
        let profile = store.evaluation_profile(&artifact_id);
        let summary = cloak_core::run_extended_evaluation(cloak_core::ExtendedEvalRequest {
            base_url, model_id, artifact_id, profile, hardware_summary: local_hardware_summary(),
            warmup_runs: 1, sample_runs: 3, timeout_secs: None, run_json_fixture: true, run_tool_fixture: true, personal_prompts: Vec::new(),
        }).await.map_err(|e| AppError::Runtime(e.to_string()))?;
        store.record_evaluation(summary.run.clone()).map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(summary)
    };
}
fn local_hardware_summary() -> String {
    let os = match platform_io::platform_wire_name() {
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let mut parts = vec![os.to_string()];
    if let Some(gb) = cloak_core::detect_system_memory_gib() {
        parts.push(format!("{gb} GB RAM"));
    }
    parts.push(format!("{:?}", cloak_core::detect_gpu_backend()));
    parts.join(" · ")
}
const MODEL_DOWNLOAD_DISK_RESERVE_BYTES: u64 = 256 * 1024 * 1024;
fn check_download_free_disk(models_dir: &Path, name: &str, total_bytes: u64, already_on_disk: u64) -> Result<(), AppError> {
    let remaining = total_bytes.saturating_sub(already_on_disk);
    if remaining == 0 {
        return Ok(());
    }
    let needed = remaining.saturating_add(MODEL_DOWNLOAD_DISK_RESERVE_BYTES);
    if let Some(free) = memory::available_disk_bytes(models_dir)
        && free < needed
    {
        return Err(AppError::Model(format!(
            "Not enough free disk space for {name}: needs {:.1} GB free (including verification headroom), only {:.1} GB available.",
            needed as f64 / 1_073_741_824.0,
            free as f64 / 1_073_741_824.0
        )));
    }
    Ok(())
}
fn build_hf_inspect_config(rt: &CloakRuntime, bearer_token: Option<String>, with_host: bool) -> cloak_core::HfInspectConfig {
    let cfg = rt.door_state.config();
    let mut hcfg = cloak_core::HfInspectConfig {
        security_profile: cfg.security_profile(), offline_session_enforced: cfg.offline_session_enforced,
        base_url: DEFAULT_HUGGINGFACE_BASE_URL.into(), bearer_token, ..Default::default()
    };
    if with_host {
        let models_dir = default_models_dir(&rt.data_dir);
        hcfg.host_ram_bytes = cloak_core::detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824);
        hcfg.host_free_disk_bytes = memory::available_disk_bytes(&models_dir);
        hcfg.is_apple_silicon = cloak_core::is_apple_silicon_host();
    }
    hcfg
}
fn map_studio_err(e: cloak_core::StudioError) -> AppError {
    match e { cloak_core::StudioError::PolicyBlocked(m) => AppError::SecurityProfileBlocked(m), other => AppError::Runtime(other.to_string()) }
}
fn build_taskmarket_local_corpus(rt: &CloakRuntime, cfg: &CloakConfig) -> Vec<(String, String)> {
    let mut corpus: Vec<(String, String)> = cfg.project_profiles.iter()
        .filter_map(|p| { let b = p.local_notes.trim(); (!b.is_empty()).then(|| (format!("Project: {}", p.name), b.to_string())) }).collect();
    if cfg.local_use_memory {
        let (u, m) = local_memory::read_memory_pair(&rt.data_dir, cfg);
        if !u.trim().is_empty() { corpus.push(("USER.md".into(), u)); }
        if !m.trim().is_empty() { corpus.push(("MEMORY.md".into(), m)); }
    }
    corpus
}
fn regents_ctx(rt: &CloakRuntime) -> (SecurityProfile, bool, bool, Option<String>) {
    let cfg = rt.door_state.config();
    (cfg.security_profile(), cfg.offline_session_enforced, cfg.firewall_snapshot.token_tor, rt.tor_manager.socks_addr().map(|a| format!("socks5h://{a}")))
}
#[tauri::command]
async fn regents_agent(request: cloak_core::regents_work::AgentRequest, window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<cloak_core::regents_work::Reply, String> {
    if window.label() != "main" { return Err("Open Agents in the main window.".into()); }
    let (profile, offline, via_tor, tor) = regents_ctx(&runtime);
    cloak_core::regents_work::agent(profile, offline, via_tor, tor.as_deref(), request, &runtime.data_dir).await
}
#[tauri::command]
async fn regents_work(request: cloak_core::regents_work::Request, window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<cloak_core::regents_work::Reply, String> {
    if window.label() != "main" { return Err("Open Regents in the main window.".into()); }
    if let Some(reply) = request.cancel_if_cancel() { return Ok(reply); }
    let (profile, offline, via_tor, tor) = regents_ctx(&runtime);
    cloak_core::regents_work::run(profile, offline, via_tor, tor.as_deref(), request, &runtime.data_dir).await
}
// Snapshot only. The full companion status call can start the helper and load pairing data.
#[tauri::command]
async fn regents_companion(window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<&'static str, String> {
    if window.label() != "main" { return Err("Open Regents in the main window.".into()); }
    if cloak_door::locate_handoff_sidecar().is_none() { return Ok("unavailable"); }
    Ok(match runtime.phone_companion.run_if_running(json!({"command": "status"})).await {
        Some(status) if status["name"].is_string() => "paired",
        Some(_) => "unpaired",
        None => "idle",
    })
}
#[tauri::command]
async fn open_regents_url(url: String, window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), String> {
    let cfg = runtime.door_state.config();
    if window.label() != "main" || cfg.security_profile() != SecurityProfile::PrivateCloud || cfg.offline_session_enforced || !cloak_core::regents_work::valid_url(&url) {
        return Err("This link is unavailable in the current session.".into());
    }
    window.opener().open_url(url, None::<&str>).map_err(|_| "Could not open the browser. Check your default browser and try again.".into())
}
#[tauri::command]
async fn yukon_read(request: cloak_core::yukon::YukonRequest, window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<cloak_core::yukon::YukonReply, String> {
    if window.label() != "main" { return Err("Open Yukon in the main window.".into()); }
    if let cloak_core::yukon::YukonRequest::Cancel { ref request_id } = request {
        cloak_core::yukon::cancel_request(request_id);
        return Ok(cloak_core::yukon::YukonReply::Cancelled);
    }
    let (profile, offline, via_tor, tor) = regents_ctx(&runtime);
    cloak_core::yukon::run(profile, offline, via_tor, tor.as_deref(), request).await.map_err(|e| e.to_string())
}
#[tauri::command]
async fn yukon_preflight_scan(request: cloak_core::yukon::YukonPreflightRequest, window: WebviewWindow) -> Result<cloak_core::yukon::YukonPreflightReply, String> {
    if window.label() != "main" { return Err("Open Yukon in the main window.".into()); }
    tokio::task::spawn_blocking(move || cloak_core::yukon::preflight_scan(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}
#[tauri::command]
async fn yukon_inspect_checkout(request: cloak_core::yukon::YukonCheckoutInspectRequest, window: WebviewWindow) -> Result<cloak_core::yukon::YukonCheckoutInspectReply, String> {
    if window.label() != "main" { return Err("Open Yukon in the main window.".into()); }
    tokio::task::spawn_blocking(move || cloak_core::yukon::inspect_checkout(request))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}
#[tauri::command]
async fn yukon_ops(action: String, payload: Value, app: AppHandle, window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Value, String> {
    if window.label() != "main" { return Err("Open Yukon in the main window.".into()); }
    if action == "approve" {
        let confirmed = crate::funds::confirm_owner_for(&app, "Confirm it's you to approve this frozen Yukon submission plan.").await
            .map_err(|e| e.to_string())?;
        if !confirmed {
            return Err("Owner confirmation was cancelled.".into());
        }
    }
    let dir = runtime.data_dir.clone();
    let (profile, offline, _, _) = regents_ctx(&runtime);
    let private_terms = cloak_core::PrivacyShieldPolicy::parse_private_terms(&runtime.door_state.config().effective_private_words(None));
    let epoch = cloak_core::agent_home::PolicyEpochStore::open(&dir)
        .current(Utc::now())
        .map_err(|e| format!("Policy epoch store unavailable: {e}"))?
        .map(|s| s.policy_epoch)
        .unwrap_or(0);
    tokio::task::spawn_blocking(move || {
        cloak_core::yukon_ops::dispatch_yukon_ops_action(&dir, &action, payload, profile, offline, epoch, &private_terms)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}
#[tauri::command]
async fn open_yukon_url(url: String, window: WebviewWindow, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), String> {
    let cfg = runtime.door_state.config();
    if window.label() != "main" || cfg.security_profile() != SecurityProfile::PrivateCloud || cfg.offline_session_enforced || !cloak_core::yukon::valid_external_url(&url) {
        return Err("This link is unavailable in the current session.".into());
    }
    window.opener().open_url(url, None::<&str>).map_err(|_| "Could not open the browser. Check your default browser and try again.".into())
}
#[tauri::command]
async fn taskmarket_action(action: String, params: Value, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Value, AppError> {
    run_taskmarket_action_with_app(&runtime, Some(&app), &action, params).await
}
fn require_expected_policy_epoch(params: &Value, live: &cloak_core::PolicySnapshot) -> Result<u64, AppError> {
    let expected_epoch = params
        .get("expectedPolicyEpoch")
        .and_then(Value::as_u64)
        .filter(|&e| e > 0)
        .ok_or_else(|| {
            AppError::InvalidInput(
                "policy_epoch_required: expectedPolicyEpoch must be a positive policy epoch.".into(),
            )
        })?;
    if live.policy_epoch != expected_epoch {
        return Err(AppError::InvalidInput(format!(
            "policy_epoch_drift: expected epoch {expected_epoch}, live epoch is {}",
            live.policy_epoch
        )));
    }
    Ok(expected_epoch)
}
fn resolve_arkhai_evm_wallet(rt: &CloakRuntime, include_key: bool) -> Option<(String, String, Option<zeroize::Zeroizing<String>>)> {
    let g = lock_state(&rt.credentials).ok()?;
    let addr = g.wallet_address_for_kind(WalletKind::Arkhai)?;
    let key = include_key
        .then(|| g.wallet_private_key_for_kind(WalletKind::Arkhai).map(|k| zeroize::Zeroizing::new(k.to_string())))
        .flatten();
    if include_key && key.is_none() {
        return None;
    }
    Some(("Arkhai Wallet".into(), addr.to_string(), key))
}
#[tauri::command]
async fn arkhai_action(
    action: String,
    params: Value,
    window: WebviewWindow,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::InvalidInput("Open Arkhai SCM in the main window.".into()));
    }
    run_arkhai_action_with_app(&runtime, Some(&app), &action, params).await
}
fn arkhai_local_wallet_json(rt: &CloakRuntime) -> Value {
    match resolve_arkhai_evm_wallet(rt, false) {
        Some((label, addr, _)) => json!({ "hasWallet": true, "walletLabel": label, "walletAddress": addr }),
        None => json!({ "hasWallet": false }),
    }
}
pub(crate) async fn run_arkhai_action_with_app(
    rt: &CloakRuntime,
    app: Option<&AppHandle>,
    action: &str,
    mut params: Value,
) -> Result<Value, AppError> {
    let op = action.strip_prefix("arkhai.").unwrap_or(action);
    if !params.is_object() {
        params = json!({});
    }
    let cfg = rt.door_state.config();
    let has_tor = rt.tor_manager.socks_addr().is_some();
    if op == "create_wallet" {
        crate::funds::ensure_wallet_terms(&cfg)?;
        let existing = resolve_arkhai_evm_wallet(rt, false);
        let (label, addr) = if let Some((l, a, _)) = existing {
            (l, a)
        } else {
            let mut g = lock_state(&rt.credentials)?;
            let summary = g
                .create_wallet(WalletKind::Arkhai, "Arkhai Wallet")
                .map_err(|e| AppError::Vault(e.to_string()))?;
            drop(g);
            if let Some(app_handle) = app {
                sync_tray_and_emit(app_handle, &rt.snapshot());
            }
            ("Arkhai Wallet".to_string(), summary.address)
        };
        return Ok(json!({
            "hasWallet": true,
            "walletLabel": label,
            "walletAddress": addr,
            "balanceChecked": false,
            "message": "Dedicated Arkhai Wallet ready for Ethereum Mainnet and Base Sepolia."
        }));
    }
    if op == "wallet_status" {
        let Some((label, addr, _)) = resolve_arkhai_evm_wallet(rt, false) else {
            return Ok(json!({
                "hasWallet": false,
                "balanceChecked": false,
                "message": "No Arkhai Wallet set up yet. Select Create Arkhai Wallet to generate a dedicated Ethereum Mainnet / Base Sepolia key."
            }));
        };
        if let Err(err) = cloak_core::arkhai::evm::require_direct_https_posture(cfg.security_profile(), cfg.offline_session_enforced) {
            return Ok(json!({
                "hasWallet": true,
                "walletLabel": label,
                "walletAddress": addr,
                "balanceChecked": false,
                "message": err.to_string()
            }));
        }
        if let Some(obj) = params.as_object_mut() {
            obj.entry("walletAddress").or_insert_with(|| json!(addr));
        }
        let mut out = cloak_core::dispatch_arkhai_action_async(
            &rt.data_dir, op, params, cfg.security_profile(), cfg.offline_session_enforced, has_tor, Utc::now(),
        )
        .await
        .map_err(|e| AppError::InvalidInput(format!("{}: {e}", e.code())))?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("hasWallet".into(), json!(true));
            obj.insert("walletLabel".into(), json!(label));
            obj.insert("balanceChecked".into(), json!(true));
        }
        return Ok(out);
    }
    if op == "approve_step_b" {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("liveBroadcast".into(), json!(false));
        }
        if let Some(app_handle) = app {
            let deal_id = params.get("dealId").and_then(Value::as_str).unwrap_or("Arkhai deal");
            let prompt = format!("Confirm it's you to lock local simulated Alkahest escrow for {deal_id} (zero on-chain spend).");
            crate::funds::require_owner(
                app_handle,
                &prompt,
                "Owner verification was canceled, so the simulated escrow was not locked.",
            )
            .await?;
            if let Some(obj) = params.as_object_mut() {
                obj.insert("ownerAuthVerified".into(), json!(true));
            }
        }
    } else if matches!(op, "live_lock_escrow" | "live_reclaim_escrow") {
        let app_handle = app.ok_or_else(|| AppError::InvalidInput("approval_required: Interactive OS owner authentication is required for live on-chain transactions.".into()))?;
        crate::funds::ensure_wallet_terms(&cfg)?;
        cloak_core::arkhai::evm::require_direct_https_posture(cfg.security_profile(), cfg.offline_session_enforced)
            .map_err(|e| AppError::SecurityProfileBlocked(e.to_string()))?;
        let (_, expected_addr, _) = resolve_arkhai_evm_wallet(rt, false)
            .ok_or_else(|| AppError::NotFound("Create a dedicated Arkhai Wallet first.".into()))?;
        let deal_id = params.get("dealId").and_then(Value::as_str).unwrap_or("deal");
        let prompt = if op == "live_lock_escrow" {
            format!("Confirm it's you to lock live Arkhai Alkahest USDC escrow for {deal_id}.")
        } else {
            format!("Confirm it's you to reclaim expired Arkhai Alkahest USDC escrow for {deal_id}.")
        };
        crate::funds::require_owner(app_handle, &prompt, "Owner verification was canceled, so no on-chain transaction was sent.").await?;
        let fresh_cfg = rt.door_state.config();
        crate::funds::ensure_wallet_terms(&fresh_cfg)?;
        cloak_core::arkhai::evm::require_direct_https_posture(fresh_cfg.security_profile(), fresh_cfg.offline_session_enforced)
            .map_err(|e| AppError::SecurityProfileBlocked(e.to_string()))?;
        let (_, addr, key) = resolve_arkhai_evm_wallet(rt, true)
            .ok_or_else(|| AppError::NotFound("EVM wallet is no longer available after owner verification.".into()))?;
        if !addr.eq_ignore_ascii_case(&expected_addr) {
            return Err(AppError::InvalidInput("Active EVM wallet changed during verification. Review again.".into()));
        }
        let key_hex = key.ok_or_else(|| AppError::Vault("Wallet private key unavailable.".into()))?;
        if let Some(obj) = params.as_object_mut() {
            obj.insert("ownerAuthVerified".into(), json!(true));
        }
        let fresh_tor = rt.tor_manager.socks_addr().is_some();
        let mut out = cloak_core::arkhai::dispatch_arkhai_live_wallet_action(
            &rt.data_dir, op, params, &addr, key_hex, fresh_cfg.security_profile(), fresh_cfg.offline_session_enforced, fresh_tor, Utc::now(),
        )
        .await
        .map_err(|e| AppError::InvalidInput(format!("{}: {e}", e.code())))?;
        if let Some(snap) = out.get_mut("snapshot").and_then(Value::as_object_mut) {
            snap.insert("localWallet".into(), arkhai_local_wallet_json(rt));
        }
        return Ok(out);
    }
    let fresh_cfg = rt.door_state.config();
    let fresh_tor = rt.tor_manager.socks_addr().is_some();
    let mut out = cloak_core::dispatch_arkhai_action_async(
        &rt.data_dir, op, params, fresh_cfg.security_profile(), fresh_cfg.offline_session_enforced, fresh_tor, Utc::now(),
    )
    .await
    .map_err(|e| AppError::InvalidInput(format!("{}: {e}", e.code())))?;
    if op == "snapshot" {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("localWallet".into(), arkhai_local_wallet_json(rt));
        }
    } else if let Some(snap) = out.get_mut("snapshot").and_then(Value::as_object_mut) {
        snap.insert("localWallet".into(), arkhai_local_wallet_json(rt));
    }
    Ok(out)
}
#[tauri::command]
async fn paranoid_action(
    action: String,
    params: Value,
    runtime: State<'_, Arc<CloakRuntime>>,
    cover_ctrl: State<'_, Arc<Mutex<cloak_core::CoverSessionController>>>,
) -> Result<Value, AppError> {
    let payload = if action == "status" || action == "paranoid.status" {
        let cfg = runtime.door_state.config();
        let eff_profile = cfg.effective_security_profile();
        let tor_ready = runtime.tor_manager.status().state == cloak_core::TorState::Bootstrapped;
        let cover_state = cover_ctrl
            .lock()
            .map(|g| g.state)
            .unwrap_or(cloak_core::CoverLiveState::Off);
        let models_dir = default_models_dir(&runtime.data_dir);
        let installed_local = scan_installed_models(&models_dir, None)
            .ok()
            .is_some_and(|models| models.iter().any(|m| m.installed));
        let local_ready =
            runtime.managed_llama.status().running || cfg.local_server_url.is_some() || installed_local;
        let spend_snap = runtime.door_state.spend_snapshot();
        let budget_enforceable = cfg.spend_policy.enabled && spend_snap.corruption.is_none();
        let rem = budget_enforceable
            .then(|| spend_snap.remaining_today_micro_usd(cfg.spend_policy.daily_limit_micro_usd));
        serde_json::to_value(cloak_core::ParanoidReadinessInput {
            paranoid_enabled: cfg.paranoid_mode_enabled,
            security_profile: eff_profile,
            offline_session_enforced: cfg.offline_session_enforced,
            platform: cloak_core::PlatformKind::current(),
            local_model_ready: local_ready,
            installed_model_label: (!cfg.default_model.trim().is_empty())
                .then(|| cfg.default_model.clone()),
            host_ram_gb: cloak_core::detect_system_memory_gib().unwrap_or(16),
            remote_route: params
                .get("remoteRoute")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(cloak_core::DoorRoute::Zkapi),
            tor_ready,
            cover_required: cfg.paranoid_mode_enabled || eff_profile.enforces_tor_and_cover() || cfg.firewall_snapshot.cover,
            cover_state,
            zkapi_ready: runtime.current_zkapi_client().is_some(),
            rewriter_ready: installed_local,
            budget_enforceable,
            remaining_budget_micro_usd: rem,
            pending_question_review: params
                .get("pendingQuestionReview")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            caller_requested_remote: false,
        })
        .map_err(|e| AppError::Runtime(e.to_string()))?
    } else if action == "prepare_live_consultation" || action == "paranoid.prepare_live_consultation" {
        let cfg = runtime.door_state.config();
        let measured_notes_chars = if cfg.local_use_memory {
            let (u, m) = local_memory::read_memory_pair(&runtime.data_dir, &cfg);
            u.trim().chars().count() + m.trim().chars().count()
        } else {
            0
        };
        let mut enriched = params;
        if let Some(obj) = enriched.as_object_mut() {
            obj.insert("localNotesCharCount".into(), Value::from(measured_notes_chars));
        }
        enriched
    } else {
        params
    };
    cloak_core::dispatch_paranoid_action(&action, payload)
        .map_err(|(_, m)| AppError::InvalidInput(m))
}

#[tauri::command]
async fn agent_home_action(action: String, params: Value, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Value, AppError> {
    let dir = runtime.data_dir.clone();
    let mut pre_policy: Option<cloak_core::PolicySnapshot> = None;
    if matches!(action.as_str(), "proposal_approve_handoff" | "handoff_recover" | "siwa_grant_approve") {
        let pre_cfg = runtime.door_state.config();
        let pre_ctx = agent_home_policy::host_policy_context(&runtime, &pre_cfg);
        let pre_dir = dir.clone();
        let snap = tokio::task::spawn_blocking(move || {
            agent_home_policy::observe_live_policy(&pre_dir, &pre_cfg, &pre_ctx, Utc::now())
                .map_err(|e| AppError::InvalidInput(format!("{}: {e}", e.code())))
        })
        .await
        .map_err(|e| AppError::InvalidInput(format!("agent_home join error: {e}")))??;
        require_expected_policy_epoch(&params, &snap)?;
        let prompt = if action == "siwa_grant_approve" {
            "Confirm it's you to approve this SIWA agent access grant."
        } else if action == "handoff_recover" {
            "Confirm it's you to recover and finish this approved Agent Home proposal."
        } else {
            "Confirm it's you to approve and save this Agent Home proposal."
        };
        if !crate::funds::confirm_owner_for(&app, prompt).await? {
            return Err(AppError::InvalidInput(
                "owner_auth_cancelled: Owner verification was cancelled — proposal was not approved.".into(),
            ));
        }
        pre_policy = Some(snap);
    }
    let cfg = runtime.door_state.config();
    let ctx = agent_home_policy::host_policy_context(&runtime, &cfg);
    tokio::task::spawn_blocking(move || {
        if let Some(ref pre) = pre_policy {
            let post = agent_home_policy::observe_live_policy(&dir, &cfg, &ctx, Utc::now())
                .map_err(|e| AppError::InvalidInput(format!("{}: {e}", e.code())))?;
            if post.policy_epoch != pre.policy_epoch || post.posture_hash != pre.posture_hash {
                return Err(AppError::InvalidInput(format!(
                    "policy_epoch_drift: security posture changed during owner confirmation (epoch {} -> {}). Review and approve again.",
                    pre.policy_epoch, post.policy_epoch
                )));
            }
        }
        run_agent_home_action(&dir, &cfg, &ctx, &action, params)
    })
    .await
    .map_err(|e| AppError::InvalidInput(format!("agent_home join error: {e}")))?
}
fn run_agent_home_action(dir: &Path, cfg: &CloakConfig, ctx: &agent_home_policy::HostPolicyContext, action: &str, params: Value) -> Result<Value, AppError> {
    let now = Utc::now();
    let map_err = |e: cloak_core::AgentHomeError| AppError::InvalidInput(format!("{}: {e}", e.code()));
    fn to_val(v: impl serde::Serialize) -> Result<Value, AppError> {
        serde_json::to_value(v).map_err(|e| AppError::InvalidInput(e.to_string()))
    }
    let parse_uuid = |key: &str| -> Result<Uuid, AppError> {
        let raw = params.get(key).and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput(format!("{key} is required")))?;
        Uuid::parse_str(raw).map_err(|e| AppError::InvalidInput(format!("invalid {key}: {e}")))
    };
    let effective_profile = cfg.effective_security_profile();
    let owner = cloak_core::Principal {
        principal_id: Uuid::nil(),
        kind: cloak_core::PrincipalKind::Owner,
        label: "Owner".into(),
        parent_principal_id: None,
        harness_id: None,
    };
    match action {
        "policy_snapshot" => to_val(agent_home_policy::observe_live_policy(dir, cfg, ctx, now).map_err(map_err)?),
        "pack_list" => to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.list_packs().map_err(map_err)?),
        "pack_upsert" => {
            let pack: cloak_core::ProjectContextPack = serde_json::from_value(params.get("pack").cloned().unwrap_or(Value::Null)).map_err(|e| AppError::InvalidInput(format!("invalid pack: {e}")))?;
            to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.upsert_pack(pack, now).map_err(map_err)?)
        }
        "pack_delete" => to_val(json!({ "deleted": cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.delete_pack(parse_uuid("projectId")?).map_err(map_err)? })),
        "proposal_list" => to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.list_proposals().map_err(map_err)?),
        "proposal_draft" => to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.inspect_staged_handoff(parse_uuid("proposalId")?).map_err(map_err)?),
        "proposal_approve_handoff" => {
            let pid = parse_uuid("proposalId")?;
            let hash = params.get("expectedProposalHash").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("expectedProposalHash is required".into()))?;
            let live = agent_home_policy::observe_live_policy(dir, cfg, ctx, now).map_err(map_err)?;
            require_expected_policy_epoch(&params, &live)?;
            to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.approve_staged_handoff_proposal(pid, hash, &owner, &live, now).map_err(map_err)?)
        }
        "handoff_recover" => {
            let pid = parse_uuid("proposalId")?;
            let live = agent_home_policy::observe_live_policy(dir, cfg, ctx, now).map_err(map_err)?;
            require_expected_policy_epoch(&params, &live)?;
            to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.recover_handoff_commit_authorized(pid, &owner, &live, now).map_err(map_err)?)
        }
        "proposal_deny" => {
            let pid = parse_uuid("proposalId")?;
            let reason = params.get("reason").and_then(Value::as_str);
            to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.deny_proposal(pid, &owner, reason).map_err(map_err)?)
        }
        "proposal_upgrade_legacy" => {
            let pid = parse_uuid("proposalId")?;
            let live = agent_home_policy::observe_live_policy(dir, cfg, ctx, now).map_err(map_err)?;
            to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.upgrade_legacy_handoff_proposal(pid, &live, now).map_err(map_err)?)
        }
        "handoff_read_verified" => to_val(cloak_core::ProjectContextPackStore::open(dir).map_err(map_err)?.read_verified_handoff(parse_uuid("projectId")?, parse_uuid("artifactId")?).map_err(map_err)?),
        "pending_proposals" => {
            let live = agent_home_policy::observe_live_policy(dir, cfg, ctx, now).map_err(map_err)?;
            to_val(cloak_core::collect_pending_proposals(dir, effective_profile, cfg.offline_session_enforced, live.policy_epoch))
        }
        "job_list" => to_val(cloak_core::JobJournal::open(dir).map_err(map_err)?.list().map_err(map_err)?),
        "job_reconcile_startup" => {
            let session_id: &str = params
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(cloak_core::current_runtime_session_id());
            to_val(cloak_core::JobJournal::open(dir).map_err(map_err)?.reconcile_abandoned_jobs(session_id, now).map_err(map_err)?)
        }
        "job_request_stop" => to_val(cloak_core::JobJournal::open(dir).map_err(map_err)?.request_stop(parse_uuid("jobId")?, now).map_err(map_err)?),
        "job_confirm_stop" => to_val(cloak_core::JobJournal::open(dir).map_err(map_err)?.confirm_stop(parse_uuid("jobId")?, now).map_err(map_err)?),
        "receipt_list" => {
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            to_val(cloak_core::ExecutionReceiptRecord::list_verified(dir, limit).map_err(map_err)?)
        }
        "siwa_grant_proposals" => {
            let agent_filter = params
                .get("agentId")
                .and_then(Value::as_str)
                .map(|s| Uuid::parse_str(s).map_err(|e| AppError::InvalidInput(format!("invalid agentId: {e}"))))
                .transpose()?;
            let mgr = cloak_core::SiwaIdentityManager::open(dir, Default::default());
            to_val(mgr.list_grant_proposals(agent_filter).map_err(|e| AppError::InvalidInput(e.to_string()))?)
        }
        "siwa_grant_approve" => {
            let pid = parse_uuid("proposalId")?;
            let hash = params
                .get("expectedProposalHash")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::InvalidInput("expectedProposalHash is required".into()))?;
            let live = agent_home_policy::observe_live_policy(dir, cfg, ctx, now).map_err(map_err)?;
            require_expected_policy_epoch(&params, &live)?;
            let mgr = cloak_core::SiwaIdentityManager::open(dir, Default::default());
            let (proposal, grant) = mgr
                .approve_grant_proposal(pid, hash, live.policy_epoch)
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            to_val(json!({ "proposal": proposal, "grant": grant }))
        }
        "siwa_grant_deny" => {
            let pid = parse_uuid("proposalId")?;
            let reason = params.get("reason").and_then(Value::as_str).map(ToOwned::to_owned);
            let mgr = cloak_core::SiwaIdentityManager::open(dir, Default::default());
            to_val(mgr.deny_grant_proposal(pid, reason).map_err(|e| AppError::InvalidInput(e.to_string()))?)
        }
        other => Err(AppError::InvalidInput(format!("unsupported agent_home action: {other}"))),
    }
}
tauri_sync_cmd!(get_platform_isolation_posture() -> cloak_core::PlatformIsolationPosture => cloak_core::detect_platform_isolation_posture());
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn compare_local_model_profiles(
    prompt: String,
    baseline_artifact_id: String,
    baseline_base_url: String,
    baseline_model_id: String,
    candidate_artifact_id: String,
    candidate_base_url: String,
    candidate_model_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<cloak_core::ProfileComparisonReport, AppError> {
    let store = cloak_core::PinnedArtifactStore::open(&runtime.data_dir);
    let label_fp = |aid: &str, fallback_label: &str| {
        let lbl = store.data.artifacts.iter().find(|a| a.artifact_id == aid).map(|a| a.display_name.clone()).unwrap_or_else(|| fallback_label.into());
        let fp = store.data.profiles.iter().find(|p| p.artifact_id == aid).map(|p| p.fingerprint.clone()).unwrap_or_default();
        (lbl, fp)
    };
    let (base_lbl, base_fp) = label_fp(&baseline_artifact_id, &baseline_model_id);
    let (cand_lbl, cand_fp) = label_fp(&candidate_artifact_id, &candidate_model_id);
    cloak_core::compare_two_profiles(cloak_core::CompareProfilesRequest {
        prompt,
        baseline: cloak_core::CompareTargetInput { label: base_lbl, artifact_id: baseline_artifact_id, base_url: baseline_base_url, model_id: baseline_model_id, profile_fingerprint: base_fp },
        candidate: cloak_core::CompareTargetInput { label: cand_lbl, artifact_id: candidate_artifact_id, base_url: candidate_base_url, model_id: candidate_model_id, profile_fingerprint: cand_fp },
        max_tokens: Some(192),
        timeout_secs: None,
        reference_usd_per_million_tokens: None,
    }).await.map_err(|e| AppError::Runtime(e.to_string()))
}
tauri_sync_cmd!(list_provider_definitions() -> Value => serde_json::to_value(cloak_core::ProviderRegistry::bundled().list()).unwrap_or_else(|_| json!([])));
#[tauri::command]
async fn get_provider_privacy_taxonomy(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    let tor_running = runtime.tor_manager.socks_addr().is_some();
    let ctx = cloak_core::RuntimePrivacyContext {
        tor_running, token_tor: cfg.firewall_snapshot.token_tor, near_tor: cfg.firewall_snapshot.near_tor, orbio_tor: cfg.orbio_tor, prime_tor: cfg.prime_tor,
        surplus_require_zdr: cfg.surplus_require_zdr, venice_all_tiers: cfg.venice_all_tiers,
        openrouter_require_zdr: cfg.openrouter_require_zdr, engy_require_zdr: cfg.engy_require_zdr,
        prime_show_gateway: cfg.prime_show_gateway_models, chutes_e2ee_enabled: cfg.chutes_e2ee_enabled,
        gray_tor: cfg.gray_via_tor, gray_trusted_hosts: cfg.gray_trusted_hosts,
        blackthorn_direct_cvm: cfg.blackthorn_connection_mode == cloak_core::BlackthornConnectionMode::DirectCvm,
        blackthorn_tor: cfg.blackthorn_tor,
        fireworks_us_only: cfg.fireworks_residency == cloak_core::FireworksResidency::UsOnly,
    };
    Ok(serde_json::to_value(cloak_core::ProviderRegistry::bundled().evaluate_taxonomy(&ctx)).unwrap_or_else(|_| json!({})))
}
tauri_sync_cmd!(start_openrouter_pkce(callback_port: u16) -> Result<Value, AppError> => {
    let s = cloak_door::OpenRouterPkceSession::start(callback_port, Utc::now()).map_err(AppError::Runtime)?;
    Ok(json!({ "authUrl": s.auth_url, "callbackUrl": s.callback_url, "state": s.state, "challenge": s.challenge, "expiresAt": s.expires_at.to_rfc3339() }))
});

blocking_rt_cmd!(get_model_share_status() -> Value, |rt| {
    let snap = cloak_model_share::runtime::global_share_runtime().snapshot(&rt.data_dir).map_err(AppError::Storage)?;
    platform_io::to_json_value(snap)
});

#[tauri::command]
async fn show_model_share_install(install_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let (data_dir, id) = (runtime.data_dir.clone(), install_id.trim().to_string());
    let (view_dir, found_id) = tokio::task::spawn_blocking(move || -> Result<(PathBuf, String), AppError> {
        let snap = cloak_model_share::runtime::global_share_runtime().snapshot(&data_dir).map_err(AppError::Storage)?;
        let install = snap.coordinator.installs.get(&id).ok_or_else(|| AppError::Model("That bundle is no longer on this device.".into()))?;
        Ok((install.runtime_view_dir.clone(), install.install_id.clone()))
    }).await??;
    app.opener().reveal_item_in_dir(&view_dir).map_err(|e| { session_log::note("model", format!("could not show shared bundle {found_id}: {e:?}")); AppError::Model("Cloak couldn't open the bundle's folder. Try again.".into()) })
}

fn share_tor_routed(via_tor: Option<bool>, mirror: Option<&str>) -> bool {
    via_tor.unwrap_or(false) || cloak_model_share::openface::mirror_url_is_tor_onion(mirror)
}

fn share_control_ctx<'a>(
    cfg: &CloakConfig,
    tor_proxy: Option<&'a str>,
    via_tor: Option<bool>,
) -> cloak_model_share::openface::ControlPlaneContext<'a> {
    cloak_model_share::openface::ControlPlaneContext {
        tor_socks_proxy: tor_proxy,
        via_tor: via_tor.unwrap_or(false),
        profile: cfg.security_profile(),
        offline_session_enforced: cfg.offline_session_enforced,
    }
}

fn share_json<T: serde::Serialize, E: ToString>(res: Result<T, E>) -> Result<Value, AppError> {
    platform_io::to_json_value(res.map_err(|e| AppError::Runtime(e.to_string()))?)
}

rt_cmds! {
    async
    browse_openface_catalog(
        mirror_url: Option<String>,
        query: Option<String>,
        category: Option<String>,
        health: Option<String>,
        sort_by: Option<String>,
        limit: Option<u32>,
        offset: Option<u32>,
        max_size_bytes: Option<u64>, safe_only: Option<bool>, official_only: Option<bool>, via_tor: Option<bool>, offline_snapshot_only: Option<bool>
    ) -> Value, |rt| {
        let cfg = rt.door_state.config();
        let q = cloak_model_share::openface::OpenFaceBrowseQuery {
            mirror_url: mirror_url.clone(), query: query.unwrap_or_default(), repo_type: Some("all".into()), category, health,
            sort_by: sort_by.or_else(|| Some("recommended".into())), limit: Some(limit.unwrap_or(25).clamp(1, 50)), offset, max_size_bytes,
            safe_only: safe_only.unwrap_or(false), official_only: official_only.unwrap_or(false),
        };
        if offline_snapshot_only.unwrap_or(false) {
            let data_dir = rt.data_dir.clone();
            let res = tokio::task::spawn_blocking(move || cloak_model_share::snapshot::search_local_snapshot(&data_dir, &q)).await?;
            return share_json(res);
        }
        let tor_proxy = platform_io::tor_socks5h_proxy(rt);
        let tor_routed = share_tor_routed(via_tor, mirror_url.as_deref());
        share_json(cloak_model_share::openface::fetch_openface_browse_with_options(
            &q, cfg.security_profile(), cfg.offline_session_enforced, tor_proxy.as_deref(), tor_routed,
        ).await)
    };
    sync_openface_snapshot(mirror_url: Option<String>, via_tor: Option<bool>, force_refresh: Option<bool>, offline_only: Option<bool>) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), Some(share_tor_routed(via_tor, mirror_url.as_deref())));
        share_json(cloak_model_share::snapshot::sync_openface_snapshot(
            &rt.data_dir, mirror_url.as_deref(), force_refresh.unwrap_or(false), offline_only.unwrap_or(false), ctx,
        ).await)
    };
    find_openface_sha256(sha256: String, include_pirateface: Option<bool>, pirateface_api_base: Option<String>, via_tor: Option<bool>) -> Value, |rt| {
        let cfg = rt.door_state.config();
        let include_pf = include_pirateface.unwrap_or(false);
        let tor_proxy = if include_pf { platform_io::tor_socks5h_proxy(rt) } else { None };
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), Some(include_pf && via_tor.unwrap_or(false)));
        let res = cloak_model_share::pirateface::find_sha256_provenance(
            &rt.data_dir, &sha256, include_pf, pirateface_api_base.as_deref(), ctx,
        ).await;
        share_json(res)
    };
    get_pirateface_home(api_base: Option<String>, via_tor: Option<bool>) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), via_tor);
        share_json(cloak_model_share::pirateface::fetch_pirateface_home(Some(&rt.data_dir), api_base.as_deref(), ctx).await)
    };
    lookup_pirateface_repo(repo_id: String, quant: Option<String>, api_base: Option<String>, via_tor: Option<bool>) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), via_tor);
        let res = cloak_model_share::pirateface::lookup_pirateface_repo(
            Some(&rt.data_dir), api_base.as_deref(), &repo_id, quant.as_deref(), ctx,
        ).await;
        share_json(res)
    };
    start_pirateface_download(
        repo_id: String, quant: Option<String>, include_patterns: Option<Vec<String>>, license_hint: Option<String>,
        expected_revision: Option<String>, expected_infohash: Option<String>, expected_manifest_fingerprint: Option<String>,
        api_base: Option<String>,
        use_p2p: bool,
        transport_mode: Option<cloak_model_share::runtime::DownloadTransportMode>,
        allow_dht: Option<bool>,
        via_tor: Option<bool>,
        explicit_p2p_consent: bool
    ) -> Value, |rt| {
        let cfg = rt.door_state.config();
        let req = cloak_model_share::runtime::PirateFaceDownloadRequest {
            data_dir: rt.data_dir.clone(), api_base, repo_id, quant, include_patterns: include_patterns.unwrap_or_default(),
            license_hint, expected_revision, expected_infohash, expected_manifest_fingerprint, use_p2p, transport_mode,
            allow_dht: allow_dht.unwrap_or(true), tor_socks_proxy: platform_io::tor_socks5h_proxy(rt), via_tor: via_tor.unwrap_or(false),
            profile: cfg.security_profile(), offline_session_enforced: cfg.offline_session_enforced, explicit_p2p_consent,
        };
        share_json(cloak_model_share::runtime::global_share_runtime().start_pirateface_download(req).await)
    };
    start_openface_download(
        selection: cloak_model_share::openface::OpenFaceSelection,
        include_patterns: Option<Vec<String>>,
        use_p2p: bool,
        transport_mode: Option<cloak_model_share::runtime::DownloadTransportMode>,
        allow_dht: Option<bool>,
        via_tor: Option<bool>,
        explicit_p2p_consent: bool
    ) -> Value, |rt| {
        let cfg = rt.door_state.config();
        let tor_routed = share_tor_routed(via_tor, Some(&selection.mirror_url));
        let req = cloak_model_share::runtime::OpenFaceDownloadRequest {
            data_dir: rt.data_dir.clone(), selection, include_patterns: include_patterns.unwrap_or_default(), use_p2p, transport_mode,
            allow_dht: allow_dht.unwrap_or(true), tor_socks_proxy: platform_io::tor_socks5h_proxy(rt), via_tor: tor_routed,
            profile: cfg.security_profile(), offline_session_enforced: cfg.offline_session_enforced, explicit_p2p_consent,
        };
        share_json(cloak_model_share::runtime::global_share_runtime().start_openface_download_with_options(req).await)
    };
    preview_openface_file(
        mirror_url: Option<String>, repo_type: Option<String>, repo_id: String, revision: String, subset: Option<String>,
        path: String, expected_sha256: String, via_tor: Option<bool>
    ) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let req = cloak_model_share::openface::OpenFacePreviewRequest {
            data_dir: Some(&rt.data_dir),
            mirror_url: mirror_url.as_deref(),
            repo_type: repo_type.as_deref().unwrap_or("model"),
            repo_id: &repo_id,
            revision: &revision,
            subset: subset.as_deref().unwrap_or(""),
            rel_path: &path,
            expected_sha256: &expected_sha256,
        };
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), Some(share_tor_routed(via_tor, mirror_url.as_deref())));
        share_json(cloak_model_share::openface::fetch_verified_file_preview(req, ctx).await)
    };
    get_openface_endangered_slim(mirror_url: Option<String>, limit: Option<u32>, via_tor: Option<bool>) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), Some(share_tor_routed(via_tor, mirror_url.as_deref())));
        share_json(cloak_model_share::openface::fetch_openface_endangered_slim(mirror_url.as_deref(), limit, ctx).await)
    };
    start_model_share_seed(install_id: String, upload_cap_bps: Option<u64>, allow_dht: Option<bool>, explicit_seed_consent: bool) -> Value, |rt| {
        let cfg = rt.door_state.config();
        share_json(cloak_model_share::runtime::global_share_runtime().start_seed_for_install(
            rt.data_dir.clone(), install_id, upload_cap_bps, allow_dht.unwrap_or(true),
            cfg.security_profile(), cfg.offline_session_enforced, explicit_seed_consent,
        ).await)
    };
    stop_model_share(id: Option<String>) -> Value, |rt| {
        let stopped = cloak_model_share::runtime::global_share_runtime()
            .stop_transfers(&rt.data_dir, id.as_deref()).await.map_err(AppError::Runtime)?;
        Ok(json!({ "stopped": stopped }))
    };
}

rt_cmds! {
    blocking
    export_model_share_hf_cache(install_id: String, hub_dir: Option<String>, preserve_existing_ref: Option<bool>) -> Value, |rt| {
        let hub = hub_dir.map(PathBuf::from);
        let preserve = preserve_existing_ref.unwrap_or(false);
        share_json(cloak_model_share::storage_interop::export_install_to_hf_cache(&rt.data_dir, &install_id, hub.as_deref(), preserve))
    };
    scan_cross_seed_dirs(dirs: Vec<String>, min_anchor_bytes: Option<u64>) -> Value, |rt| {
        let paths: Vec<PathBuf> = dirs.into_iter().map(PathBuf::from).collect();
        share_json(cloak_model_share::storage_interop::scan_local_dirs_for_cross_seed(&rt.data_dir, &paths, min_anchor_bytes))
    };
    ingest_cross_seed_match(infohash_v2: String, matched_files: Vec<cloak_model_share::storage_interop::CrossSeedMatchedFile>) -> Value, |rt| {
        share_json(cloak_model_share::runtime::global_share_runtime().ingest_cross_seed_repo(&rt.data_dir, &infohash_v2, &matched_files))
    };
    adopt_model_share_for_chat(install_id: String, set_active: Option<bool>) -> Value, |rt| {
        let ram = cloak_core::detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824);
        let free_disk = cloak_model_share::runtime::available_volume_bytes(&rt.data_dir);
        let res = cloak_model_share::runtime::adopt_install_for_local_chat(
            &rt.data_dir,
            &install_id,
            ram,
            free_disk,
            set_active.unwrap_or(true),
        )
            .map_err(AppError::Model)?;
        platform_io::to_json_value(res)
    };
    set_model_share_seeding_policy(policy: cloak_model_share::runtime::SeedingPolicyConfig) -> Value, |rt| {
        let saved = cloak_model_share::runtime::save_seeding_policy(&rt.data_dir, policy).map_err(AppError::Storage)?;
        platform_io::to_json_value(saved)
    };
    dedupe_local_model_weights(dirs: Option<Vec<String>>, apply_cow: Option<bool>) -> Value, |rt| {
        let paths: Vec<PathBuf> = dirs.unwrap_or_default().into_iter().map(PathBuf::from).collect();
        share_json(cloak_model_share::storage_interop::scan_and_dedupe_local_weights(&rt.data_dir, &paths, apply_cow.unwrap_or(false)))
    };
    export_model_share_ollama(install_id: String, model_name: Option<String>, invoke_cli: Option<bool>) -> Value, |rt| {
        let invoke = invoke_cli.unwrap_or(false);
        share_json(cloak_model_share::storage_interop::export_install_to_ollama(&rt.data_dir, &install_id, model_name.as_deref(), invoke))
    };
    pack_local_dir_for_sharing(source_dir: String, repo_id: String, revision_sha: String, license_spdx: String) -> Value, |rt| {
        let res = cloak_model_share::runtime::global_share_runtime()
            .pack_local_dir_for_sharing(&rt.data_dir, Path::new(&source_dir), &repo_id, &revision_sha, &license_spdx);
        share_json(res)
    };
    resolve_swarm_proposal(proposal_id: String, status: String) -> Value, |rt| {
        let updated = cloak_model_share::mcp::resolve_swarm_proposal(&rt.data_dir, &proposal_id, &status).map_err(AppError::Storage)?;
        Ok(json!({ "updated": updated }))
    };
}

#[tauri::command]
async fn verify_openface_serverless(
    payload_json: String,
    expected_repo_type: Option<String>,
    expected_repo_id: Option<String>,
    expected_subset: Option<String>,
) -> Result<Value, AppError> {
    tokio::task::spawn_blocking(move || {
        let expected = expected_repo_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|id| {
            (expected_repo_type.as_deref().unwrap_or("model"), id, expected_subset.as_deref().unwrap_or(""))
        });
        let verified = cloak_model_share::serverless::verify_serverless_pointer_json(&payload_json, expected)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        platform_io::to_json_value(verified)
    }).await?
}

#[tauri::command]
async fn list_cross_seed_roots() -> Result<Value, AppError> {
    let res = tokio::task::spawn_blocking(cloak_model_share::storage_interop::discover_default_model_dirs).await?;
    platform_io::to_json_value(res)
}

#[tauri::command]
async fn inspect_local_torrent(input: String) -> Result<Value, AppError> {
    tokio::task::spawn_blocking(move || {
        let trimmed = input.trim();
        if trimmed.is_empty() { return Err(AppError::InvalidInput("Enter a .torrent file path or magnet: URI.".into())); }
        if trimmed.starts_with("magnet:") {
            let mag = cloak_model_share::inspect_magnet_uri(trimmed, &[]).map_err(|e| AppError::InvalidInput(e.to_string()))?;
            Ok(json!({ "kind": "magnet", "magnet": mag }))
        } else {
            let bytes = fs::read(PathBuf::from(trimmed)).map_err(|e| AppError::Storage(format!("Could not read .torrent file: {e}")))?;
            let tor = cloak_model_share::inspect_local_torrent_bytes(&bytes, &[]).map_err(|e| AppError::InvalidInput(e.to_string()))?;
            Ok(json!({ "kind": "torrent", "torrent": tor }))
        }
    }).await?
}

#[tauri::command]
async fn fetch_antscan_marketplace(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    if cfg.offline_session_enforced || cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(AppError::SecurityProfileBlocked("Set Allowed connections to Cloud allowed to browse Antscan offers.".into()));
    }
    let mut resp = if cfg.firewall_snapshot.token_tor {
        let addr = runtime.tor_manager.socks_addr().ok_or_else(|| AppError::Runtime("Start Tor to browse Antscan over Tor, or turn off Tor for cloud connections.".into()))?;
        let tor_client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).proxy(reqwest::Proxy::all(format!("socks5h://{addr}")).map_err(|e| AppError::Runtime(e.to_string()))?).timeout(Duration::from_secs(20)).build().map_err(|e| AppError::Runtime(e.to_string()))?;
        tor_client.get("https://antscan.co/api/marketplace?limit=5000").send().await
    } else {
        platform_io::http_client_no_redirect().map_err(AppError::Runtime)?.get("https://antscan.co/api/marketplace?limit=5000").timeout(Duration::from_secs(20)).send().await
    }.map_err(|e| AppError::Runtime(format!("Couldn't reach Antscan: {e}")))?;
    if !resp.status().is_success() { return Err(AppError::Runtime(format!("Antscan returned HTTP {}.", resp.status().as_u16()))); }
    const MAX_ANTSCAN_BYTES: usize = 8 * 1024 * 1024;
    if resp.content_length().is_some_and(|n| n > MAX_ANTSCAN_BYTES as u64) { return Err(AppError::Runtime("Antscan response exceeded 8 MB safety limit.".into())); }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| AppError::Runtime(format!("Couldn't read Antscan response: {e}")))? {
        if bytes.len().saturating_add(chunk.len()) > MAX_ANTSCAN_BYTES { return Err(AppError::Runtime("Antscan response exceeded 8 MB safety limit.".into())); }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|e| AppError::Runtime(format!("Antscan returned unreadable JSON: {e}")))
}

#[tauri::command]
async fn open_user_model_overrides(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<UserModelOverridesReport, AppError> {
    let rt = Arc::clone(&runtime);
    let path = tokio::task::spawn_blocking(move || rt.ensure_user_model_overrides_template()).await??;
    let _ = app.opener().open_path(path.to_string_lossy().into_owned(), None::<&str>).or_else(|_| app.opener().reveal_item_in_dir(&path));
    Ok(runtime.user_model_overrides_internal())
}

pub(crate) fn ensure_provisioning_allowed(
    rt: &CloakRuntime,
    label: &str,
) -> Result<(), AppError> {
    let cfg = rt.door_state.config();
    cloak_core::check_provisioning_allowed(
        cfg.security_profile(),
        cfg.offline_session_enforced,
        label,
    )
    .map_err(AppError::SecurityProfileBlocked)
}

#[tauri::command]
async fn download_gguf_model(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<GgufModelStatusDto, AppError> {
    ensure_provisioning_allowed(&runtime, "Model download")?;
    let (spec, dir) = (find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?, default_models_dir(&runtime.data_dir));
    run_download(&app, &runtime, &spec.id, &spec.display_name, &spec.files, || GgufModelStatusDto::from(&inspect_model_on_disk(&dir, spec.clone())).downloaded_bytes).await?;
    Ok(GgufModelStatusDto::from(&inspect_model_on_disk(&dir, spec)))
}

fn finalize_hf_artifact_install(
    data_dir: &Path,
    artifact: cloak_core::ModelArtifact,
    outcome: &cloak_core::DownloadOutcome,
) -> Result<cloak_core::PinnedArtifactStoreData, AppError> {
    let mut store = cloak_core::PinnedArtifactStore::open(data_dir);
    match outcome {
        cloak_core::DownloadOutcome::CompletedVerified(receipt) => {
            let prof = cloak_core::ExecutionProfile::default_for_artifact(&artifact, "built-in", format!("{:?}", cloak_core::detect_gpu_backend()).to_ascii_lowercase());
            store.pin_verified_download(artifact, prof, receipt).map_err(|e| AppError::Storage(e.to_string()))?;
            Ok(store.data)
        }
        cloak_core::DownloadOutcome::Paused(_) | cloak_core::DownloadOutcome::Cancelled => Ok(store.data),
        cloak_core::DownloadOutcome::Failed { message, .. } => Err(AppError::Model(message.clone())),
    }
}

#[tauri::command]
async fn install_hf_model_artifact(
    artifact: cloak_core::ModelArtifact,
    files: Vec<ModelFileSpec>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<cloak_core::PinnedArtifactStoreData, AppError> {
    ensure_provisioning_allowed(&runtime, "Hugging Face model download")?;
    if files.is_empty() { return Err(AppError::InvalidInput("Selected artifact has no verified downloadable file specs.".into())); }
    let outcome = run_download(&app, &runtime, &artifact.artifact_id, &artifact.display_name, &files, || 0).await?;
    finalize_hf_artifact_install(&runtime.data_dir, artifact, &outcome)
}

#[tauri::command]
async fn download_unfiltered_adapter(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<UnfilteredAdapterDto, AppError> {
    ensure_provisioning_allowed(&runtime, "Unfiltered adapter download")?;
    let spec = find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let adapter = spec.unfiltered_lora.ok_or_else(|| AppError::InvalidInput(format!("{} has no Unfiltered adapter.", spec.display_name)))?;
    let dir = default_models_dir(&runtime.data_dir);
    let _ = run_download(&app, &runtime, &adapter.id, "Unfiltered adapter", std::slice::from_ref(&adapter.file), || inspect_adapter_on_disk(&dir, adapter.clone()).downloaded_bytes).await?;
    Ok(UnfilteredAdapterDto::from(&inspect_adapter_on_disk(&dir, adapter)))
}

async fn run_download(app: &AppHandle, runtime: &CloakRuntime, id: &str, name: &str, files: &[ModelFileSpec], on_disk: impl Fn() -> u64) -> Result<cloak_core::DownloadOutcome, AppError> {
    let (models_dir, total_bytes) = (default_models_dir(&runtime.data_dir), files.iter().map(|f| f.size).sum::<u64>());
    let already = on_disk();
    check_download_free_disk(&models_dir, name, total_bytes, already)?;
    let initial_file = files.iter().find(|f| f.is_weights_gguf()).or_else(|| files.first()).map_or_else(|| id.into(), |f| f.path.clone());
    struct SlotGuard<'a> { runtime: &'a CloakRuntime, id: String }
    impl Drop for SlotGuard<'_> { fn drop(&mut self) { if let Ok(mut d) = self.runtime.downloads.lock() { d.remove(&self.id); } } }
    let (stop_tx, stop_rx) = oneshot::channel();
    { let mut d = lock_state(&runtime.downloads)?; if d.contains_key(id) { return Err(AppError::InvalidInput(format!("{name} is already downloading."))); } d.insert(id.into(), Some(stop_tx)); }
    let _slot = SlotGuard { runtime, id: id.into() };
    let emit = |downloaded: u64, percent: f64, phase: &str, message: String| {
        let _ = app.emit(EVENT_MODEL_DOWNLOAD_PROGRESS, ModelDownloadProgressEvent { model_id: id.into(), file_name: initial_file.clone(), downloaded_bytes: downloaded, total_bytes, percent, phase: phase.into(), message });
    };
    emit(already, already as f64 / total_bytes.max(1) as f64 * 100.0, "downloading", format!("Starting download of {name}…"));
    let (app_p, name_p, throttle) = (app.clone(), name.to_string(), Arc::new(Mutex::new((Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now), -1.0_f64, usize::MAX))));
    let (cancel, reuse_roots) = (Arc::new(AtomicBool::new(false)), cloak_core::local_weight_search_roots(&models_dir));
    let download = cloak_core::download_files_verified_with_cancel(&models_dir, id, files, DEFAULT_HUGGINGFACE_BASE_URL, &reuse_roots, cloak_core::PARALLEL_DOWNLOAD_THRESHOLD_BYTES, Some(Arc::clone(&cancel)), move |p| {
        if p.reused { session_log::note("model", format!("used {} already on this PC", p.file_path)); }
        let pct = ((p.overall_bytes_downloaded as f64) / (p.overall_total_bytes.max(1) as f64) * 100.0).clamp(0.0, 99.9);
        if throttle.lock().is_ok_and(|mut st| { let now = Instant::now(); if st.2 != p.file_index || (pct - st.1).abs() >= 1.0 || now.duration_since(st.0) >= Duration::from_millis(180) || p.file_bytes_downloaded >= p.file_total_bytes { *st = (now, pct, p.file_index); true } else { false } }) {
            let phase = if p.file_bytes_downloaded >= p.file_total_bytes { "verifying" } else { "downloading" };
            let message = if p.reused { format!("Found {} on this PC ({}/{})", p.file_path, p.file_index + 1, p.total_files) }
                else if phase == "verifying" { format!("Verifying SHA-256 for {} ({}/{})…", p.file_path, p.file_index + 1, p.total_files) }
                else { format!("Downloading {name_p} · file {}/{} ({})", p.file_index + 1, p.total_files, p.file_path) };
            let _ = app_p.emit(EVENT_MODEL_DOWNLOAD_PROGRESS, ModelDownloadProgressEvent { model_id: p.model_id, file_name: p.file_path, downloaded_bytes: p.overall_bytes_downloaded, total_bytes: p.overall_total_bytes, percent: pct, phase: phase.into(), message });
        }
    });
    tokio::pin!(download);
    match tokio::select! { r = &mut download => Ok(r), Ok(stop) = stop_rx => { cancel.store(true, Ordering::SeqCst); let _ = tokio::time::timeout(Duration::from_secs(2), &mut download).await; Err(stop) } } {
        Err(stop) => {
            if stop == DownloadStop::Cancel { let (dir, id_s) = (models_dir.clone(), id.to_string()); tokio::task::spawn_blocking(move || delete_model_files(&dir, &id_s)).await?.map_err(logged("model", AppError::Model))?; }
            let (phase, msg, kept, outcome) = match stop {
                DownloadStop::Pause => {
                    let k = on_disk();
                    ("paused", format!("Paused {name}"), k, cloak_core::DownloadOutcome::Paused(cloak_core::DownloadResumeToken { target_id: id.into(), retained_bytes: k }))
                }
                DownloadStop::Cancel => ("cancelled", format!("Cancelled {name}"), 0, cloak_core::DownloadOutcome::Cancelled),
            };
            emit(kept, kept as f64 / total_bytes.max(1) as f64 * 100.0, phase, msg);
            Ok(outcome)
        }
        Ok(Ok(receipt)) => { runtime.clear_model_stop(id); emit(total_bytes, 100.0, "complete", format!("SHA-256 verified · {name} ready to run locally")); Ok(cloak_core::DownloadOutcome::CompletedVerified(receipt)) }
        Ok(Err(err)) => { let msg = err.to_string(); emit(0, 0.0, "failed", msg.clone()); Err(AppError::Model(msg)) }
    }
}

#[tauri::command]
async fn delete_gguf_model(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<bool, AppError> {
    let trimmed = model_id.trim().to_string();
    let _ = runtime.stop_download(&trimmed, DownloadStop::Cancel);
    let deadline = Instant::now() + Duration::from_secs(5);
    while runtime.is_downloading(&trimmed) && Instant::now() < deadline { tokio::time::sleep(Duration::from_millis(50)).await; }
    if runtime.is_downloading(&trimmed) { return Err(AppError::Model("This model's download is still stopping. Wait a moment and try deleting again.".into())); }
    let rt = Arc::clone(&runtime);
    let deleted = tokio::task::spawn_blocking(move || rt.delete_gguf_model_internal(&trimmed)).await.map_err(|e| AppError::Model(format!("Delete model worker failed: {e}")))??;
    emit_snapshot(&app, &runtime);
    Ok(deleted)
}

#[tauri::command]
async fn show_gguf_model(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let spec = find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let dir = cloak_core::models::installed_model_dir(&default_models_dir(&runtime.data_dir), &spec);
    app.opener().reveal_item_in_dir(&dir).map_err(|e| { session_log::note("model", format!("could not show {}: {e:?}", spec.display_name)); AppError::Model("Cloak couldn't open the model's folder. Try again.".into()) })
}

fn tm_val<T: serde::Serialize>(v: T) -> Result<Value, AppError> { serde_json::to_value(v).map_err(|e| AppError::Runtime(e.to_string())) }
fn taskmarket_snapshot_json(rt: &CloakRuntime, cfg: &CloakConfig, c: &cloak_core::TaskmarketController) -> Result<Value, AppError> {
    let mut v = tm_val(c.snapshot())?;
    let live = taskmarket_auth::observe_live_policy(rt, cfg)?;
    if let Some(o) = v.as_object_mut() {
        let (note, sandbox_summary, full_worker_sandbox) = {
            #[cfg(target_os = "linux")]
            {
                let caps = cloak_core::probe_linux_sandbox_capabilities();
                let full = caps.has_full_worker_sandbox();
                let detail = if full {
                    format!("Browsing, posting, review, and pure CSV/JSON/text file checks are available. Linux bubblewrap + Landlock worker sandbox ready ({}). Untrusted command checks remain disabled — never host shell.", caps.summary)
                } else {
                    format!("Browsing, posting, review, and pure CSV/JSON/text file checks are available. Untrusted command checks are disabled ({}) — never host shell.", caps.summary)
                };
                (detail, Some(caps.summary), full)
            }
            #[cfg(not(target_os = "linux"))]
            {
                ("Browsing, posting, review, and pure CSV/JSON/text file checks are available. Untrusted command checks are disabled unless packaged sandbox verification passes — never host shell.".to_string(), None::<String>, false)
            }
        };
        o.insert("platformIsolation".into(), json!({
            "platform": platform_io::platform_wire_name(),
            "available": ["browse", "post", "review", "pureFileChecks"],
            "untrustedCommandChecksEnabled": false,
            "fullWorkerSandbox": full_worker_sandbox,
            "sandboxSummary": sandbox_summary,
            "ownerAuthMode": taskmarket_auth::owner_auth_mode_wire(),
            "ownerAuthFailClosed": true,
            "note": note,
        }));
    }
    taskmarket_auth::attach_snapshot_bindings(&mut v, c, &live)?;
    Ok(v)
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", content = "params", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum TaskmarketHostCmd {
    Snapshot(serde::de::IgnoredAny), UpdateConfig(cloak_core::TaskmarketConfigPatch), UpdateGrant(cloak_core::DeviceGrantPatch),
    ApproveOp { op_id: Uuid, artifact_id: Option<String>, #[serde(default)] biometric_verified: bool },
    CloakBaseWallets(serde::de::IgnoredAny), ReuseCloakWallet { kind: String },
    BaseTransferTor { source_kind: Option<String>, gas_sponsor_kind: Option<String>, chain_id: Option<u64>, to: String, asset: String, amount_atomic: String },
    RelayBasePermitTor { source_kind: Option<String>, to: String, destination_asset: Option<String>, amount_micro_usd: u64 },
    WireAgentMcp { tool_id: String },
    BuildHarnessLaunchPlan { tool_id: String, tool_name: Option<String>, tool_path: Option<String>, workspace_path: PathBuf, prompt_seed: String, task_id: String, custom_template: Option<String> },
    AckNotifications { #[serde(default)] ids: Vec<String> },
    ResetCorruptSpendLedger { #[serde(default)] carry_forward_spent_today_micro_usd: u64 },
    RunLocalDisclosureReview { base_url: Option<String>, model_id: Option<String>, draft_text: String, user_rule: Option<String> },
    PollEvents { #[serde(default)] tracked_task_ids: Vec<String>, caller_auth: Option<cloak_core::CallerAuth> },
}

#[cfg(test)]
pub(crate) async fn run_taskmarket_action(rt: &CloakRuntime, action: &str, params: Value) -> Result<Value, AppError> {
    run_taskmarket_action_with_app(rt, None, action, params).await
}

pub(crate) async fn run_taskmarket_action_with_app(rt: &CloakRuntime, app: Option<&AppHandle>, action: &str, mut params: Value) -> Result<Value, AppError> {
    let action = taskmarket_auth::canonical_action_alias(action);
    let expected_binding = taskmarket_auth::extract_and_strip_binding(&mut params);
    if matches!(action, "recommend_model" | "recommend_models_batch") {
        let data_dir = rt.data_dir.clone();
        let action_owned = action.to_string();
        return tokio::task::spawn_blocking(move || {
            cloak_core::taskmarket::dispatch_stateless_taskmarket_action(&data_dir, &action_owned, params)
                .map_err(|e| match e {
                    cloak_core::taskmarket::TaskmarketDispatchError::InvalidParams(m) => AppError::InvalidInput(m),
                    cloak_core::taskmarket::TaskmarketDispatchError::Core(e) => AppError::from(e),
                })?
                .ok_or_else(|| AppError::InvalidInput(format!("unsupported taskmarket action ({action_owned})")))
        })
        .await
        .map_err(|e| AppError::Runtime(format!("taskmarket worker join error: {e}")))?;
    }
    let _tm_lock = rt.taskmarket_gate.lock().await;
    let data_dir = rt.data_dir.clone();
    let mut c = tokio::task::spawn_blocking(move || cloak_core::TaskmarketController::open(data_dir))
        .await
        .map_err(|e| AppError::Runtime(format!("taskmarket open join error: {e}")))??;
    let cfg = rt.door_state.config();
    let live_policy = taskmarket_auth::observe_live_policy(rt, &cfg)?;
    let (profile, tor_port, tor_unix) = (
        cfg.effective_security_profile(),
        rt.tor_manager.socks_addr().map(|a| a.port()),
        rt.tor_manager.status().unix_socks_path,
    );
    let effective_port = tor_port;
    let profile_changed = c.config.security_profile != profile;
    if profile_changed
        || c.config.tor_socks_port != effective_port
        || c.config.tor_socks_unix_path != tor_unix
    {
        c.config.security_profile = profile;
        c.config.tor_socks_port = effective_port;
        c.config.tor_socks_unix_path = tor_unix.clone();
        if profile_changed {
            c.invalidate_cache();
        }
        let _ = c.save_config();
    }
    if cloak_core::taskmarket::is_shared_taskmarket_action(action) {
        taskmarket_auth::authorize_shared_action(rt, app, &c, action, &params, &expected_binding, &live_policy).await?;
        let cancel_op_id = (action == "cancel_op").then(|| taskmarket_auth::parse_op_id(&params).ok()).flatten();
        let corpus = matches!(action, "stage_and_check_artifact" | "abstract_task" | "draft_task_request")
            .then(|| build_taskmarket_local_corpus(rt, &cfg))
            .unwrap_or_default();
        let ctx = cloak_core::taskmarket::TaskmarketDispatchCtx {
            include_raw_in_highlighted: false,
            require_export_output_path: false,
            allow_param_spend_policy: false,
            allow_param_private_corpus: false,
            default_spend_policy: Some(&cfg.spend_policy),
            default_caller_label: Some("desktop-owner"),
            fallback_private_corpus: &corpus,
        };
        if let Some(mut val) = cloak_core::taskmarket::dispatch_taskmarket_action(&mut c, &rt.data_dir, action, params, &ctx).await
            .map_err(|e| match e { cloak_core::taskmarket::TaskmarketDispatchError::InvalidParams(m) => AppError::InvalidInput(m), cloak_core::taskmarket::TaskmarketDispatchError::Core(e) => AppError::from(e) })?
        {
            if let Some(oid) = cancel_op_id { rt.taskmarket_attestations.invalidate(oid); }
            if matches!(action, "prepare_op" | "prepare_create_task_from_draft" | "execute_op" | "retry_op" | "cancel_op")
                && let Some(oid) = val.get("opId").and_then(Value::as_str).and_then(|s| Uuid::parse_str(s).ok())
                && let Some(op) = c.journal.get(oid)
            {
                let post_policy = taskmarket_auth::observe_live_policy(rt, &rt.door_state.config())?;
                taskmarket_auth::attach_op_binding(&mut val, &c, op, &post_policy)?;
            }
            return Ok(val);
        }
        return Err(AppError::InvalidInput(format!("unsupported taskmarket action ({action})")));
    }
    let cmd: TaskmarketHostCmd = serde_json::from_value(json!({ "action": action, "params": if params.is_null() { json!({}) } else { params } }))
        .map_err(|e| AppError::InvalidInput(format!("invalid taskmarket action/params ({action}): {e}")))?;
    match cmd {
        TaskmarketHostCmd::Snapshot(_) => taskmarket_snapshot_json(rt, &cfg, &c),
        TaskmarketHostCmd::UpdateConfig(mut p) => {
            if app.is_some() && p.require_biometric_on_financial_ops == Some(false) {
                return Err(AppError::Vault(format!(
                    "{} verification is always required for Taskmarket actions that spend funds \
                     or change agreements and cannot be turned off.",
                    taskmarket_auth::owner_auth_os_label()
                )));
            }
            p.security_profile = Some(profile); if p.tor_socks_port.is_none() { p.tor_socks_port = Some(effective_port); } p.tor_socks_unix_path = Some(tor_unix); c.update_config(p)?; taskmarket_snapshot_json(rt, &cfg, &c)
        }
        TaskmarketHostCmd::UpdateGrant(p) => { c.update_grant(p)?; taskmarket_snapshot_json(rt, &cfg, &c) }
        TaskmarketHostCmd::ApproveOp { op_id, artifact_id, biometric_verified } => {
            let op = c.journal.get(op_id).cloned().ok_or_else(|| AppError::NotFound(format!("Taskmarket op {op_id} not found")))?;
            let proposal_hash = taskmarket_auth::op_proposal_hash(&c, &op, artifact_id.as_deref(), &live_policy)?;
            taskmarket_auth::verify_expected_binding(&expected_binding, &proposal_hash, &live_policy, app.is_some())?;
            let verified = if let Some(app_ref) = app {
                let prompt = taskmarket_auth::build_op_prompt("Approve", &op, &proposal_hash, live_policy.policy_epoch);
                taskmarket_auth::verify_owner_and_recheck_epoch(rt, app_ref, &prompt, &live_policy).await?;
                true
            } else {
                biometric_verified
            };
            let approved = c.approve_op_with_biometric(op_id, artifact_id.as_deref(), verified)?;
            let post_hash = taskmarket_auth::op_proposal_hash(&c, &approved, None, &live_policy)?;
            if app.is_some() {
                rt.taskmarket_attestations.record(op_id, post_hash, &live_policy)?;
            }
            let mut out = tm_val(&approved)?;
            taskmarket_auth::attach_op_binding(&mut out, &c, &approved, &live_policy)?;
            Ok(out)
        }
        TaskmarketHostCmd::CloakBaseWallets(_) => {
            let mut items = Vec::new();
            let tor_ready = profile != SecurityProfile::LocalOnly && (effective_port.is_some() || tor_unix.as_deref().is_some_and(|s| !s.is_empty()));
            let mut candidates: Vec<(&str, &str, &str, String)> = Vec::new();
            if let Some(addr) = c.wallet_status().wallet_address { candidates.push(("taskmarket", "work", "Taskmarket Base Wallet", addr)); }
            {
                let g = lock_state(&rt.credentials)?;
                for (id, label, kind) in [("venice", "Venice Base Wallet", WalletKind::Venice), ("surplus", "Surplus Base Wallet", WalletKind::Surplus), ("opengradient", "OpenGradient Base Wallet", WalletKind::OpenGradient)] {
                    if let Some(addr) = g.wallet_address_for_kind(kind) { candidates.push((id, "cloud", label, addr.to_string())); }
                }
            }
            for (id, group, label, addr) in candidates {
                let bal = if tor_ready { cloak_core::fetch_wallet_balance_with_unix(cloak_core::TASKMARKET_BASE_CHAIN_ID, &addr, profile, effective_port, tor_unix.as_deref(), true, None).await.ok() } else { None };
                items.push(json!({ "kind": id, "group": group, "label": label, "address": addr, "stableMicroUsd": bal.as_ref().map(|b| b.stable_micro_usd).unwrap_or(0), "nativeWei": bal.as_ref().map(|b| b.native_wei.clone()).unwrap_or_else(|| "0".into()), "balanceChecked": bal.is_some() && bal.as_ref().and_then(|b| b.rpc_error.as_ref()).is_none() }));
            }
            Ok(json!({ "wallets": items, "torReady": tor_ready, "policyEpoch": live_policy.policy_epoch }))
        }
        TaskmarketHostCmd::ReuseCloakWallet { kind } => {
            let payload = json!({ "kind": kind });
            let proposal_hash = taskmarket_auth::action_proposal_hash("reuse_cloak_wallet", &payload, &live_policy)?;
            taskmarket_auth::verify_expected_binding(&expected_binding, &proposal_hash, &live_policy, false)?;
            if let Some(app_ref) = app {
                let prompt = taskmarket_auth::build_action_prompt(&format!("Reuse Cloak {kind} wallet for Taskmarket"), &proposal_hash, live_policy.policy_epoch);
                taskmarket_auth::verify_owner_and_recheck_epoch(rt, app_ref, &prompt, &live_policy).await?;
            }
            let pk = load_cloud_wallet_key(rt, &kind, "unsupported Cloak wallet kind")?;
            tm_val(c.reuse_cloak_wallet(pk.to_string())?)
        }
        TaskmarketHostCmd::BaseTransferTor { source_kind, gas_sponsor_kind, chain_id, to, asset, amount_atomic } => {
            if gas_sponsor_kind.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                return Err(AppError::InvalidInput("Cross-wallet gas sponsorship is disabled to prevent linking Work, Cloud, and Private Funds addresses on-chain. Use the gasless Tor permit bridge or fund this wallet directly.".into()));
            }
            let eff_chain = chain_id.unwrap_or(cloak_core::TASKMARKET_BASE_CHAIN_ID);
            let payload = json!({ "sourceKind": source_kind, "chainId": eff_chain, "to": to, "asset": asset, "amountAtomic": amount_atomic });
            let proposal_hash = taskmarket_auth::action_proposal_hash("base_transfer_tor", &payload, &live_policy)?;
            taskmarket_auth::verify_expected_binding(&expected_binding, &proposal_hash, &live_policy, false)?;
            if let Some(app_ref) = app {
                let prompt = taskmarket_auth::build_action_prompt(&format!("Transfer Base {asset} over Tor to Private Funds staging"), &proposal_hash, live_policy.policy_epoch);
                taskmarket_auth::verify_owner_and_recheck_epoch(rt, app_ref, &prompt, &live_policy).await?;
            }
            let signer = load_taskmarket_or_cloud_signer(rt, &c, source_kind.as_deref())?;
            tm_val(cloak_core::send_base_transfer_over_tor_sponsored(&signer, None, eff_chain, &to, &asset, &amount_atomic, profile, effective_port, tor_unix.as_deref(), None).await?)
        }
        TaskmarketHostCmd::RelayBasePermitTor { source_kind, to, destination_asset, amount_micro_usd } => {
            let dest_asset = destination_asset.as_deref().unwrap_or("ETH");
            let payload = json!({ "sourceKind": source_kind, "to": to, "destinationAsset": dest_asset, "amountMicroUsd": amount_micro_usd });
            let proposal_hash = taskmarket_auth::action_proposal_hash("relay_base_permit_tor", &payload, &live_policy)?;
            taskmarket_auth::verify_expected_binding(&expected_binding, &proposal_hash, &live_policy, false)?;
            if let Some(app_ref) = app {
                let prompt = taskmarket_auth::build_action_prompt(&format!("Bridge {} Base USDC over Tor to Private Funds staging", format_micro_usd(amount_micro_usd)), &proposal_hash, live_policy.policy_epoch);
                taskmarket_auth::verify_owner_and_recheck_epoch(rt, app_ref, &prompt, &live_policy).await?;
            }
            let signer = load_taskmarket_or_cloud_signer(rt, &c, source_kind.as_deref())?;
            tm_val(cloak_core::relay_base_usdc_permit_over_tor(&signer, &to, dest_asset, amount_micro_usd, profile, effective_port, tor_unix.as_deref(), None).await?)
        }
        TaskmarketHostCmd::WireAgentMcp { tool_id } => {
            let tid = tool_id.trim(); let mcp_url = format!("http://127.0.0.1:{}/v1/context/mcp", rt.door_port());
            let spec_name = LocalToolDetector::spec_by_id(tid).map(|s| s.name).unwrap_or(tid);
            let existing_key = if tid == "hermes" { cloak_core::wired_hermes_api_key(&rt.home_dir) } else { AgentAutoWirer::wired_api_key(tid, &rt.home_dir) };
            let api_key = match existing_key.filter(|k| !k.is_empty()) {
                Some(k) => k,
                None => {
                    let key = generate_app_api_key(); let rec = ConnectedAppRecord::new(format!("{spec_name} · Taskmarket MCP"), &key);
                    let mut g = lock_state(&rt.persisted_apps)?; let mut next = g.clone(); next.push(rec.clone()); rt.save_apps_snapshot(&next)?; *g = next; drop(g);
                    rt.door_state.insert_app_record(rec); rt.door_nudge.notify_one(); rt.emit_apps_changed(); key
                }
            };
            let out = if tid == "hermes" {
                cloak_core::wire_hermes_context_mcp(None, &mcp_url, &api_key, &rt.home_dir, Some(rt.backups_dir().as_path())).map_err(logged("apps", AppError::AgentWire))?
            } else {
                AgentAutoWirer::wire_context_mcp(tid, spec_name, &mcp_url, &api_key, &rt.home_dir, Some(&rt.backups_dir())).map_err(logged("apps", AppError::AgentWire))?
            };
            Ok(json!({ "toolId": out.tool_id, "toolName": out.tool_name, "configPath": out.config_path, "summary": out.summary, "mcpUrl": mcp_url }))
        }
        TaskmarketHostCmd::BuildHarnessLaunchPlan { tool_id, tool_name, tool_path, workspace_path, prompt_seed, task_id, custom_template } => {
            let spec_name = tool_name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| LocalToolDetector::spec_by_id(&tool_id).map(|s| s.name.to_string()).unwrap_or_else(|| tool_id.clone()));
            let tool = DetectedCodingTool { id: tool_id, name: spec_name, path: tool_path.unwrap_or_default(), wired: false, wsl: false };
            tm_val(cloak_core::build_harness_launch_plan(&tool, &workspace_path, &prompt_seed, &task_id, rt.door_port(), custom_template.as_deref()))
        }
        TaskmarketHostCmd::AckNotifications { ids } => Ok(json!({ "cleared": c.acknowledge_notifications(&ids)?, "snapshot": taskmarket_snapshot_json(rt, &cfg, &c)? })),
        TaskmarketHostCmd::ResetCorruptSpendLedger { carry_forward_spent_today_micro_usd } => { c.acknowledge_and_reset_corrupt_spend_ledger(carry_forward_spent_today_micro_usd)?; taskmarket_snapshot_json(rt, &cfg, &c) }
        TaskmarketHostCmd::RunLocalDisclosureReview { base_url, model_id, draft_text, user_rule } => {
            let llama = rt.managed_llama.status();
            let eff_url = base_url.filter(|s| !s.trim().is_empty()).or(llama.base_url).or_else(|| cfg.local_server_url.clone()).ok_or_else(|| AppError::Runtime("No local model server is running on 127.0.0.1. Start a local model first to run $0 local disclosure review.".into()))?;
            let eff_model = model_id.filter(|s| !s.trim().is_empty()).or(llama.model_id).or_else(|| (!cfg.default_model.trim().is_empty()).then(|| cfg.default_model.clone())).unwrap_or_else(|| "local-model".into());
            let eff_rule = user_rule.filter(|s| !s.trim().is_empty()).or_else(|| c.config.disclosure_review_rule.clone()).ok_or_else(|| AppError::InvalidInput("Set a plain-English Disclosure Review Rule in Wallet & Settings first.".into()))?;
            tm_val(cloak_core::run_local_disclosure_review(&eff_url, &eff_model, &draft_text, &eff_rule).await?)
        }
        TaskmarketHostCmd::PollEvents { tracked_task_ids, caller_auth } => {
            let adp = c.build_adapter(0)?;
            Ok(json!({ "added": c.poll_events(adp.as_ref(), &tracked_task_ids, caller_auth.as_ref()).await?, "snapshot": taskmarket_snapshot_json(rt, &cfg, &c)? }))
        }
    }
}

async fn start_managed_llama_internal(runtime: &Arc<CloakRuntime>, model_id: &str, load_vision_mmproj: bool) -> Result<(cloak_door::ManagedLlamaStatus, String), AppError> {
    runtime.workspace_runs.invalidate();
    runtime.set_model_stop(None);
    let (trimmed_id, models_dir) = (model_id.trim(), default_models_dir(&runtime.data_dir));
    let user_ov = runtime.user_model_overrides_internal().overrides.into_iter().find(|o| o.id == trimmed_id);
    let (resolved_id, display_name, weights_path, mmproj_path, lora_path, spec_ctx, est_bytes, drafter_path, drafter_spec_type, engram_ssd) =
        if let Ok(spec) = find_curated_model(trimmed_id, None) {
            if !spec.is_gguf {
                return Err(AppError::Model(format!(
                    "{} uses {} weights and cannot run inside Cloak's built-in llama.cpp engine. \
                     Serve it via vLLM or SGLang on an NVIDIA Blackwell GPU (/v1/systemone) \
                     and Cloak will detect it under Local Servers.",
                    spec.display_name, spec.engine
                )));
            }
            let inspected = inspect_model_on_disk(&models_dir, spec.clone());
            let wp = match (inspected.installed, inspected.weights_path) {
                (true, Some(p)) => p,
                _ => { runtime.set_model_stop(Some(ModelStopDto::missing(&spec.id, &spec.display_name))); return Err(AppError::Model(format!("Download {} to start it.", spec.display_name))); }
            };
            let adapter = inspected.unfiltered.filter(|_| runtime.door_state.config().unfiltered_local);
            if adapter.as_ref().is_some_and(|a| !a.installed) { return Err(AppError::Model(format!("Download the Unfiltered adapter to start {}, or turn Unfiltered off.", spec.display_name))); }
            let (vd, vs) = (models_dir.clone(), spec.clone());
            let lora = tokio::task::spawn_blocking(move || cloak_core::models::verify_installed_model(&vd, &vs).map(|()| adapter.map(|a| verify_adapter(&vd, &a.spec)).transpose())).await?
                .inspect_err(|err| if matches!(err, ModelError::ModifiedModel(_)) { runtime.set_model_stop(Some(ModelStopDto::changed(&spec.id, &spec.display_name))); })
                .and_then(|a| a).map_err(logged("model", AppError::Model))?;
            let (dp, dst) = spec.drafters.first().and_then(|d| { let p = cloak_core::models::installed_model_dir(&models_dir, &spec).join(&d.path); p.is_file().then(|| (p, d.spec_type.clone())) }).map_or((None, None), |(p, t)| (Some(p), t));
            let engram = spec.requires_engram_ssd_streaming();
            (spec.id, spec.display_name, wp, inspected.mmproj_path, lora, spec.context_tokens, (spec.memory_gib.max(1.0) * 1_073_741_824.0) as u64, dp, dst, engram)
        } else if let Some(ov) = user_ov.as_ref() && let Some(custom_path) = ov.gguf_path.clone() {
            if !custom_path.is_file() { return Err(AppError::Model(format!("Custom model file not found at {}.", custom_path.display()))); }
            let file_bytes = fs::metadata(&custom_path).map(|m| m.len()).unwrap_or(2 << 30);
            (ov.id.clone(), ov.display_name.clone().unwrap_or_else(|| ov.id.clone()), custom_path, None, None, ov.ctx_size.unwrap_or(8_192), file_bytes.max(1 << 30), None, None, false)
        } else { return Err(AppError::Model(format!("Unknown local model '{trimmed_id}'."))); };
    let worker = pins::checked(pins::WORKER, locate_llama_server()).await.map_err(|(r, d)| { session_log::note("model", d); AppError::Model(r.to_string()) })?;
    let mut cfg = ManagedLlamaConfig::new(&resolved_id, &display_name, weights_path.clone());
    cfg.engram_ssd_streaming = engram_ssd;
    if engram_ssd { cfg.startup_timeout = Duration::from_secs(180); }
    cfg.binary_override = Some(maybe_wrap_llama_with_bwrap(&worker, &models_dir, &weights_path));
    cfg.mmproj_path = load_vision_mmproj.then_some(mmproj_path).flatten();
    cfg.lora_path = lora_path;
    let ram_gib = detect_system_memory_gib().unwrap_or(16);
    cfg.parallel_slots = if ram_gib >= 24 { 4 } else if ram_gib >= 16 { 2 } else { 1 };
    cfg.kv_unified = true;
    cfg.fit_target_mib = Some(if ram_gib >= 24 { 2048 } else { 1024 });
    let kv_type = user_ov.as_ref().and_then(|o| o.cache_type_k.clone()).unwrap_or_else(|| "q8_0".into());
    cfg.kv_cache_type = Some(kv_type.clone());
    let budget = runtime.memory_governor.snapshot().memory_budget_bytes.unwrap_or_else(|| ram_gib.saturating_mul(1_073_741_824) * 7 / 10);
    let (gguf_meta, max_ctx) = (parse_gguf_header_path(&weights_path).ok(), if ram_gib <= 16 { 8_192 } else { 32_768 });
    cfg.ctx_size = if let Some(c) = user_ov.as_ref().and_then(|o| o.ctx_size) { c.clamp(512, 131_072) }
        else if let Some(m) = gguf_meta.as_ref() { autofit_context_tokens(m, budget.saturating_sub(est_bytes).max(512 << 20), &kv_type, cfg.parallel_slots).min(max_ctx) }
        else { spec_ctx.clamp(4_096, max_ctx) };
    if let Some(m) = gguf_meta.as_ref() { cfg.tensor_override = moe_offload_override_arg(m, budget, est_bytes, user_ov.as_ref().and_then(|o| o.moe_resident_ratio)); }
    if let Some(draft) = user_ov.as_ref().and_then(|o| o.spec_draft_model.clone()).filter(|p| p.is_file()) { cfg.draft_model_path = Some(draft); cfg.draft_max = Some(8); }
    else if let Some(dp) = drafter_path { cfg.draft_model_path = Some(dp); cfg.draft_max = Some(8); cfg.spec_type = drafter_spec_type; }
    cfg.sleep_idle = runtime.door_state.config().free_memory.after();
    let (_heavy_guard, plan) = match HeavyLeaseGuard::try_acquire(Arc::clone(&runtime.memory_governor), cloak_core::HeavyModelKind::LocalChat, &resolved_id, est_bytes) {
        LeaseOutcome::Admitted(guard, plan) => (guard, plan),
        LeaseOutcome::Denied { reason } | LeaseOutcome::Unavailable(reason) => return Err(AppError::Model(reason)),
    };
    let clear_if_unstarted = || {
        let st = runtime.managed_llama.status();
        if !st.running || st.model_id.as_deref() != Some(resolved_id.as_str()) {
            runtime
                .memory_governor
                .clear_heavy_model(cloak_core::HeavyModelKind::LocalChat, &resolved_id);
        }
    };
    if let Err(err) = runtime.apply_eviction_plan(&plan.evict_model_reservations, &plan.evict_auxiliary_reservations) {
        clear_if_unstarted();
        return Err(AppError::Model(err));
    }
    let _vision_guard = if cfg.mmproj_path.is_some() {
        match AuxiliaryLeaseGuard::try_acquire(Arc::clone(&runtime.memory_governor), cloak_core::AuxiliaryRuntimeKind::VisionProjector, 512 << 20, cloak_core::LeasePriority::ForegroundUser) {
            LeaseOutcome::Admitted(guard, aux_plan) => {
                if let Err(err) = runtime.apply_eviction_plan(&aux_plan.evict_model_reservations, &aux_plan.evict_auxiliary_reservations) {
                    clear_if_unstarted();
                    return Err(AppError::Model(err));
                }
                Some(guard)
            }
            LeaseOutcome::Denied { reason } | LeaseOutcome::Unavailable(reason) => {
                clear_if_unstarted();
                return Err(AppError::Model(reason));
            }
        }
    } else { None };
    let status = runtime.managed_llama.start(cfg).await.map_err(|e| {
        runtime
            .memory_governor
            .clear_heavy_model(cloak_core::HeavyModelKind::LocalChat, &resolved_id);
        let _ = runtime.point_local_upstream();
        session_log::note("model", format!("could not start {display_name}: {e:?}"));
        AppError::Model(e.to_string())
    })?;
    let _ = runtime.point_local_upstream();
    session_log::note("model", format!("started {display_name}{}", if load_vision_mmproj { " (vision mmproj)" } else { "" }));
    Ok((status, display_name))
}

#[tauri::command]
async fn start_managed_llama(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<ManagedLlamaStatusDto, AppError> {
    let (status, display_name) = start_managed_llama_internal(&runtime, &model_id, false).await?;
    let snap = runtime.set_local_server_internal(None, Some(display_name))?;
    sync_tray_and_emit(&app, &snap);
    Ok(runtime.managed_llama_status_dto(status))
}
#[tauri::command]
async fn stop_managed_llama(runtime: State<'_, Arc<CloakRuntime>>) -> Result<ManagedLlamaStatusDto, AppError> {
    runtime.workspace_runs.invalidate();
    let rt = Arc::clone(&runtime);
    let status = tokio::task::spawn_blocking(move || rt.managed_llama.stop()).await?;
    if !status.running {
        runtime.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat));
    }
    session_log::note("model", "stopped");
    runtime.point_local_upstream()?;
    Ok(runtime.managed_llama_status_dto(status))
}

tauri_async_cmd!(start_tor_daemon(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::Tor, true).await);
tauri_async_cmd!(stop_tor_daemon(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::Tor, false).await);
tauri_async_cmd!(start_zkapi_vm(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::SealedVm, true).await);
tauri_async_cmd!(stop_zkapi_vm(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::SealedVm, false).await);

async fn run_tor(app: &AppHandle, runtime: &Arc<CloakRuntime>, start: bool) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(runtime);
    let status = tokio::task::spawn_blocking(move || if start { rt.start_tor_daemon_internal() } else { Ok(rt.stop_tor_daemon_internal()) }).await?;
    session_log::note("tor", match (&status, start) { (Ok(_), true) => "started".into(), (Ok(_), false) => "stopped".into(), (Err(e), _) => format!("could not start: {e}") });
    emit_snapshot(app, runtime);
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    status
}
async fn run_vm(app: &AppHandle, runtime: &Arc<CloakRuntime>, start: bool) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(runtime);
    let status = tokio::task::spawn_blocking(move || {
        if start { return rt.start_zkapi_vm_internal(); }
        let s = rt.stop_zkapi_vm_internal();
        if s.vm_state == "stopped" || s.vm_state == "unavailable" || s.vm_stop.is_some() { Ok(s) } else { Err(AppError::Runtime(s.vm_summary)) }
    }).await?;
    session_log::note("vm", match (&status, start) { (Ok(_), true) => "started the Sealed VM".into(), (Ok(_), false) => "stopped the Sealed VM".into(), (Err(e), true) => format!("could not start the Sealed VM: {e}"), (Err(_), false) => "could not stop the Sealed VM".into() });
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    status
}

fn present_tripwire_hud(app: &AppHandle, runtime: &CloakRuntime, prompt: TripwirePromptEvent) -> Result<(), AppError> {
    *lock_state(&runtime.active_tripwire)? = Some(prompt.clone());
    let (window, _) = ensure_utility_window(app, "tripwire").ok_or(AppError::Window)?;
    position_hud_window(&window, 170.0);
    configure_tripwire_non_activating(&window);
    emit_when_ready(app, "tripwire", EVENT_TRIPWIRE_PROMPT, prompt.clone());
    window.show()?;
    #[cfg(target_os = "linux")] if is_wayland_session() { notify_linux_tripwire(&prompt); }
    Ok(())
}

tauri_async_cmd!(toggle_quick_bar(app: AppHandle) -> Result<(), AppError> => toggle_quickbar_window(&app));
tauri_async_cmd!(toggle_command_wheel(app: AppHandle) -> Result<(), AppError> => toggle_command_wheel_window(&app, false));
tauri_async_cmd!(open_chat_with_draft(app: AppHandle, text: String) -> Result<(), AppError> => { show_main_window(&app); emit_when_ready(&app, "main", EVENT_CHAT_COMPOSE, text); Ok(()) });
tauri_async_cmd!(open_main_window(app: AppHandle, screen: String) -> Result<(), AppError> => match screen.as_str() {
    "chat" | "local" | "local-models" | "library" | "websites" | "voice" | "inbox" | "profile" | "projects" | "offline"
    | "cloud" | "zkapi" | "apps" | "agentHome" | "activity" | "permissions" | "secrets-broker" | "memory"
    | "privateFunds" | "shieldedWallet" | "local-work" | "darkbloom" | "taskmarket" | "yukon"
    | "arkhai" | "antseed" | "malibu" | "pearl" | "regents" | "regents:gallery" | "regents:today"
    | "regents:keyfleet" | "regents:patchbay" | "regents:siwa" | "regents:autolaunch"
    | "regents:techtree" | "regents:chainagent" | "regents:defend" | "regents:protocol"
    | "regents:mobile"
    | "general" | "settings" | "status" | "advanced" | "feedback" | "trust-proofs" | "tour" | "updates" => { open_screen(&app, &screen); Ok(()) }
    other => Err(AppError::InvalidInput(format!("No screen named {other}."))),
});
tauri_async_cmd!(open_new_chat(app: AppHandle, route: DoorRoute) -> Result<(), AppError> => { show_main_window(&app); emit_when_ready(&app, "main", EVENT_CHAT_NEW, route); Ok(()) });
tauri_rt_cmd!(get_active_tripwire_prompt() -> Option<TripwirePromptEvent>, |rt| Ok(lock_state(&rt.active_tripwire)?.clone()));

#[tauri::command]
async fn window_ready(label: String, app: AppHandle, ready: State<'_, WindowReadyState>) -> Result<(), AppError> {
    let trimmed = label.trim();
    for (event, payload) in ready.mark_ready_and_drain(trimmed) { let _ = app.emit_to(trimmed, &event, payload); }
    Ok(())
}

#[tauri::command]
async fn hide_utility_window(label: String, app: AppHandle) -> Result<(), AppError> {
    let known: &'static str = match label.trim() {
        "quickbar" => "quickbar", "traypanel" => "traypanel", "tripwire" => "tripwire",
        "permission" => "permission", "commandwheel" => "commandwheel",
        other => return Err(AppError::InvalidInput(format!("Unknown utility window '{other}'."))),
    };
    hide_and_hibernate(&app, known, None);
    Ok(())
}

#[tauri::command]
async fn preview_tripwire_hud(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let Ok(_tw_gate) = runtime.tripwire_gate.try_lock() else { return Ok(()); };
    if lock_state(&runtime.active_tripwire_reply)?.is_some() { return Ok(()); }
    present_tripwire_hud(&app, &runtime, TripwirePromptEvent {
        id: Uuid::new_v4().to_string(), app_name: "Claude Code".into(), destination: "Direct Venice".into(),
        secret_kinds: vec!["OpenAI API Key".into(), "Env Secret".into()], can_reroute_local: true, timeout_seconds: 8,
    })
}

fn take_matching_tripwire(slot: &Mutex<Option<TripwirePromptEvent>>, prompt_id: &str) -> Result<(Option<TripwirePromptEvent>, bool), AppError> {
    let mut g = lock_state(slot)?;
    if g.as_ref().is_some_and(|p| prompt_id.is_empty() || p.id == prompt_id) { Ok((g.take(), false)) } else { Ok((None, g.is_some())) }
}
fn record_tripwire_activity(rt: &CloakRuntime, prompt: TripwirePromptEvent, decision: TripwireDecision, preview: &str) {
    let secrets = if prompt.secret_kinds.len() == 1 { "1 secret".into() } else { format!("{} secrets", prompt.secret_kinds.len()) };
    let (status, route, summary) = match decision {
        TripwireDecision::Block => ("blocked", DoorRoute::Venice, format!("Blocked {secrets} from {} before sending", prompt.app_name)),
        TripwireDecision::ScrubAndSend => ("scrubbed", DoorRoute::Venice, format!("Scrubbed {secrets} and forwarded {} safely", prompt.app_name)),
        TripwireDecision::RerouteLocal => ("allowed", DoorRoute::Local, format!("Rerouted {} to this PC", prompt.app_name)),
    };
    let model = if route == DoorRoute::Local { rt.door_state.config().default_model } else { "qwen3-235b-a22b".into() };
    rt.record_ui_activity(ActivityEntryDto {
        id: Uuid::new_v4().to_string(), timestamp: Utc::now().to_rfc3339(), app_name: prompt.app_name, route, model,
        status: status.into(), secrets_blocked: prompt.secret_kinds.len() as u32, entities_masked: 0, secret_kinds: prompt.secret_kinds,
        cost_micro_usd: 0, summary, destination_host: route.destination_host().into(), privacy_mode: "Secret alert".into(),
        signature_status: None, redacted_wire_preview: preview.into(),
        prompt_tokens: None, completion_tokens: None, cached_prompt_tokens: None, cache_write_tokens: None,
    });
}
tauri_emit_cmd!(resolve_tripwire_decision(prompt_id: String, decision: TripwireDecision) -> (), |app, rt| {
    let delivered_live = {
        let mut slot = lock_state(&rt.active_tripwire_reply)?;
        if slot.as_ref().is_some_and(|(id, _)| prompt_id.is_empty() || id == &prompt_id) {
            slot.take().is_some_and(|(_, tx)| tx.send(decision).is_ok())
        } else { false }
    };
    let (active, has_newer) = take_matching_tripwire(&rt.active_tripwire, &prompt_id)?;
    if !delivered_live && let Some(prompt) = active { record_tripwire_activity(rt, prompt, decision, "Your choice was recorded. Secrets are never saved."); }
    if !has_newer { hide_and_hibernate(&app, "tripwire", None); }
    Ok(())
});

pub(crate) async fn stop_all_wallet_sessions(app: &AppHandle) {
    if let Some(w) = app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() { w.stop_session().await; }
    if let Some(z) = app.try_state::<Arc<zcash_wallet::ZcashWalletManager>>() { z.stop_session().await; }
}
pub(crate) fn stop_all_wallet_sessions_blocking(app: &AppHandle) {
    if let Some(w) = app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() { w.stop_session_blocking(); }
    if let Some(z) = app.try_state::<Arc<zcash_wallet::ZcashWalletManager>>() { z.stop_session_blocking(); }
}
fn load_cloud_wallet_key(rt: &CloakRuntime, raw_kind: &str, err_prefix: &str) -> Result<Zeroizing<String>, AppError> {
    let wk = match raw_kind.trim().to_ascii_lowercase().as_str() {
        "venice" => WalletKind::Venice, "surplus" => WalletKind::Surplus, "opengradient" => WalletKind::OpenGradient,
        other => return Err(AppError::InvalidInput(format!("{err_prefix} '{other}'"))),
    };
    Ok(Zeroizing::new(lock_state(&rt.credentials)?.wallet_private_key_for_kind(wk).map(str::to_string).ok_or_else(|| AppError::NotFound(format!("No {} found in vault.", wk.title())))?))
}
fn load_taskmarket_or_cloud_signer(rt: &CloakRuntime, c: &cloak_core::TaskmarketController, source_kind: Option<&str>) -> Result<cloak_core::EvmSecp256k1Signer, AppError> {
    match source_kind.unwrap_or("taskmarket").trim().to_ascii_lowercase().as_str() {
        "taskmarket" | "" => c.load_vault_signer()?.ok_or_else(|| AppError::NotFound("No Taskmarket wallet sealed in vault.".into())),
        other => Ok(cloak_core::EvmSecp256k1Signer::from_private_key_hex(load_cloud_wallet_key(rt, other, "unsupported sourceKind")?.to_string())?),
    }
}

#[tauri::command]
async fn prepare_for_update(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    app.state::<websites::ActiveImport>().cancel_all();
    if let Some(o) = app.try_state::<offline_data::OfflineData>() { o.cancel_all(); }
    stop_all_wallet_sessions(&app).await;
    runtime.invalidate_sender_client().await;
    let rt = Arc::clone(&runtime);
    let _ = tokio::task::spawn_blocking(move || rt.shutdown_subprocesses()).await;
    if let Some(control) = app.try_state::<Arc<Control>>() { control.mark_stopped_for_update().await; }
    else { emit_snapshot(&app, &runtime); let _ = app.emit(EVENT_TOR_CHANGED, ()); }
    Ok(())
}

// Linux Desktop Helpers (Wayland/NVIDIA WebKitGTK guard, Autostart, Quick Bar IPC)
pub fn should_disable_webkit_dmabuf(has_nvidia: bool, is_wayland: bool, existing_env: Option<&str>) -> bool { has_nvidia && is_wayland && existing_env.is_none_or(|v| v.trim().is_empty()) }
pub fn detect_wayland_from_env(session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    session_type.is_some_and(|s| s.trim().eq_ignore_ascii_case("wayland")) || wayland_display.is_some_and(|d| !d.trim().is_empty())
}
pub fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")] { detect_wayland_from_env(std::env::var("XDG_SESSION_TYPE").ok().as_deref(), std::env::var("WAYLAND_DISPLAY").ok().as_deref()) }
    #[cfg(not(target_os = "linux"))] { false }
}
#[cfg(target_os = "linux")]
pub fn configure_linux_graphics_env() {
    if should_disable_webkit_dmabuf(Path::new("/dev/nvidiactl").exists(), is_wayland_session(), std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok().as_deref()) {
        // SAFETY: Called once in single-threaded `main()` before GTK/WebKit or Tokio start.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1"); }
    }
}
fn shortcut_refusal_message(text: &str, saved: Option<&str>, kept_active: bool) -> String {
    if is_wayland_session() { return format!("Wayland didn't accept global shortcut {text}. Bind `cloak quickbar` in your desktop shortcut settings instead."); }
    let os = if cfg!(windows) { "Windows" } else if cfg!(target_os = "macos") { "macOS" } else { "Linux" };
    match (saved, kept_active) {
        (Some(kept), true) => format!("{os} didn't accept {text}. {kept} is still the shortcut."),
        (Some(kept), false) if kept != text => format!("{os} didn't accept {text} or {kept}. Choose another."),
        _ => format!("{os} didn't accept {text}. Choose another."),
    }
}
pub fn linux_autostart_desktop_path(xdg_config_home: Option<&Path>, home: &Path) -> PathBuf {
    xdg_config_home.filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| home.join(".config")).join("autostart").join("sh.regents.cloak.desktop")
}
pub fn render_linux_autostart_desktop_entry(exec_path: &Path) -> String {
    let escaped = exec_path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    format!("[Desktop Entry]\nType=Application\nVersion=1.0\nName=Regents Cloak\nComment=Private local and cloud AI firewall\nExec=\"{escaped}\" {}\nIcon=sh.regents.cloak\nTerminal=false\nCategories=Development;Security;Utility;\nX-GNOME-Autostart-enabled=true\nStartupNotify=false\n", login_item::BACKGROUND_FLAG)
}
pub fn set_linux_autostart_in(xdg_config_home: Option<&Path>, home: &Path, exec_path: &Path, enabled: bool) -> Result<bool, AppError> {
    let path = linux_autostart_desktop_path(xdg_config_home, home);
    if enabled {
        storage::write_owner_only_atomically(&path, render_linux_autostart_desktop_entry(exec_path).as_bytes()).map_err(|e| AppError::Runtime(format!("Failed writing autostart entry: {e}")))?;
        Ok(true)
    } else {
        if path.exists() { fs::remove_file(&path).map_err(|e| AppError::Runtime(format!("Failed removing autostart entry: {e}")))?; }
        Ok(false)
    }
}
#[cfg(target_os = "linux")]
fn notify_linux_tripwire(prompt: &TripwirePromptEvent) {
    let kinds = if prompt.secret_kinds.is_empty() { "Sensitive credential".into() } else { prompt.secret_kinds.join(", ") };
    let (summary, body) = (format!("Cloak Private Data Mask — {}", prompt.app_name), format!("Paused outbound request to {} ({kinds}). Open Cloak to block, scrub, or reroute locally.", prompt.destination));
    if let Ok(mut child) = std::process::Command::new("notify-send").args(["--app-name=Regents Cloak", "--urgency=critical", "--icon=security-high", "--", &summary, &body])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() { std::thread::spawn(move || { let _ = child.wait(); }); }
}
#[cfg(unix)] const QUICKBAR_MAX_LINE_BYTES: usize = 4096;
#[cfg(unix)] const QUICKBAR_IO_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
fn verify_unix_peer_same_uid(stream: &std::os::unix::net::UnixStream) -> bool {
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "linux")]
    unsafe { let (mut cred, mut len): (libc::ucred, _) = (std::mem::zeroed(), std::mem::size_of::<libc::ucred>() as libc::socklen_t); libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &raw mut len) == 0 && cred.uid == libc::geteuid() }
    #[cfg(target_os = "macos")]
    unsafe { let (mut euid, mut egid): (libc::uid_t, libc::gid_t) = (0, 0); libc::getpeereid(fd, &raw mut euid, &raw mut egid) == 0 && euid == libc::geteuid() }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    { let _ = fd; false }
}
#[cfg(unix)]
fn read_quickbar_command(stream: &mut std::os::unix::net::UnixStream) -> Option<String> {
    use std::io::{BufRead, BufReader, Read};
    if !verify_unix_peer_same_uid(stream) { return None; }
    let _ = stream.set_read_timeout(Some(QUICKBAR_IO_TIMEOUT)); let _ = stream.set_write_timeout(Some(QUICKBAR_IO_TIMEOUT));
    let mut buf = Vec::new();
    BufReader::new(stream).take((QUICKBAR_MAX_LINE_BYTES + 1) as u64).read_until(b'\n', &mut buf).ok()?;
    (buf.len() <= QUICKBAR_MAX_LINE_BYTES).then(|| String::from_utf8(buf).ok().map(|s| s.trim().to_string())).flatten()
}
#[cfg(unix)]
fn bind_owner_only_unix_socket(sock_path: &Path) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::net::{UnixListener, UnixStream};
    if fs::symlink_metadata(sock_path).is_ok() {
        if UnixStream::connect(sock_path).is_ok() { return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "quickbar socket already active")); }
        let _ = fs::remove_file(sock_path);
    }
    let tmp_path = sock_path.with_extension(format!("sock.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp_path);
    let listener = UnixListener::bind(&tmp_path)?;
    if let Err(e) = storage::set_owner_only_file_permissions(&tmp_path).map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string())).and_then(|()| fs::rename(&tmp_path, sock_path)) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(listener)
}
#[cfg(unix)]
fn spawn_quickbar_unix_listener(app: AppHandle) {
    use std::io::Write;
    std::thread::spawn(move || {
        let rt_dir = storage::default_runtime_dir();
        if storage::make_owner_only_dir(&rt_dir).is_err() { return; }
        let Ok(listener) = bind_owner_only_unix_socket(&rt_dir.join("quickbar.sock")) else { return; };
        for mut stream in listener.incoming().flatten() {
            if let Some(cmd) = read_quickbar_command(&mut stream) {
                match cmd.as_str() { "toggle-wheel" => { let _ = toggle_command_wheel_window(&app, false); } "toggle-quickbar" | "" => { let _ = toggle_quickbar_window(&app); } _ => {} }
                let _ = stream.write_all(b"ok\n"); let _ = stream.flush();
            }
        }
    });
}

const SINGLE_SLOT_EVENTS: &[&str] = &[EVENT_TRIPWIRE_PROMPT, parity_070::EVENT_PERMISSION_PROMPT, EVENT_COMMAND_WHEEL_OPENED, EVENT_OPEN_SCREEN];
#[derive(Default)] struct WindowReadyInner { ready: HashSet<String>, queued: HashMap<String, Vec<(String, Value)>> }
#[derive(Default)] pub(crate) struct WindowReadyState(Mutex<WindowReadyInner>);
impl WindowReadyState {
    fn mark_ready_and_drain(&self, label: &str) -> Vec<(String, Value)> {
        let mut g = unpoison(&self.0);
        g.ready.insert(label.to_string());
        g.queued.remove(label).unwrap_or_default()
    }
    fn mark_destroyed(&self, label: &str) {
        let mut g = unpoison(&self.0);
        g.ready.remove(label);
        g.queued.remove(label);
    }
    fn clear_queued(&self, label: &str) { unpoison(&self.0).queued.remove(label); }
    fn enqueue_or_emit_now(&self, label: &str, event: &str, payload: Value) -> Option<Value> {
        let mut g = unpoison(&self.0);
        if g.ready.contains(label) { return Some(payload); }
        let q = g.queued.entry(label.to_string()).or_default();
        if SINGLE_SLOT_EVENTS.contains(&event) { q.retain(|(ev, _)| ev != event); }
        while q.len() >= MAX_QUEUED_WINDOW_EVENTS { q.remove(0); }
        q.push((event.to_string(), payload));
        None
    }
}
pub(crate) fn emit_when_ready<T: serde::Serialize>(app: &AppHandle, label: &str, event: &str, payload: T) {
    let Ok(val) = serde_json::to_value(&payload) else { return; };
    let emit_now = match app.try_state::<WindowReadyState>() {
        Some(st) => st.enqueue_or_emit_now(label, event, val),
        None => Some(val),
    };
    if let Some(v) = emit_now { let _ = app.emit_to(label, event, v); }
}

// Window, Tray & Platform Helpers (Lazy WebView Creation + 30s Hibernation)
#[derive(Default)] struct WindowHibernator(Mutex<HashMap<String, u64>>);
impl WindowHibernator {
    fn bump(&self, label: &str) -> u64 { self.0.lock().map(|mut m| { let e = m.entry(label.into()).or_insert(0); *e = e.wrapping_add(1); *e }).unwrap_or(0) }
    fn matches(&self, label: &str, token: u64) -> bool { self.0.lock().ok().and_then(|m| m.get(label).copied()) == Some(token) }
}
fn cancel_window_hibernation(app: &AppHandle, label: &str) { if let Some(h) = app.try_state::<WindowHibernator>() { h.bump(label); } }
pub(crate) fn schedule_window_hibernation(app: &AppHandle, label: &'static str) {
    let Some(hib) = app.try_state::<WindowHibernator>() else { return; };
    let (token, app_handle) = (hib.bump(label), app.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(cloak_core::DEFAULT_WEBVIEW_HIBERNATE_DELAY).await;
        if app_handle.try_state::<WindowHibernator>().is_some_and(|h| h.matches(label, token))
            && let Some(win) = app_handle.get_webview_window(label) && !win.is_visible().unwrap_or(false)
        {
            if let Some(r) = app_handle.try_state::<WindowReadyState>() { r.mark_destroyed(label); }
            let _ = win.destroy();
            memory::trim_process_memory();
        }
    });
}
fn ensure_main_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "main");
    if let Some(win) = app.get_webview_window("main") { let _ = win.set_min_size(Some(tauri::LogicalSize::new(860.0, 540.0))); return Some((win, false)); }
    if let Some(r) = app.try_state::<WindowReadyState>() { r.mark_destroyed("main"); }
    let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Regents Cloak").inner_size(1280.0, 720.0).min_inner_size(860.0, 540.0).resizable(true).center().decorations(true).visible(false).build().ok()?;
    apply_windows_mica(&win);
    Some((win, true))
}
fn ensure_utility_window(app: &AppHandle, label: &str) -> Option<(WebviewWindow, bool)> {
    let (title, (w, h), center, non_act, transp) = match label {
        "quickbar" => ("Cloak Quick Bar", (640.0, 420.0), true, false, false),
        "traypanel" => ("Cloak", (360.0, 560.0), false, false, false),
        "tripwire" => ("Cloak Private Data Mask", (440.0, 170.0), false, true, false),
        "permission" => ("Cloak Permission Request", (440.0, 290.0), false, true, false),
        "commandwheel" => ("Cloak Command Wheel", (504.0, 504.0), true, false, true),
        _ => return None,
    };
    cancel_window_hibernation(app, label);
    if let Some(win) = app.get_webview_window(label) { return Some((win, false)); }
    if let Some(r) = app.try_state::<WindowReadyState>() { r.mark_destroyed(label); }
    #[allow(unused_mut)]
    let mut b = WebviewWindowBuilder::new(app, label, WebviewUrl::App(format!("index.html?window={label}").into()))
        .title(title).inner_size(w, h).resizable(false).decorations(false).always_on_top(true).visible(false).skip_taskbar(true);
    if center { b = b.center(); }
    if non_act { b = b.focused(false); }
    if transp { b = b.shadow(false); #[cfg(not(target_os = "macos"))] { b = b.transparent(true); } }
    let win = b.build().ok()?;
    if non_act { configure_tripwire_non_activating(&win); }
    Some((win, true))
}
pub(crate) fn ensure_permission_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> { ensure_utility_window(app, "permission") }

#[derive(Default)] struct CommandWheelOpenedAt(Mutex<Option<(Instant, bool)>>);
#[derive(Default)] struct TrayPanelHidden(Mutex<Option<Instant>>);
camel_struct!(@ser struct CommandWheelOpenedPayload { hold_mode: bool });
fn command_wheel_shortcut() -> Option<Shortcut> { COMMAND_WHEEL_SHORTCUT.parse::<Shortcut>().ok() }

#[allow(clippy::too_many_arguments)]
fn clamped_wheel_origin(cursor_x: f64, cursor_y: f64, width: i32, height: i32, work_x: i32, work_y: i32, work_w: i32, work_h: i32, margin: i32) -> (i32, i32) {
    let (left, top) = (work_x + margin, work_y + margin);
    let (right, bottom) = ((work_x + work_w - width - margin).max(left), (work_y + work_h - height - margin).max(top));
    ((cursor_x.round() as i32 - width / 2).clamp(left, right), (cursor_y.round() as i32 - height / 2).clamp(top, bottom))
}
fn clamp_window_to_monitor(win: &WebviewWindow, pointer: PhysicalPosition<f64>, above_pointer: bool) -> bool {
    let (Ok(Some(mon)), Ok(size), Ok(scale)) = (win.monitor_from_point(pointer.x, pointer.y), win.outer_size(), win.scale_factor()) else { return false; };
    let phys = size.to_logical::<f64>(scale).to_physical::<i32>(mon.scale_factor());
    let (work, margin) = (mon.work_area(), (12.0 * mon.scale_factor()).round() as i32);
    let y_anchor = if above_pointer { pointer.y - (phys.height / 2 + margin) as f64 } else { pointer.y };
    let (x, y) = clamped_wheel_origin(pointer.x, y_anchor, phys.width, phys.height, work.position.x, work.position.y, work.size.width as i32, work.size.height as i32, margin);
    win.set_position(PhysicalPosition::new(x, y)).is_ok()
}

fn toggle_command_wheel_window(app: &AppHandle, hold_mode: bool) -> Result<(), AppError> {
    if let Some(win) = app.get_webview_window("commandwheel") && win.is_visible().unwrap_or(false) {
        hide_and_hibernate(app, "commandwheel", Some(EVENT_COMMAND_WHEEL_HIDDEN));
        return Ok(());
    }
    let (win, _) = ensure_utility_window(app, "commandwheel").ok_or(AppError::Window)?;
    if !app.cursor_position().is_ok_and(|c| clamp_window_to_monitor(&win, c, false)) { let _ = win.center(); }
    if let Ok(mut opened) = app.state::<CommandWheelOpenedAt>().0.lock() { *opened = Some((Instant::now(), hold_mode)); }
    win.show()?; let _ = win.set_focus();
    emit_when_ready(app, "commandwheel", EVENT_COMMAND_WHEEL_OPENED, CommandWheelOpenedPayload { hold_mode });
    Ok(())
}

#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
fn apply_memory_pressure(app: Option<&AppHandle>, rt: &CloakRuntime, level: cloak_core::MemoryPressureLevel) {
    if level == cloak_core::MemoryPressureLevel::Normal { return; }
    let (evicted_heavy, _) = rt.memory_governor.handle_memory_pressure_all(level);
    rt.rewording.stop();
    rt.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::Rewriter));
    let _ = rt.supertonic_voice.unload_if_idle(Duration::ZERO);
    let _ = rt.neural_pii.unload_if_idle(Duration::ZERO);
    if level == cloak_core::MemoryPressureLevel::Critical || evicted_heavy.contains(&cloak_core::HeavyModelKind::LocalChat) {
        let _ = rt.managed_llama.stop();
        rt.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat));
        let _ = rt.point_local_upstream();
    }
    if rt.hyperv_supervisor.reclaim_idle_memory().is_ok() { rt.vm_memory_reclaimed.store(true, Ordering::SeqCst); }
    #[cfg(target_os = "linux")]
    {
        let fc_sock = storage::default_runtime_dir().join("firecracker.sock");
        if fc_sock.exists() && cloak_core::send_firecracker_balloon_patch(&fc_sock, cloak_core::FIRECRACKER_IDLE_RECLAIM_MIB).is_ok() { rt.vm_memory_reclaimed.store(true, Ordering::SeqCst); }
    }
    if let Some(app) = app {
        for label in ["quickbar", "traypanel", "commandwheel", "tripwire", "permission"] {
            if let Some(win) = app.get_webview_window(label) && !win.is_visible().unwrap_or(false) {
                cancel_window_hibernation(app, label);
                if label == "commandwheel" && let Some(o) = app.try_state::<CommandWheelOpenedAt>() && let Ok(mut g) = o.0.lock() { *g = None; }
                if let Some(r) = app.try_state::<WindowReadyState>() { r.mark_destroyed(label); }
                let _ = win.destroy();
            }
        }
    }
    memory::trim_process_memory();
    session_log::note("memory", format!("reclaimed idle runtimes on {level:?} OS memory pressure"));
}

fn spawn_os_memory_pressure_monitor(app: AppHandle, rt: Arc<CloakRuntime>) {
    #[cfg(target_os = "windows")]
    let _ = std::thread::Builder::new().name("cloak-win-mem-pressure".into()).spawn(move || {
        use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_OBJECT_0}, System::{Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification, QueryMemoryResourceNotification}, Threading::WaitForSingleObject}};
        // SAFETY: Standard Win32 low-memory kernel notification object closed before exit.
        let handle = unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) };
        if handle.is_null() { return; }
        let mut last_reclaim: Option<Instant> = None;
        loop {
            let signaled = unsafe { WaitForSingleObject(handle, 5_000) == WAIT_OBJECT_0 };
            let mut low: i32 = 0;
            if (signaled || unsafe { QueryMemoryResourceNotification(handle, &mut low) != 0 && low != 0 }) && last_reclaim.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)) {
                apply_memory_pressure(Some(&app), &rt, cloak_core::MemoryPressureLevel::Critical);
                last_reclaim = Some(Instant::now());
            }
            if signaled { std::thread::sleep(Duration::from_secs(5)); }
        }
        #[allow(unreachable_code)] unsafe { CloseHandle(handle); }
    });
    #[cfg(target_os = "linux")]
    tauri::async_runtime::spawn(async move {
        let (mut prev_cgroup, mut last_reclaim) = (None, None::<Instant>);
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_secs(5), Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let level = cloak_core::probe_linux_memory_pressure(&mut prev_cgroup);
            if level != cloak_core::MemoryPressureLevel::Normal && last_reclaim.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)) {
                apply_memory_pressure(Some(&app), &rt, level);
                last_reclaim = Some(Instant::now());
            }
        }
    });
    #[cfg(not(any(target_os = "windows", target_os = "linux")))] { let _ = (app, rt); }
}

fn show_main_window(app: &AppHandle) -> bool {
    ensure_main_window(app).is_some_and(|(w, created)| { let _ = w.unminimize(); let _ = w.show(); let _ = w.set_focus(); created })
}
fn open_screen(app: &AppHandle, screen: &str) { show_main_window(app); emit_when_ready(app, "main", EVENT_OPEN_SCREEN, screen.to_string()); }
pub(crate) fn hide_and_hibernate(app: &AppHandle, label: &'static str, event: Option<&'static str>) {
    if label == "commandwheel" && let Some(o) = app.try_state::<CommandWheelOpenedAt>() && let Ok(mut g) = o.0.lock() { *g = None; }
    if matches!(label, "tripwire" | "permission" | "commandwheel") && let Some(r) = app.try_state::<WindowReadyState>() { r.clear_queued(label); }
    if let Some(win) = app.get_webview_window(label) { let _ = win.hide(); }
    if let Some(ev) = event { let _ = app.emit_to(label, ev, ()); }
    schedule_window_hibernation(app, label);
}
fn toggle_quickbar_window(app: &AppHandle) -> Result<(), AppError> {
    let (win, _) = ensure_utility_window(app, "quickbar").ok_or(AppError::Window)?;
    if win.is_visible().unwrap_or(false) { hide_and_hibernate(app, "quickbar", Some(EVENT_QUICKBAR_HIDDEN)); }
    else { let _ = win.center(); win.show()?; let _ = win.set_focus(); }
    Ok(())
}
fn toggle_tray_panel(app: &AppHandle, pointer: PhysicalPosition<f64>) {
    if app.state::<TrayPanelHidden>().0.lock().is_ok_and(|h| h.is_some_and(|at| at.elapsed() < TRAY_PANEL_REOPEN_DELAY)) {
        hide_and_hibernate(app, "traypanel", None);
        return;
    }
    let Some((panel, _)) = ensure_utility_window(app, "traypanel") else { return; };
    if panel.is_visible().unwrap_or(false) { hide_and_hibernate(app, "traypanel", None); return; }
    let _ = clamp_window_to_monitor(&panel, pointer, true);
    let _ = panel.show(); let _ = panel.set_focus();
}
#[cfg(target_os = "linux")]
fn toggle_tray_panel_centered(app: &AppHandle) {
    let Some((panel, _)) = ensure_utility_window(app, "traypanel") else { return; };
    if panel.is_visible().unwrap_or(false) { hide_and_hibernate(app, "traypanel", None); return; }
    let _ = panel.center(); let _ = panel.show(); let _ = panel.set_focus();
}
pub(crate) fn position_hud_window(window: &WebviewWindow, _height: f64) {
    if let Ok(Some(mon)) = window.current_monitor() {
        let (work, scale) = (mon.work_area(), mon.scale_factor().max(1.0));
        let (hud_w, margin) = ((440.0 * scale).round() as i32, (16.0 * scale).round() as i32);
        let x = (work.position.x + work.size.width as i32 - hud_w - margin).max(work.position.x);
        #[cfg(target_os = "windows")] let y = (work.position.y + work.size.height as i32 - (_height * scale).round() as i32 - margin).max(work.position.y);
        #[cfg(not(target_os = "windows"))] let y = work.position.y + margin;
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
}
#[cfg(target_os = "windows")] fn apply_windows_mica(w: &WebviewWindow) { use tauri::window::{Effect, EffectsBuilder}; let _ = w.set_effects(EffectsBuilder::new().effect(Effect::Mica).build()); }
#[cfg(not(target_os = "windows"))] fn apply_windows_mica(_: &WebviewWindow) {}
#[cfg(target_os = "windows")]
fn configure_tripwire_non_activating(window: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST};
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: hwnd is a valid Win32 window handle owned by this Tauri WebviewWindow.
        unsafe { SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE) | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) as isize); }
    }
}
#[cfg(not(target_os = "windows"))] fn configure_tripwire_non_activating(_: &WebviewWindow) {}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum PinnedAppCloud { ChooseProvider { providers: Vec<cloak_core::DoorRoute> }, Switch { enabled: bool, can_switch: bool, detail: String } }

fn pinned_app_cloud(policy: &ConnectedAppPolicy, cfg: &CloakConfig, smart_plan: &[DoorRoute]) -> PinnedAppCloud {
    let (profile, primary) = (cfg.effective_security_profile(), policy.route.unwrap_or(cfg.default_route));
    if cfg.door_paused || policy.is_paused { return PinnedAppCloud::Switch { enabled: false, can_switch: false, detail: "Paused".into() }; }
    if !profile.allows_any_cloud() { return PinnedAppCloud::Switch { enabled: false, can_switch: false, detail: "Cloud blocked in Settings".into() }; }
    let mut candidates = vec![primary];
    for &r in policy.allowed_alternatives.iter().chain(if cfg.smart_auto_failover && primary.is_cloud() { smart_plan } else { &[] }) { if !candidates.contains(&r) { candidates.push(r); } }
    if let Some(resolved) = candidates.into_iter().find(|r| r.is_cloud() && profile.allows_route(*r)) {
        let (enabled, detail) = if policy.local_only { (false, "On this PC only".into()) } else if resolved == primary { (true, resolved.provider_name().into()) } else { (true, format!("{} instead", resolved.provider_name())) };
        PinnedAppCloud::Switch { enabled, can_switch: true, detail }
    } else {
        PinnedAppCloud::ChooseProvider { providers: DoorRoute::ALL.into_iter().filter(|r| r.is_cloud() && profile.allows_route(*r)).collect() }
    }
}

#[derive(PartialEq)] struct TrayContents { pinned: Vec<PinnedApp>, status: String, door_paused: bool, allows_cloud: bool, tor_on: bool, quick_bar_shortcut: Option<String>, update_available: bool }
#[derive(PartialEq, serde::Serialize)] struct PinnedApp { id: Uuid, name: String, cloud: PinnedAppCloud }
struct TrayShown(Mutex<TrayContents>);
struct TrayAvailable(AtomicBool);
#[cfg(target_os = "linux")]
fn linux_tray_host_available() -> bool {
    if let Ok(st) = std::process::Command::new("busctl").args(["--user", "status", "org.kde.StatusNotifierWatcher"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status() { return st.success(); }
    let de = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase(); !de.contains("gnome") || de.contains("ubuntu")
}

fn pinned_apps(runtime: &CloakRuntime) -> Vec<PinnedApp> {
    let cfg = runtime.door_state.config();
    let smart_plan = runtime.door_state.smart_private_plan(cfg.smart_private_preset, |_| true);
    runtime.door_state.list_apps().into_iter().filter(|a| a.policy.pinned_to_menu_bar)
        .map(|a| PinnedApp { cloud: pinned_app_cloud(&a.policy, &cfg, &smart_plan), id: a.id, name: a.name }).collect()
}
fn tray_contents(runtime: &CloakRuntime, snapshot: &AppStateSnapshot) -> TrayContents {
    TrayContents {
        pinned: pinned_apps(runtime), status: format!("Firewall: {} · {}", snapshot.firewall_level.title(), snapshot.security_profile.short_title()),
        door_paused: snapshot.door_paused, quick_bar_shortcut: snapshot.quick_bar_shortcut.clone(),
        update_available: snapshot.update_available.is_some() && !snapshot.offline_session_enforced && snapshot.security_profile == SecurityProfile::PrivateCloud,
        allows_cloud: runtime.door_state.config().effective_security_profile().allows_any_cloud(),
        tor_on: matches!(runtime.tor_manager.status().state, cloak_core::TorState::Starting | cloak_core::TorState::Bootstrapped),
    }
}
fn tray_menu<M: Manager<tauri::Wry>>(manager: &M, c: &TrayContents) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, title: &str| MenuItem::with_id(manager, id, title, true, None::<&str>);
    let sep = || PredefinedMenuItem::separator(manager);
    let menu = Menu::new(manager)?;
    menu.append_items(&[&MenuItem::with_id(manager, "status", &c.status, false, None::<&str>)?, &sep()?])?;
    if !c.pinned.is_empty() {
        menu.append(&MenuItem::new(manager, "Private cloud through Cloak", false, None::<&str>)?)?;
        for app in &c.pinned {
            match &app.cloud {
                PinnedAppCloud::ChooseProvider { providers } => {
                    let sub = Submenu::new(manager, format!("{} · Choose provider…", app.name), true)?;
                    for r in providers { sub.append(&item(&format!("app-provider:{}:{}", app.id, r.as_str()), r.provider_name())?)?; }
                    menu.append(&sub)?;
                }
                PinnedAppCloud::Switch { enabled, can_switch, detail } => menu.append(&CheckMenuItem::with_id(manager, format!("app-cloud:{}", app.id), format!("{} · {detail}", app.name), *can_switch, *enabled, None::<&str>)?)?,
            }
        }
        menu.append(&sep()?)?;
    }
    let qb = c.quick_bar_shortcut.as_deref().map_or_else(|| "Quick Bar".into(), |k| format!("Quick Bar ({k})"));
    #[cfg(target_os = "linux")] menu.append(&item("panel", "Show Cloak Panel")?)?;
    menu.append_items(&[
        &item("commandwheel", &format!("Command Wheel ({COMMAND_WHEEL_SHORTCUT})"))?, &item("chat", "Open Chat")?, &item("quickbar", &qb)?,
        &item("local", "Local")?, &item("apps", "Connected Apps")?, &item("toggle_pause", if c.door_paused { "Resume Connected Apps" } else { "Pause Connected Apps" })?,
        &item("private_funds", "Private Funds")?,
    ])?;
    if c.allows_cloud { menu.append(&item("funds", "Cloud AI")?)?; }
    menu.append(&item("settings", "Settings…")?)?;
    if c.allows_cloud { menu.append_items(&[&sep()?, &if c.tor_on { item("stop_tor", "Stop Tor")? } else { item("start_tor", "Start Tor")? }])?; }
    menu.append_items(&[
        &sep()?, &item("improve_skill", "Improve a Skill")?, &item("tour", "Take a Tour…")?,
        &item("updates", if cfg!(target_os = "linux") { "Update Cloak Manually…" } else if c.update_available { "Update Available…" } else { "Check for Updates…" })?, &item("quit", "Quit")?,
        &MenuItem::new(manager, manager.package_info().version.to_string(), false, None::<&str>)?,
    ])?;
    Ok(menu)
}
fn save_pinned_app_choice(app: &AppHandle, item_id: &str) {
    let Some(rt) = app.try_state::<Arc<CloakRuntime>>() else { return; };
    let saved = if let Some(app_id) = item_id.strip_prefix("app-cloud:") {
        Uuid::parse_str(app_id).map_err(|e| AppError::InvalidInput(e.to_string())).and_then(|id| rt.update_app_policy(id, |p| p.local_only = !p.local_only))
    } else if let Some((app_id, route)) = item_id.strip_prefix("app-provider:").and_then(|c| c.split_once(':')) {
        match (Uuid::parse_str(app_id), DoorRoute::ALL.into_iter().find(|r| r.as_str() == route)) {
            (Ok(id), Some(r)) => rt.update_app_policy(id, |p| { p.route = Some(r); p.local_only = false; }),
            _ => Err(AppError::InvalidInput(item_id.into())),
        }
    } else { return; };
    if saved.is_err() { show_main_window(app); }
    emit_snapshot(app, &rt);
}
fn shutdown_app_resources(app: &AppHandle, cancel_imports: bool) {
    if let Some(sb) = app.try_state::<Arc<secrets_broker::SecretsBrokerManager>>() { sb.shutdown(); }
    stop_all_wallet_sessions_blocking(app);
    if let Some(o) = app.try_state::<offline_data::OfflineData>() { o.cancel_all(); }
    if cancel_imports && let Some(i) = app.try_state::<websites::ActiveImport>() { i.cancel_all(); }
    if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() {
        let dir = rt.data_dir.clone();
        let project_agent = Arc::clone(&rt.project_agent);
        tauri::async_runtime::block_on(async move {
            let _ = project_agent.clear().await;
            let _ = cloak_model_share::runtime::global_share_runtime().stop_transfers(&dir, None).await;
        });
        rt.shutdown_subprocesses();
    }
}

tauri_rt_cmd!(get_pinned_apps() -> Vec<PinnedApp>, |rt| Ok(pinned_apps(rt)));
tauri_emit_cmd!(set_pinned_app_cloud(app_id: String, cloud: bool, provider: Option<DoorRoute>) -> (), |_app, rt| {
    rt.update_app_policy(parse_app_id(&app_id)?, |p| { p.local_only = !cloud; if let Some(r) = provider { p.route = Some(r); } })
});

fn setup_tray(app: &tauri::App, runtime: &CloakRuntime, initial: &AppStateSnapshot) -> tauri::Result<()> {
    let contents = tray_contents(runtime, initial);
    let menu = tray_menu(app, &contents)?;
    app.manage(TrayShown(Mutex::new(contents)));
    let mut builder = TrayIconBuilder::with_id(TRAY_ID).tooltip("Regents Cloak").menu(&menu).show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            #[cfg(target_os = "linux")] "panel" => toggle_tray_panel_centered(app),
            "commandwheel" => { let _ = toggle_command_wheel_window(app, false); }
            "quickbar" => { let _ = toggle_quickbar_window(app); }
            id @ ("chat" | "local" | "library" | "apps" | "settings" | "tour" | "updates") => open_screen(app, id),
            "funds" => open_screen(app, "cloud"), "private_funds" => open_screen(app, "privateFunds"),
            id @ ("start_tor" | "stop_tor") => {
                let (app, start) = (app.clone(), id == "start_tor");
                tauri::async_runtime::spawn(async move { if let Some(c) = app.try_state::<Arc<Control>>() && c.press(Part::Tor, start).await.is_err() { open_screen(&app, "cloud"); } });
            }
            "toggle_pause" => if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() { let _ = update_cfg_and_emit(app, &rt, |c| c.door_paused = !c.door_paused); },
            "improve_skill" => { let _ = app.opener().open_url(SKILL_PILOT_URL, None::<&str>); }
            "quit" => { shutdown_app_resources(app, true); app.exit(0); }
            other => save_pinned_app_choice(app, other),
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } = event { toggle_tray_panel(tray.app_handle(), position); }
        });
    #[cfg(target_os = "linux")]
    { let d = runtime.data_dir.join("tray-icons"); if storage::make_owner_only_dir(&d).is_ok() { builder = builder.temp_dir_path(d); } }
    if let Some(icon) = app.default_window_icon() { builder = builder.icon(icon.clone()); }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let runtime = Arc::new(CloakRuntime::open_default());
    runtime.reword_at_the_door();
    let clipboard_guard = Arc::new(clipboard_guard::ClipboardGuardState::default());
    let shielded_wallet = Arc::new(shielded_wallet::ShieldedWalletManager::new(runtime.data_dir.clone()));
    let zcash_wallet = Arc::new(zcash_wallet::ZcashWalletManager::new(runtime.data_dir.clone()));
    let net_telemetry_state = Arc::new(net_telemetry::NetworkTelemetryState::default());
    let secrets_broker = Arc::new(secrets_broker::SecretsBrokerManager::new(&runtime.data_dir, &runtime.home_dir));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|a| a == "--wheel") { let _ = toggle_command_wheel_window(app, false); }
            else if args.iter().any(|a| a == "--quickbar") { let _ = toggle_quickbar_window(app); }
            else { show_main_window(app); }
        }))
        .manage(runtime.clone()).manage(clipboard_guard.clone()).manage(shielded_wallet.clone()).manage(zcash_wallet.clone()).manage(net_telemetry_state.clone()).manage(secrets_broker.clone())
        .manage(websites::ActiveImport::default()).manage(offline_data::OfflineData::default())
        .manage(TrayPanelHidden::default()).manage(WindowHibernator::default()).manage(WindowReadyState::default()).manage(CommandWheelOpenedAt::default()).manage(TrayAvailable(AtomicBool::new(false)))
        .plugin(tauri_plugin_clipboard_manager::init()).plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init()).plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_global_shortcut::Builder::new().with_handler(|app, shortcut, event| {
            if command_wheel_shortcut().is_some_and(|w| w == *shortcut) {
                match event.state() {
                    ShortcutState::Pressed => {
                        let already_hold = app.state::<CommandWheelOpenedAt>().0.lock().is_ok_and(|o| o.is_some_and(|(_, hold)| hold))
                            && app.get_webview_window("commandwheel").is_some_and(|w| w.is_visible().unwrap_or(false));
                        if !already_hold { let _ = toggle_command_wheel_window(app, true); }
                    }
                    ShortcutState::Released => {
                        if let Ok(mut opened) = app.state::<CommandWheelOpenedAt>().0.lock() && let Some((_, hold)) = opened.as_mut() { *hold = false; }
                        if app.get_webview_window("commandwheel").is_some_and(|w| w.is_visible().unwrap_or(false)) { let _ = app.emit_to("commandwheel", EVENT_COMMAND_WHEEL_RELEASED, ()); }
                    }
                }
            } else if event.state() == ShortcutState::Pressed { let _ = toggle_quickbar_window(app); }
        }).build())
        .on_window_event(|window, event| match event {
            WindowEvent::Destroyed => {
                let lbl = window.label();
                if lbl == "commandwheel" && let Some(o) = window.app_handle().try_state::<CommandWheelOpenedAt>() && let Ok(mut g) = o.0.lock() { *g = None; }
                if let Some(r) = window.app_handle().try_state::<WindowReadyState>() { r.mark_destroyed(lbl); }
            }
            WindowEvent::CloseRequested { api, .. } => {
                let label: &'static str = match window.label() {
                    "main" => "main", "quickbar" => "quickbar", "tripwire" => "tripwire",
                    "traypanel" => "traypanel", "permission" => "permission", "commandwheel" => "commandwheel",
                    _ => return,
                };
                let app = window.app_handle();
                match label {
                    "main" => {
                        if !app.state::<TrayAvailable>().0.load(Ordering::SeqCst) { shutdown_app_resources(app, true); app.exit(0); return; }
                        stop_all_wallet_sessions_blocking(app);
                        memory::trim_process_memory();
                    }
                    "permission" => if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() { rt.parity.deny_active_prompt(); },
                    "tripwire" => if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() {
                        let delivered_live = lock_state(&rt.active_tripwire_reply).ok().and_then(|mut s| s.take()).is_some_and(|(_, tx)| tx.send(TripwireDecision::Block).is_ok());
                        if let Ok((Some(prompt), _)) = take_matching_tripwire(&rt.active_tripwire, "") && !delivered_live {
                            record_tripwire_activity(&rt, prompt, TripwireDecision::Block, "Window closed — blocked automatically. Secrets are never saved.");
                        }
                    },
                    _ => {}
                }
                api.prevent_close();
                hide_and_hibernate(app, label, match label { "quickbar" => Some(EVENT_QUICKBAR_HIDDEN), "commandwheel" => Some(EVENT_COMMAND_WHEEL_HIDDEN), _ => None });
            }
            WindowEvent::Focused(false) if window.label() == "traypanel" => { if let Ok(mut hid) = window.state::<TrayPanelHidden>().0.lock() { *hid = Some(Instant::now()); } hide_and_hibernate(window.app_handle(), "traypanel", None); }
            WindowEvent::Focused(false) if window.label() == "commandwheel" && !window.state::<CommandWheelOpenedAt>().0.lock().is_ok_and(|at| at.is_some_and(|(t, hold)| hold || t.elapsed() < COMMAND_WHEEL_FOCUS_GUARD)) => hide_and_hibernate(window.app_handle(), "commandwheel", Some(EVENT_COMMAND_WHEEL_HIDDEN)),
            _ => {}
        })
        .setup(move |app| {
            let handle = app.handle();
            runtime.attach_app_handle(handle.clone());
            secrets_broker.attach_app_handle(handle.clone());
            shielded_wallet.attach_clipboard(handle.clone(), Arc::clone(&clipboard_guard));
            zcash_wallet.attach_clipboard(handle.clone(), Arc::clone(&clipboard_guard));
            if !std::env::args().any(|a| a == login_item::BACKGROUND_FLAG) { let _ = show_main_window(handle); }
            let mem_rt = Arc::clone(&runtime);
            tauri::async_runtime::spawn(async move {
                let period = Duration::from_secs(30);
                let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let (evicted_heavy, evicted_aux) = mem_rt.memory_governor.sweep_idle_all(Instant::now());
                    let mut reclaimed = !evicted_heavy.is_empty() || !evicted_aux.is_empty();
                    for (kind, _) in evicted_heavy {
                        let r = Arc::clone(&mem_rt);
                        match kind {
                            cloak_core::HeavyModelKind::LocalChat => { let _ = tokio::task::spawn_blocking(move || r.managed_llama.stop()).await; let _ = mem_rt.point_local_upstream(); session_log::note("memory", "evicted idle local model via MemoryGovernor"); }
                            cloak_core::HeavyModelKind::Rewriter => { let _ = tokio::task::spawn_blocking(move || r.rewording.stop()).await; session_log::note("memory", "evicted idle rewriter model via MemoryGovernor"); }
                        }
                    }
                    reclaimed |= mem_rt.supertonic_voice.unload_if_idle(cloak_core::DEFAULT_AUXILIARY_IDLE_TIMEOUT) | mem_rt.neural_pii.unload_if_idle(cloak_core::DEFAULT_AUXILIARY_IDLE_TIMEOUT);
                    for aux in evicted_aux { if aux == cloak_core::AuxiliaryRuntimeKind::SupertonicVoice { let _ = mem_rt.supertonic_voice.unload_if_idle(Duration::ZERO); } }
                    if reclaimed { memory::trim_process_memory(); }
                }
            });
            runtime.parity.attach_app_handle(handle.clone()); runtime.phone_companion.attach_app_handle(handle.clone());
            if runtime.phone_companion.has_persisted_pairing() && phone_companion::check_companion_allowed(&runtime.door_state.config()).is_ok() {
                let r = Arc::clone(&runtime);
                tauri::async_runtime::spawn(async move { let _ = r.phone_companion.status(&r, true, true).await; });
            }
            let initial = runtime.snapshot();
            match setup_tray(app, &runtime, &initial) {
                Ok(()) => { #[cfg(target_os = "linux")] let v = linux_tray_host_available(); #[cfg(not(target_os = "linux"))] let v = true; app.state::<TrayAvailable>().0.store(v, Ordering::SeqCst); }
                Err(err) => { #[cfg(target_os = "linux")] session_log::note("tray", format!("system tray unavailable: {err}")); #[cfg(not(target_os = "linux"))] return Err(err.into()); }
            }
            if let Some(text) = runtime.door_state.config().quick_bar_shortcut && !text.parse::<Shortcut>().is_ok_and(|k| app.global_shortcut().register(k).is_ok()) && let Ok(mut r) = runtime.quick_bar_refusal.lock() { *r = Some(shortcut_refusal_message(&text, None, false)); }
            if let Some(wheel_keys) = command_wheel_shortcut() && !app.global_shortcut().is_registered(wheel_keys) { let _ = app.global_shortcut().register(wheel_keys); }
            spawn_os_memory_pressure_monitor(handle.clone(), Arc::clone(&runtime));
            #[cfg(unix)] spawn_quickbar_unix_listener(handle.clone());
            let (daily_rt, daily_app) = (Arc::clone(&runtime), handle.clone());
            tauri::async_runtime::spawn(async move {
                let mut daily = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_secs(25), Duration::from_secs(24 * 60 * 60));
                daily.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop { daily.tick().await; let cfg = daily_rt.door_state.config(); if cfg.check_updates_automatically && cfg.security_profile() == SecurityProfile::PrivateCloud && !cfg.offline_session_enforced { look_for_update(daily_app.clone()).await; } }
            });
            expiry_care::spawn_expiry_guard(Arc::clone(&runtime));
            clipboard_guard::spawn_clipboard_secret_guard(handle.clone(), Arc::clone(&runtime), Arc::clone(&clipboard_guard));
            cover_traffic::spawn_cover_traffic(handle.clone(), Arc::clone(&runtime));
            net_telemetry::spawn_network_telemetry_watcher(handle.clone(), Arc::clone(&runtime), Arc::clone(&shielded_wallet), Arc::clone(&net_telemetry_state));
            shielded_wallet::ShieldedWalletManager::spawn_idle_and_sleep_lock_watcher(handle.clone(), Arc::clone(&shielded_wallet));
            zcash_wallet::ZcashWalletManager::spawn_idle_and_sleep_lock_watcher(Arc::clone(&zcash_wallet));
            control::start(handle, Arc::clone(&runtime));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            chat_history::read_chats, chat_history::create_chat, chat_history::delete_chat, chat_history::set_chat_saving, chat_history::save_chat_message,
            websites::start_website_import, websites::control_website_import, websites::list_websites, websites::save_website, websites::read_website, websites::remove_website,
            get_app_state, acknowledge_corrupt_config, quit_app, update_settings,
            set_paranoid_mode, set_security_profile, apply_firewall_preset,
            update_firewall_rule, update_spend_policy, set_door_port, open_door_again,
            clear_spend_receipts, reveal_ledger_backup, reset_spend_ledger, get_cloud_spend_summary, export_cloud_spend_report, restore_defaults, set_chat_model, set_default_route,
            detect_coding_tools, wire_coding_tool, unwire_coding_tool, wire_tool_context_mcp, unwire_tool_context_mcp, get_hermes_status, wire_hermes_privacy, unwire_hermes_privacy, audit_hermes_cloud_migration, export_hermes_cloud_bundle, get_hermes_remote_mcp_status, create_hermes_remote_mcp_lease, revoke_hermes_remote_mcp_lease, test_door_connection, probe_connected_app, list_connected_apps, create_connected_app, remove_connected_app, set_app_pinned, set_app_paused, set_app_rules,
            list_recent_activity, scrub_preview, send_chat_turn, review_chat_turn, stop_chat_turn, get_neural_pii_status, download_neural_pii_model, remove_neural_pii_model,
            trust_proofs::export_chat_receipt, discover_local_servers, set_local_server, upsert_project_profile, delete_project_profile, set_active_project_profile,
            workspace_voice::list_voice_notes, workspace_voice::save_voice_transcript, workspace_voice::summarize_voice_note, workspace_voice::transcribe_voice_wav, workspace_voice::delete_voice_note,
            near_traces::list_near_traces, near_traces::export_near_trace, near_traces::remove_near_trace, near_traces::set_near_share_traces, near_traces::open_near_traces_folder,
            clipboard_guard::scrub_clipboard_secrets, clipboard_guard::clear_clipboard,
            clipboard_guard::copy_private_key, cover_traffic::get_cover_log,
            cover_traffic::clear_cover_log, cover_traffic::get_paranoid_cover_status,
            cover_traffic::set_paranoid_cover_cap, paranoid_action,
            session_log::read_session_log,
            login_item::get_launch_at_login, login_item::set_launch_at_login, offline_data::get_offline_data, offline_data::set_offline_data_level, offline_data::download_offline_data, offline_data::cancel_offline_data, offline_data::remove_offline_data, offline_data::open_offline_data_folder,
            local_memory::read_local_memory, local_memory::save_local_memory, local_memory::import_hermes_memory, local_memory::open_local_memory_folder,
            diagnostics::check_latest_crash, diagnostics::generate_diagnostic_report, diagnostics::read_license_notices, feedback::submit_cloak_feedback, feedback::scrub_feedback_secrets,
            funds::reveal_wallet_private_key, funds::get_zkapi_wallet_status, funds::quote_zkapi_deposit, funds::estimate_zkapi_withdrawal_fee, funds::quote_zkapi_withdrawal, funds::quote_zkapi_send_eth, funds::approve_zkapi_quote,
            funds::get_venice_credit_balance, funds::get_venice_onchain_holdings, funds::top_up_venice_credit, funds::close_boundless_channel, funds::withdraw_boundless_channel, funds::send_arc_usdc,
            funds::circle_gateway_deposit, funds::circle_gateway_estimate, funds::circle_gateway_transfer, funds::circle_gateway_status, funds::list_arc_bridges, funds::circle_cctp_burn, funds::check_cctp_burn, funds::circle_cctp_mint, funds::clear_cctp_burn,
            shielded_wallet::shielded_wallet_dev_status, shielded_wallet::shielded_wallet_set_dev_enabled, shielded_wallet::shielded_wallet_call,
            zcash_wallet::zcash_wallet_call, attachments::translate_workspace_text, attachments::read_chat_attachment,
            workspace_media::choose_windows_media_pack, workspace_media::search_windows_media, workspace_media::open_windows_media,
            supertonic::synthesize_speech, supertonic::get_offline_voice_status, supertonic::download_offline_voice, supertonic::pause_offline_voice_download, supertonic::cancel_offline_voice_download, supertonic::remove_offline_voice,
            recipes::recipe_list, recipes::recipe_save, recipes::recipe_review, recipes::recipe_send, agent_tasks::start_agent_task, agent_tasks::stop_agent_task, agent_tasks::ran_agent_chats,
            library::library_ask_local, library::library_search, library::library_renewal, library::library_open_passage, library::library_export, library::library_restore,
            list_rag_folders, add_rag_folder, remove_rag_folder, reindex_rag_folder, search_rag, get_rag_index_size, clear_rag_index,
            get_provider_credentials_status, retry_unlock_credentials, set_near_api_key, verify_near_tee, verify_phala, set_venice_api_key, test_venice_connection, list_provider_models,
            set_provider_api_key, list_provider_definitions, get_provider_privacy_taxonomy, start_openrouter_pkce,
            list_vault_wallets, create_local_wallet, export_cloakvault, inspect_cloakvault, import_cloakvault, get_wallet_balances, quote_chain_bridge, execute_chain_bridge, list_bridge_transfers, refresh_bridge_transfer_status,
            list_gguf_catalog, get_local_models_enhanced, check_local_model_updates, resolve_model_matrix, refresh_model_matrix, toggle_pin_local_model, open_user_model_overrides, get_kv_cache_status, shred_kv_cache, set_kv_cache_persistent,
            list_pinned_model_artifacts, pin_model_artifact, remove_pinned_model_artifact, set_active_pinned_model_artifact, inspect_local_gguf, inspect_hf_gguf_repo, search_hf_gguf_repos, run_local_model_smoke_check, install_hf_model_artifact,
            get_model_share_status, show_model_share_install, inspect_local_torrent, browse_openface_catalog, sync_openface_snapshot, find_openface_sha256, get_pirateface_home, lookup_pirateface_repo, start_pirateface_download, start_openface_download, start_model_share_seed, stop_model_share, export_model_share_hf_cache, list_cross_seed_roots, scan_cross_seed_dirs, ingest_cross_seed_match,
            preview_openface_file,
            get_openface_endangered_slim,
            verify_openface_serverless,
            adopt_model_share_for_chat,
            set_model_share_seeding_policy,
            dedupe_local_model_weights,
            export_model_share_ollama,
            pack_local_dir_for_sharing,
            resolve_swarm_proposal,
            get_platform_isolation_posture, run_local_model_extended_eval, compare_local_model_profiles, check_local_offline_readiness, export_model_recipe_bundle, import_model_recipe_bundle, build_owned_device_scope,
            download_gguf_model, pause_gguf_download, cancel_gguf_download, download_unfiltered_adapter, delete_gguf_model, started_commands, show_gguf_model,
            get_managed_llama_status, start_managed_llama, stop_managed_llama, get_phase3_runtime_status, start_tor_daemon, stop_tor_daemon, start_zkapi_vm, stop_zkapi_vm,
            toggle_quick_bar, toggle_command_wheel, open_chat_with_draft, get_pinned_apps, set_pinned_app_cloud, open_main_window, open_new_chat, preview_tripwire_hud, resolve_tripwire_decision, get_active_tripwire_prompt, window_ready, hide_utility_window, prepare_for_update,
            trust_proofs::get_trust_proofs_snapshot, trust_proofs::export_trust_receipt_bundle, trust_proofs::verify_trust_receipt_file, trust_proofs::send_expiry_test_alert,
            smart_private_suggestions, memory::read_memory, net_telemetry::get_network_telemetry, rewording::get_rewording_model, rewording::download_rewording_model, rewording::reword_texts, rewording::cancel_reword,
            parity_070::set_surplus_api_key, parity_070::list_surplus_providers, parity_070::surplus_permit2_status, parity_070::surplus_permit2_approve, parity_070::probe_surplus_route,
            parity_070::list_private_inbox, parity_070::add_private_inbox_item, parity_070::add_private_inbox_file, parity_070::set_private_inbox_status, parity_070::promote_inbox_item, parity_070::delete_private_inbox_item,
            parity_070::get_ai_profile, parity_070::add_ai_profile_entry, parity_070::approve_ai_profile_entry, parity_070::delete_ai_profile_entry, parity_070::toggle_ai_profile_category, parity_070::import_ai_profile_file, parity_070::export_ai_profile,
            parity_070::list_knowledge_snapshots, parity_070::capture_knowledge_snapshot, parity_070::rollback_knowledge_snapshot, parity_070::run_secret_firewall_demo, parity_070::list_unified_activity,
            parity_070::list_permission_grants, parity_070::list_permission_audit, parity_070::grant_context_permission, parity_070::revoke_context_permission,
            parity_070::get_active_permission_prompt, parity_070::respond_permission_prompt, parity_070::preview_permission_hud, parity_070::export_intelligence_backup_v2, parity_070::restore_intelligence_backup_v2,
            regents_account::get_regents_account_state, regents_account::start_regents_device_link, regents_account::poll_regents_device_link, regents_account::cancel_regents_device_link, regents_account::open_regents_device_link_browser, regents_account::refresh_regents_account, regents_account::disconnect_regents_account, regents_account::list_regents_techtree_orders, regents_account::download_regents_techtree_package,
            phone_companion::get_phone_companion_status, phone_companion::create_phone_pairing_invite, phone_companion::approve_phone_pairing, phone_companion::revoke_phone_pairing, phone_companion::stage_phone_guardian_vault, phone_companion::clear_phone_guardian_vault, phone_companion::cancel_phone_approval, phone_companion::ack_phone_transfer,
            phone_companion::list_mesh_peers, phone_companion::pair_mesh_peer, phone_companion::unpair_mesh_peer,
            regents_work, regents_agent, regents_companion, open_regents_url, yukon_read, yukon_preflight_scan,
            yukon_inspect_checkout, yukon_ops, open_yukon_url, taskmarket_action, arkhai_action, agent_home_action,
            agent::project_agent_action, fetch_antscan_marketplace, orbio::orbio_action,
            opengradient::opengradient_action, pearl::pearl_action, secrets_broker::secrets_broker_action,
        ])
        .build(tauri::generate_context!()).expect("error while building Regents Cloak")
        .run(|app, event| { if let tauri::RunEvent::Exit = event { shutdown_app_resources(app, true); } });
}

#[cfg(test)]
struct TempDirGuard(tempfile::TempDir);
#[cfg(test)]
impl TempDirGuard {
    fn new(label: &str) -> Self { Self(tempfile::Builder::new().prefix(&format!("cloak-win-test-{label}-")).tempdir().expect("create temp test dir")) }
    fn path(&self) -> &Path { self.0.path() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ChatRole, FirewallSettingsSnapshot};
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream};

    const LEAKED_SECRET: &str = "sk-proj-9999888877776666555544443333";

    fn test_rt(label: &str) -> (TempDirGuard, CloakRuntime) { let t = TempDirGuard::new(label); let rt = CloakRuntime::open_in_dir(t.path().join("data"), t.path().join("home")); (t, rt) }
    fn test_rt_arc(label: &str) -> (TempDirGuard, Arc<CloakRuntime>) { let (t, rt) = test_rt(label); (t, Arc::new(rt)) }
    async fn prep_cloud(rt: &Arc<CloakRuntime>, req: &ChatTurnRequest, cfg: &CloakConfig) -> CloudRequest {
        let turn = prepare_turn(req, cfg, rt).await.expect("prepare turn");
        match prepare_cloud_request(req, cfg, &turn, &rt.neural_pii).expect("prepare cloud") {
            CloudPrepareOutcome::Ready(c) => *c,
            CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => panic!("unexpected neural block: {message}"),
        }
    }
    fn mk_msg(role: ChatRole, content: impl Into<String>, reworded: Option<&str>) -> ChatHistoryMessage {
        ChatHistoryMessage { role, content: content.into(), reworded: reworded.map(str::to_string), attachments: Vec::new() }
    }
    fn cloud_turn_with_secret_in_history(allow_scrub_and_send: bool) -> ChatTurnRequest {
        ChatTurnRequest {
            turn_id: Uuid::new_v4(), chat_id: Uuid::new_v4().to_string(), route: DoorRoute::Near, model: "Qwen/Qwen3.8-27B".into(),
            prompt: "Which key did I mention earlier?".into(), wording: TurnWording::AsWritten,
            history: vec![mk_msg(ChatRole::User, format!("Deploy the release with {LEAKED_SECRET}"), None), mk_msg(ChatRole::Assistant, "The release is deployed.", None)],
            attachments: Vec::new(), allow_scrub_and_send, allow_degraded_neural: false, use_rag: false, continued: false, reviewed: None, pays: None,
            local_server_url: None, omit_local_context: false,
        }
    }
    async fn send_raw_http(port: u16, raw: &str) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
        s.write_all(raw.as_bytes()).await.unwrap(); s.flush().await.unwrap();
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
        loop {
            match s.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if !buf.is_empty() && matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted) => break,
                Err(e) => panic!("read: {e}"),
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        (text.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0), text)
    }

    #[test]
    fn firewall_presets_enforce_fail_closed_monotonicity() {
        let fresh = FirewallSettingsSnapshot::fresh_defaults();
        assert_eq!(FirewallLevel::detect(&fresh), FirewallLevel::Standard);
        let paranoid = FirewallLevel::applying(FirewallPreset::Paranoid, &fresh);
        assert_eq!((paranoid.security_profile, FirewallLevel::detect(&paranoid)), (SecurityProfile::AnonCloud, FirewallLevel::Paranoid));
        let mut local = FirewallSettingsSnapshot::fresh_defaults();
        local.security_profile = SecurityProfile::LocalOnly;
        for p in [FirewallPreset::Standard, FirewallPreset::Strict, FirewallPreset::Paranoid] { assert_eq!(FirewallLevel::applying(p, &local).security_profile, SecurityProfile::LocalOnly); }
        let std_from_anon = FirewallLevel::applying(FirewallPreset::Standard, &paranoid);
        assert_eq!((std_from_anon.security_profile, FirewallLevel::detect(&std_from_anon)), (SecurityProfile::AnonCloud, FirewallLevel::Standard));
    }

    #[test]
    fn scrub_preview_delegates_to_cloak_core_including_zero_width_and_windows_paths() {
        let (openai, smuggled_aws) = ("sk-proj-abc1234567890123456789012", "AKIA\u{200B}IOSFODNN7EXAMPLE");
        let res = scrub_with_cloak_core(&format!("Deploy {openai} and {smuggled_aws} for dev@acme.example at C:\\Users\\dev\\repo with CedarRelay"), true, "CedarRelay");
        assert!(res.secret_count >= 2 && !res.scrubbed.contains(openai) && !res.scrubbed.contains("AKIAIOSFODNN7EXAMPLE") && res.entity_count == 3);
        for tok in ["[EMAIL_1]", "[PATH_1]", "[ENTITY_1]"] { assert!(res.scrubbed.contains(tok)); }
    }

    #[test]
    fn runtime_persists_config_and_apps_without_plaintext_keys() {
        let tmp = TempDirGuard::new("persist");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        let created_key = {
            let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
            rt.update_and_save_cfg(|c| { c.set_security_profile(SecurityProfile::LocalOnly); c.apply_firewall_preset(FirewallPreset::Strict); }).unwrap();
            let c = rt.create_connected_app_internal("Cursor Desktop".into()).unwrap();
            assert!(c.one_time_api_key.starts_with("cloak-"));
            c.one_time_api_key
        };
        assert!(!fs::read_to_string(data_dir.join("connected-apps.json")).unwrap().contains(&created_key));
        let reloaded = CloakRuntime::open_in_dir(data_dir, home_dir);
        let (snap, apps) = (reloaded.snapshot(), reloaded.list_connected_apps_dto());
        assert_eq!((snap.security_profile, snap.firewall_level, apps.len(), apps[0].name.as_str(), apps[0].key_prefix.starts_with("cloak-•••")), (SecurityProfile::LocalOnly, FirewallLevel::Strict, 1, "Cursor Desktop", true));
    }

    #[test]
    fn runtime_wires_and_unwires_claude_code_reversibly() {
        let tmp = TempDirGuard::new("wire");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        fs::create_dir_all(home_dir.join(".claude")).unwrap();
        let settings_path = home_dir.join(".claude").join("settings.json");
        fs::write(&settings_path, r#"{"theme":"dark"}"#).unwrap();
        let rt = CloakRuntime::open_in_dir(data_dir, home_dir);
        let outcome = rt.wire_coding_tool_internal("claude-code").unwrap();
        assert_eq!((outcome.tool_id.as_str(), outcome.mode, rt.list_connected_apps_dto().len()), ("claude-code", cloak_core::WiringMode::NativeConfig, 1));
        let wired: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!((&wired["theme"], &wired["env"]["ANTHROPIC_BASE_URL"], &wired["env"]["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"]), (&json!("dark"), &json!("http://127.0.0.1:8742"), &json!("1")));
        assert!(wired["env"]["ANTHROPIC_API_KEY"].as_str().unwrap().starts_with("cloak-"));
        assert!(rt.unwire_coding_tool_internal("claude-code").unwrap() && rt.list_connected_apps_dto().is_empty());
        let restored: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert!(restored["theme"] == "dark" && restored["env"]["ANTHROPIC_BASE_URL"].is_null());
    }

    #[test]
    fn restore_defaults_keeps_spending_limits() {
        let (_tmp, rt) = test_rt("restore");
        let chosen = rt.door_state.update_config(|c| {
            c.apply_spend_policy_patch(CoreSpendPatch { enabled: Some(false), daily_limit_micro_usd: Some(1_000_000), per_call_limit_micro_usd: Some(10_000), ..Default::default() });
            c.door_paused = true; c.private_words = "Acme".into(); c.wallet_terms_version = 1;
            c.wallet_terms_accepted_at = Some("2026-12-05T00:00:00Z".into()); c.completed_coding_agent_quickstart = true;
        });
        rt.restore_settings().unwrap();
        let r = rt.door_state.config();
        assert_eq!((&r.spend_policy, r.wallet_terms_version, &r.wallet_terms_accepted_at), (&chosen.spend_policy, chosen.wallet_terms_version, &chosen.wallet_terms_accepted_at));
        assert!(r.completed_coding_agent_quickstart && !r.firewall_snapshot.spend_guard_enabled && !r.door_paused && r.private_words.is_empty());
        assert_eq!(CloakConfig::load_or_default(&rt.config_path()), r);
    }

    #[test]
    fn a_chat_keeps_its_tor_identity_until_it_changes_provider_or_is_forgotten() {
        let (_tmp, rt) = test_rt("identity");
        let first = rt.chat_identity("a", DoorRoute::Venice).unwrap();
        assert_eq!((first.len(), rt.chat_identity("a", DoorRoute::Venice).unwrap().as_str()), (64, first.as_str()));
        assert_ne!(rt.chat_identity("b", DoorRoute::Venice).unwrap(), first);
        let boundless = rt.chat_identity("a", DoorRoute::Tempo).unwrap();
        assert!(boundless != first && rt.chat_identity("a", DoorRoute::Tempo).unwrap() == boundless && rt.chat_identity("a", DoorRoute::Venice).unwrap() != boundless);
        let kept = rt.chat_identity("a", DoorRoute::Venice).unwrap();
        rt.forget_chat_identity("a");
        assert_ne!(rt.chat_identity("a", DoorRoute::Venice).unwrap(), kept);
    }

    #[tokio::test]
    async fn live_cloak_door_server_enforces_auth_secret_shield_and_pause() {
        let (_tmp, rt) = test_rt("door");
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|f| f.local_addr()).unwrap().port();
        rt.door_state.update_config(|c| c.door_port = port);
        assert!(rt.turn_door(true).await && rt.door() == DoorStateDto::Open { port });
        let check = verify_door_connection(port, None).await;
        assert!(check.ok && check.status_code == 200);
        assert_eq!(send_raw_http(port, &format!("POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")).await.0, 401);
        let created = rt.create_connected_app_internal("Test Agent".into()).unwrap();
        let payload = format!(r#"{{"model":"cloak-local","messages":[{{"role":"user","content":"use {LEAKED_SECRET}"}}]}}"#);
        let auth_req = format!("POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", created.one_time_api_key, payload.len());
        let (status, resp_body) = send_raw_http(port, &auth_req).await;
        assert!(status == 400 && !resp_body.contains(LEAKED_SECRET));
        let act = rt.merged_recent_activity();
        assert!(act.len() == 1 && act[0].status == "blocked" && !act[0].redacted_wire_preview.contains(LEAKED_SECRET));
        rt.door_state.update_config(|c| c.door_paused = true);
        assert_eq!(send_raw_http(port, &auth_req).await.0, 503);
        assert!(rt.turn_door(false).await && rt.door() == DoorStateDto::Closed);
    }

    #[test]
    fn resetting_a_quarantined_ledger_keeps_the_backup_and_starts_empty() {
        let tmp = TempDirGuard::new("ledger-reset");
        let (data_dir, home_dir, unreadable) = (tmp.path().join("data"), tmp.path().join("home"), br#"{"receipts":[{"id":"half a ledger"#);
        fs::create_dir_all(&data_dir).unwrap(); fs::write(data_dir.join("spend-ledger.json"), unreadable).unwrap();
        let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
        let q = rt.snapshot().spend_snapshot;
        let backup = rt.door_state.quarantined_spend_ledger().expect("kept");
        assert!(q.corrupt_ledger_reason.is_some() && q.quarantined_file.as_deref() == backup.file_name().and_then(|n| n.to_str()));
        rt.door_state.clear_spend_receipts();
        assert!(rt.snapshot().spend_snapshot.corrupt_ledger_reason.is_some());
        rt.door_state.recover_corrupt_spend_ledger(0);
        let r = rt.snapshot().spend_snapshot;
        assert_eq!((fs::read(&backup).unwrap().as_slice(), rt.door_state.quarantined_spend_ledger(), &r.corrupt_ledger_reason, &r.quarantined_file, r.recent_receipts.len()), (unreadable.as_slice(), None, &None, &None, 0));
        assert_eq!((r.spent_today_micro_usd, r.reserved_micro_usd, r.spent_this_month_micro_usd, r.reserved_this_month_micro_usd), (0, 0, 0, 0));
        drop(rt);
        let sp = CloakRuntime::open_in_dir(data_dir, home_dir).snapshot().spend_snapshot;
        assert_eq!((sp.corrupt_ledger_reason, sp.recent_receipts.len(), sp.spent_today_micro_usd, fs::read(&backup).unwrap().as_slice()), (None, 0, 0, unreadable.as_slice()));
    }

    #[test]
    fn attached_files_never_reach_a_cloud_provider() {
        let file = ChatAttachment { name: "deploy.env".into(), text: format!("TOKEN={LEAKED_SECRET}"), truncated: false, kind: ChatAttachmentKind::Text, detail: None, image_data_base64: None, image_mime_type: None };
        let image = ChatAttachment { name: "photo.png".into(), text: String::new(), truncated: false, kind: ChatAttachmentKind::Image, detail: Some("1×1".into()), image_data_base64: Some("iVBORw0KGgo=".into()), image_mime_type: Some("image/png".into()) };
        let attached_now = ChatTurnRequest { history: Vec::new(), attachments: vec![file.clone()], ..cloud_turn_with_secret_in_history(true) };
        let mut attached_earlier = cloud_turn_with_secret_in_history(true);
        attached_earlier.history[1].attachments = vec![file];
        let attached_image = ChatTurnRequest { history: Vec::new(), attachments: vec![image.clone()], ..cloud_turn_with_secret_in_history(true) };
        for req in [&attached_now, &attached_earlier, &attached_image] {
            assert!(!attachments_stay_local(req) && attachments_stay_local(&ChatTurnRequest { route: DoorRoute::Local, ..req.clone() }));
        }
        assert!(attachments_stay_local(&cloud_turn_with_secret_in_history(true)));
        let lm = local_chat_messages(None, None, &[], "What is this?", std::slice::from_ref(&image));
        let p = lm[0]["content"].as_array().unwrap();
        assert_eq!((lm.len(), p.len(), p[1]["type"].as_str(), p[1]["image_url"]["url"].as_str()), (1, 2, Some("image_url"), Some("data:image/png;base64,iVBORw0KGgo=")));
        assert!(scrub_with_cloak_core(&chat_scan_text(&attached_now.prompt, &attached_now.attachments, None, &[]), true, "").secret_count > 0);
    }

    #[tokio::test]
    async fn active_project_terms_mask_on_cloud_while_local_notes_and_memory_stay_local() {
        let (tmp, rt) = test_rt_arc("project-cloud-isolation");
        let (data_dir, pid, now) = (tmp.path().join("data"), Uuid::new_v4(), Utc::now());
        let mdir = local_memory::memories_dir(&data_dir);
        fs::create_dir_all(&mdir).unwrap();
        fs::write(mdir.join("USER.md"), "Private local user bio: SECRET_BIO_TOKEN").unwrap();
        fs::write(mdir.join("MEMORY.md"), "Private local memory: SECRET_MEM_TOKEN").unwrap();
        rt.door_state.update_config(|c| {
            c.local_use_memory = true; c.local_share_machine_info = true; c.active_project_id = Some(pid);
            c.project_profiles.push(cloak_core::ProjectProfile {
                id: pid, name: "Apollo".into(), approved_folders: Vec::new(), private_terms: "OrionCodename".into(), route: cloak_core::ProjectRoutePreference::KeepCurrent,
                door_model_override: String::new(), local_notes: "Strictly local project note: SECRET_NOTE_TOKEN".into(),
                escalation_policy: cloak_core::EscalationPolicy::default(), allowed_providers: Vec::new(), allowed_hosts: Vec::new(),
                retention_requirement: cloak_core::RetentionRequirement::default(), max_task_cost_micro_usd: None,
                pinned_model_ids: std::collections::BTreeMap::new(), created_at: now, updated_at: now,
            });
        });
        let cfg = rt.door_state.config();
        let req = ChatTurnRequest { prompt: "Summarize OrionCodename progress.".into(), history: Vec::new(), use_rag: false, ..cloud_turn_with_secret_in_history(false) };
        let wire = String::from_utf8_lossy(&prep_cloud(&rt, &req, &cfg).await.body).into_owned();
        for f in ["OrionCodename", "SECRET_NOTE_TOKEN", "SECRET_BIO_TOKEN", "SECRET_MEM_TOKEN"] { assert!(!wire.contains(f)); }
        let local_ctx = local_memory::build_local_context_prefix(&data_dir, &cfg).unwrap();
        for e in ["SECRET_NOTE_TOKEN", "SECRET_BIO_TOKEN", "SECRET_MEM_TOKEN"] { assert!(local_ctx.contains(e)); }
    }

    #[test]
    fn tray_pinned_app_cloud_resolves_fallback_and_asks_for_a_provider() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::AnonCloud); cfg.smart_auto_failover = false;
        let mut policy = ConnectedAppPolicy { route: Some(DoorRoute::Near), local_only: false, ..Default::default() };
        assert!(matches!(pinned_app_cloud(&policy, &cfg, &[]), PinnedAppCloud::ChooseProvider { providers } if providers.contains(&DoorRoute::Zkapi) && !providers.contains(&DoorRoute::Near)));
        policy.allowed_alternatives = vec![DoorRoute::Zkapi];
        assert_eq!(pinned_app_cloud(&policy, &cfg, &[]), PinnedAppCloud::Switch { enabled: true, can_switch: true, detail: "zkAPI instead".into() });
    }

    #[test]
    fn secret_in_earlier_messages_blocks_cloud_turn_before_send() {
        let req = cloud_turn_with_secret_in_history(false);
        let hist = recent_history(&req.history);
        let scan = scrub_with_cloak_core(&chat_scan_text(&req.prompt, &req.attachments, None, hist), true, "");
        assert!(hist.len() == 2 && scan.secret_count > 0 && blocks_before_send(&req, true, scan.secret_count));
    }

    #[test]
    fn scrub_and_send_removes_secrets_from_earlier_messages() {
        let req = cloud_turn_with_secret_in_history(true);
        let hist = recent_history(&req.history);
        let scan = scrub_with_cloak_core(&chat_scan_text(&req.prompt, &req.attachments, None, hist), true, "");
        assert!(scan.secret_count > 0 && !blocks_before_send(&req, true, scan.secret_count));
        let msgs = cloud_chat_messages(None, hist, &req.prompt, req.allow_scrub_and_send && scan.secret_count > 0);
        assert_eq!(msgs.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["user", "assistant", "user"]);
        assert_eq!((msgs[1]["content"].as_str(), msgs[2]["content"].as_str(), serde_json::to_string(&msgs).unwrap().contains(LEAKED_SECRET)), (Some("The release is deployed."), Some(req.prompt.as_str()), false));
    }

    #[test]
    fn response_effort_reaches_only_models_that_read_it() {
        let msgs = [json!({ "role": "user", "content": "Hi" })];
        let bi = local_request_body("Qwen 3.5 4B (Fast + Vision)", &msgs, ResponseEffort::High, true);
        assert!(bi["chat_template_kwargs"]["reasoning_effort"] == "high" && bi.get("reasoning_effort").is_none());
        let out = local_request_body("gpt-oss:20b", &msgs, ResponseEffort::Low, false);
        assert!(out["reasoning_effort"] == "low" && out.get("chat_template_kwargs").is_none());
        assert_eq!(local_request_body("SmolLM2 360M Instruct", &msgs, ResponseEffort::High, true), json!({ "model": "SmolLM2 360M Instruct", "messages": msgs, "stream": true }));
    }

    #[tokio::test]
    async fn reviewed_request_goes_out_only_as_reviewed() {
        let (_tmp, rt) = test_rt_arc("review");
        let cfg = rt.door_state.config();
        let req = ChatTurnRequest { prompt: "Email dev@acme.example about the release.".into(), ..cloud_turn_with_secret_in_history(true) };
        let (review, sending) = (prep_cloud(&rt, &req, &cfg).await, prep_cloud(&rt, &req, &cfg).await);
        assert_eq!((&sending.body, &sending.fingerprint, protected_prompt(&review.body).as_ref()), (&review.body, &review.fingerprint, Some(&review.sent.message)));
        assert!(!review.sent.message.contains("dev@acme.example") && review.sent.secrets_scrubbed > 0);
        let earlier = protected_earlier(&review.body).unwrap();
        assert!(earlier.len() == 2 && earlier.iter().all(|m| !m.content.contains(LEAKED_SECRET)));
        let reviewed = ChatTurnRequest { reviewed: Some(review.fingerprint.clone()), ..req.clone() };
        assert!(matches_review(&reviewed, &sending) && matches_review(&req, &sending));
        let edited = ChatTurnRequest { prompt: "Email ops@acme.example instead.".into(), ..reviewed.clone() };
        assert!(!matches_review(&edited, &prep_cloud(&rt, &edited, &cfg).await));
        let mut over_tor = cfg.clone(); over_tor.firewall_snapshot.near_tor = !cfg.firewall_snapshot.near_tor;
        assert!(!matches_review(&reviewed, &prep_cloud(&rt, &reviewed, &over_tor).await));

        let mut on_venice = ChatTurnRequest { route: DoorRoute::Venice, wording: TurnWording::Original, ..req.clone() };
        on_venice.history[1].content = "Deployed. I told dev@acme.example.".into();
        let v_rev = prep_cloud(&rt, &on_venice, &cfg).await;
        let carried = ChatTurnRequest { route: DoorRoute::Tempo, reviewed: Some(v_rev.fingerprint.clone()), ..on_venice };
        let to_b = prep_cloud(&rt, &carried, &cfg).await;
        let earlier = protected_earlier(&to_b.body).unwrap();
        assert!(earlier.len() == 2 && earlier.iter().all(|m| !m.content.contains(LEAKED_SECRET) && !m.content.contains("dev@acme.example")) && !matches_review(&carried, &to_b));

        let by_key = ChatTurnRequest { route: DoorRoute::Venice, wording: TurnWording::Original, pays: Some(VenicePays::Key), ..req };
        let key_rev = prep_cloud(&rt, &by_key, &cfg).await;
        let by_wallet = ChatTurnRequest { pays: Some(VenicePays::Wallet), reviewed: Some(key_rev.fingerprint.clone()), ..by_key.clone() };
        let wallet_s = prep_cloud(&rt, &by_wallet, &cfg).await;
        assert_eq!((key_rev.pays, wallet_s.pays, &wallet_s.body, matches_review(&by_wallet, &wallet_s)), (VenicePays::Key, VenicePays::Wallet, &key_rev.body, false));
        let unchosen = ChatTurnRequest { pays: None, ..by_key };
        let mut keyed = cfg.clone(); keyed.venice_pays = VenicePays::Key;
        assert_eq!((prep_cloud(&rt, &unchosen, &cfg).await.pays, prep_cloud(&rt, &unchosen, &keyed).await.pays), (VenicePays::Wallet, VenicePays::Key));
        let mut local_only = cfg; local_only.set_security_profile(SecurityProfile::LocalOnly);
        assert!(matches!(prepare_turn(&by_wallet, &local_only, &rt).await, Err(AppError::SecurityProfileBlocked(_))));
    }

    #[tokio::test]
    async fn a_route_that_rewords_sends_only_the_reworded_text_or_what_the_person_chose() {
        let (_tmp, rt) = test_rt_arc("wording");
        let cfg = rt.door_state.config();
        assert_ne!(cfg.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Off);
        let turn = |route, wording| ChatTurnRequest { route, prompt: "Could you please summarise the Bluefinch launch plan?".into(), wording, history: Vec::new(), ..cloud_turn_with_secret_in_history(false) };
        let reworded = || TurnWording::Reworded { text: "Summarise the launch plan.".into() };
        let sent = async |req: &ChatTurnRequest, cfg: &CloakConfig| -> Result<SentRequestDto, AppError> {
            let p = prepare_turn(req, cfg, &rt).await?;
            match prepare_cloud_request(req, cfg, &p, &rt.neural_pii)? {
                CloudPrepareOutcome::Ready(c) => Ok(c.sent),
                CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => Err(AppError::SecurityProfileBlocked(message)),
            }
        };
        for route in [DoorRoute::Zkapi, DoorRoute::Tempo, DoorRoute::Venice] {
            assert!(sent(&turn(route, TurnWording::AsWritten), &cfg).await.is_err() && sent(&turn(route, TurnWording::Reworded { text: " \n".into() }), &cfg).await.is_err());
            let (out, orig) = (sent(&turn(route, reworded()), &cfg).await.unwrap(), sent(&turn(route, TurnWording::Original), &cfg).await.unwrap());
            assert!(out.message == "Summarise the launch plan." && out.rewritten_locally && orig.message.contains("Bluefinch") && !orig.rewritten_locally);
        }
        let mut never = cfg.clone(); never.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Off;
        assert!(sent(&turn(DoorRoute::Venice, TurnWording::AsWritten), &never).await.unwrap().message.contains("Bluefinch") && sent(&turn(DoorRoute::Near, TurnWording::AsWritten), &cfg).await.is_ok());
        let mut later = turn(DoorRoute::Zkapi, reworded());
        later.history = vec![mk_msg(ChatRole::User, "Tell me about Bluefinch, my codename.", Some("Describe the project.")), mk_msg(ChatRole::Assistant, "It is a project.", None)];
        let wire = String::from_utf8_lossy(&prep_cloud(&rt, &later, &cfg).await.body).into_owned();
        assert!(wire.contains("Describe the project.") && !wire.contains("Bluefinch"));
    }

    #[tokio::test]
    async fn the_zkapi_only_lock_refuses_every_way_to_send_as_written() {
        let (_tmp, rt) = test_rt_arc("wording-lock");
        let mut locked = rt.door_state.config();
        locked.set_security_profile(SecurityProfile::AnonCloud); locked.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Off;
        let turn = |wording| ChatTurnRequest { route: DoorRoute::Zkapi, prompt: "Summarise the Bluefinch launch plan.".into(), wording, history: Vec::new(), ..cloud_turn_with_secret_in_history(false) };
        for w in [TurnWording::AsWritten, TurnWording::Original] { assert!(matches!(prepare_turn(&turn(w), &locked, &rt).await, Err(AppError::SecurityProfileBlocked(_)))); }
        assert_eq!(prepare_turn(&turn(TurnWording::Reworded { text: "Summarise the launch plan.".into() }), &locked, &rt).await.unwrap().prompt, "Summarise the launch plan.");
    }

    #[tokio::test]
    async fn continued_chat_sends_no_local_notes() {
        let (tmp, rt) = test_rt_arc("continued");
        let notes_dir = tmp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap(); fs::write(notes_dir.join("launch.md"), "The launch codename is Bluefinch.\n").unwrap();
        rt.add_rag_folder_internal(notes_dir.to_str().unwrap()).unwrap();
        let cfg = rt.door_state.config();
        let req = ChatTurnRequest { prompt: "What is the launch codename?".into(), history: Vec::new(), use_rag: true, ..cloud_turn_with_secret_in_history(false) };
        let with_notes = prep_cloud(&rt, &req, &cfg).await;
        assert!(with_notes.sent.note_files.is_empty() && !String::from_utf8_lossy(&with_notes.body).contains("Bluefinch"));
        let cont = prep_cloud(&rt, &ChatTurnRequest { continued: true, ..req }, &cfg).await;
        assert!(cont.sent.note_files.is_empty() && !String::from_utf8_lossy(&cont.body).contains("Bluefinch"));
    }

    #[test]
    fn phase2_local_server_rejects_non_loopback_and_persists_valid_loopback() {
        let (_tmp, rt) = test_rt("local-srv");
        assert!(rt.set_local_server_internal(Some("http://192.168.1.44:11434".into()), None).is_err());
        let snap = rt.set_local_server_internal(Some("http://127.0.0.1:11434".into()), Some("qwen3:8b".into())).unwrap();
        assert_eq!((snap.default_model.as_str(), rt.provider_credentials_status().unwrap().active_local_server_url.as_deref()), ("qwen3:8b", Some("http://127.0.0.1:11434")));
    }

    #[tokio::test]
    async fn local_ai_answers_from_the_chosen_server_or_the_built_in_model_alone() {
        let tmp = TempDirGuard::new("local-choice");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
        let snap = rt.set_local_server_internal(None, Some("Inkling 2 Mini".into())).unwrap();
        assert_eq!((snap.local_server_url, snap.default_model.as_str(), rt.provider_credentials_status().unwrap().active_local_server_url), (None, "Inkling 2 Mini", None));
        assert_eq!(dispatch_local_loopback(&rt, &rt.door_state.config(), "Inkling 2 Mini", &[], 0, |_| {}).await.failure, Some(ChatTurnFailure::NotSent));
        rt.set_local_server_internal(Some("http://127.0.0.1:11434".into()), Some("qwen3:8b".into())).unwrap();
        drop(rt);
        assert_eq!(CloakRuntime::open_in_dir(data_dir, home_dir).snapshot().local_server_url.as_deref(), Some("http://127.0.0.1:11434"));
    }

    #[tokio::test]
    async fn the_tor_switch_picks_the_sealed_vm_or_the_helper_and_never_both() {
        use cloak_door::{SENDER_FRAME_ANSWER, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame, write_wire_frame};
        use std::sync::atomic::AtomicUsize;
        let (_tmp, rt) = test_rt("sender-route");
        rt.door_state.update_config(|c| c.firewall_snapshot.token_tor = true);
        assert_eq!((rt.ensure_sender_client().await.err().unwrap().to_string().as_str(), rt.helper.lock().await.is_none()), (START_CLOAK_WORDS, true));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                write_wire_frame(&mut s, SENDER_FRAME_TURN, &[]).unwrap();
                if let Some((SENDER_FRAME_REQUEST, _)) = read_wire_frame(&mut s).unwrap() { write_wire_frame(&mut s, SENDER_FRAME_ANSWER, br#"{"ok":{"models":[]}}"#).unwrap(); }
            }
        });
        let (opened, counted) = { let a = Arc::new(AtomicUsize::new(0)); (Arc::clone(&a), a) };
        let vm = Arc::new(SenderSidecarClient::with_opener(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(cloak_door::PayConnection { stream: Box::new(std::net::TcpStream::connect(addr).map_err(|_| cloak_door::cloak_stopped())?), hang_up: Box::new(|| {}) })
        })));
        rt.composite_upstream.set_vm_sender_client(Some(Arc::clone(&vm)));
        let s1 = rt.ensure_sender_client().await.unwrap();
        s1.list_boundless_models().await.unwrap();
        assert!(Arc::ptr_eq(&s1, &vm) && opened.load(Ordering::SeqCst) == 1 && rt.helper.lock().await.is_none());

        let helper = Arc::new(SenderSidecarClient::connect_tcp(addr).unwrap());
        *rt.helper.lock().await = Some((Arc::clone(&helper), None));
        rt.door_state.update_config(|c| c.firewall_snapshot.token_tor = false);
        let s2 = rt.ensure_sender_client().await.unwrap();
        s2.list_boundless_models().await.unwrap();
        assert!(Arc::ptr_eq(&s2, &helper) && opened.load(Ordering::SeqCst) == 1);
        for p in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] { rt.door_state.update_config(|c| c.set_security_profile(p)); assert!(rt.helper_sender().await.is_err()); }
        rt.door_state.update_config(|c| { c.set_security_profile(SecurityProfile::PrivateCloud); c.firewall_snapshot.token_tor = true; });
        assert!(Arc::ptr_eq(&rt.helper_sender().await.unwrap(), &helper));
    }

    #[test]
    fn phase2_rag_indexes_obsidian_notes_searches_and_skips_secrets() {
        let (tmp, rt) = test_rt("rag");
        let notes_dir = tmp.path().join("vault");
        fs::create_dir_all(&notes_dir).unwrap();
        fs::write(notes_dir.join("privacy-architecture.md"), "---\ntitle: Privacy Gateway Design\ntags: [cloak, security]\n---\n\nSee [[Threat Model]] and #local-first.\nCloak Incognito enforces fail-closed zero-width secret detection.\n").unwrap();
        fs::write(notes_dir.join(".env"), "OPENAI_API_KEY=sk-proj-secret1234567890123456").unwrap();
        let folder = rt.add_rag_folder_internal(notes_dir.to_str().unwrap()).unwrap();
        assert!(folder.file_count == 1 && folder.chunk_count >= 1 && folder.tag_count >= 2 && folder.wikilink_count >= 1);
        let hits = rt.search_rag_scoped("zero-width secret detection", 5, None).unwrap();
        assert_eq!((hits.len(), hits[0].relative_path.as_str(), hits[0].citation.starts_with('L')), (1, "privacy-architecture.md", true));
        assert!(rt.search_rag_scoped("OPENAI_API_KEY", 5, None).unwrap().is_empty());
        assert!(rt.remove_rag_folder_internal(&folder.id).unwrap() && rt.list_rag_folders_internal().unwrap().is_empty());
    }

    #[test]
    fn phase2_credentials_create_wallet_and_roundtrip_cloakvault_without_leaking_secrets() {
        let tmp = TempDirGuard::new("vault");
        let (data_a, data_b, home, export_file) = (tmp.path().join("data-a"), tmp.path().join("data-b"), tmp.path().join("home"), tmp.path().join("backup.cloakvault"));
        let rt_a = CloakRuntime::open_in_dir(data_a.clone(), home.clone());
        {
            let mut g = rt_a.credentials.lock().unwrap();
            g.set_near_api_key(Some("near-secret-test-key-0001".into())).unwrap();
            g.set_venice_api_key(Some("venice-secret-test-key-0002".into())).unwrap();
            let w = g.create_wallet(WalletKind::Tempo, "Primary Tempo").unwrap();
            assert!(w.address.starts_with("0x") && w.address.len() == 42 && g.export_cloakvault_with_rounds("correct-horse-battery-staple!", &export_file, 100_000).unwrap().entry_count == 1);
        }
        let enc = String::from_utf8_lossy(&fs::read(data_a.join("credentials.enc")).unwrap()).into_owned();
        let st = rt_a.provider_credentials_status().unwrap();
        assert!(!enc.contains("near-secret-test-key-0001") && !enc.contains("venice-secret-test-key-0002") && st.has_near_key && st.has_venice_key);
        let inspected = EncryptedCredentialStore::inspect_cloakvault(&export_file, "correct-horse-battery-staple!").unwrap();
        let imp = CloakRuntime::open_in_dir(data_b, home).credentials.lock().unwrap().import_cloakvault(&export_file, "correct-horse-battery-staple!").unwrap();
        assert_eq!((inspected.entries.len(), imp.imported_count, imp.wallets.len(), &imp.wallets[0].address), (1, 1, 1, &inspected.entries[0].address));
    }

    #[test]
    fn contract_serializes_canonical_camel_case_json() {
        let (_tmp, rt) = test_rt("json");
        let (j, sj) = (serde_json::to_value(rt.snapshot()).unwrap(), serde_json::to_value(rt.provider_credentials_status().unwrap()).unwrap());
        assert_eq!((&j["securityProfile"], &j["firewallLevel"], &j["doorPort"], &j["defaultRoute"]), (&json!("privateCloud"), &json!("standard"), &json!(8742), &json!("local")));
        assert_eq!((&j["firewallSnapshot"]["rewriteMode"], &j["firewallSnapshot"]["tripwireHud"], &j["firewallSnapshot"]["neuralPiiFailurePolicyIsBlock"], &j["spendPolicy"]["dailyLimitMicroUsd"]), (&json!("review"), &json!(true), &json!(true), &json!(5_000_000)));
        assert_eq!((&sj["hasNearKey"], &sj["hasVeniceKey"]), (&json!(false), &json!(false)));
    }

    #[tokio::test]
    async fn phase3_wallet_balances_respect_security_profile_and_attach_addresses() {
        use cloak_core::ChainId;
        let (_tmp, rt) = test_rt("balances");
        let (arc_a, base_a, tempo_a) = {
            let mut c = rt.credentials.lock().unwrap();
            (c.create_wallet(WalletKind::Arc, "Arc Wallet").unwrap().address, c.create_wallet(WalletKind::Venice, "Base Wallet").unwrap().address, c.create_wallet(WalletKind::Tempo, "Tempo Wallet").unwrap().address)
        };
        let pc = rt.compute_wallet_balances().await.unwrap();
        assert!(!pc.is_eth_only && pc.total_formatted_usd == "$0.00" && pc.chains.len() == 4);
        for (i, (id, addr)) in [(ChainId::Arc, Some(arc_a.as_str())), (ChainId::Base, Some(base_a.as_str())), (ChainId::Tempo, Some(tempo_a.as_str())), (ChainId::Ethereum, None)].into_iter().enumerate() {
            assert_eq!((pc.chains[i].row.id, pc.chains[i].address.as_deref()), (id, addr));
        }
        let pj = serde_json::to_value(&pc).unwrap();
        assert_eq!((&pj["totalFormattedUsd"], &pj["isEthOnly"], &pj["isLowBalance"], &pj["exceedsBetaGuidance"], &pj["chains"][0]["id"], &pj["chains"][0]["assetLabel"]), (&json!("$0.00"), &json!(false), &json!(false), &json!(false), &json!("arc"), &json!("USDC")));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::AnonCloud));
        let anon = rt.compute_wallet_balances().await.unwrap();
        assert!(anon.is_eth_only && anon.chains.len() == 1 && anon.chains[0].row.id == ChainId::Ethereum);
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let local = rt.compute_wallet_balances().await.unwrap();
        assert!(local.chains.is_empty() && local.total_formatted_usd == "$0.00");
    }

    #[tokio::test]
    async fn phase3_bridge_enforces_fail_closed_policy_and_never_leaks_keys() {
        let (_tmp, rt) = test_rt("bridge-policy");
        let q = |origin, destination, custom_recipient| BridgeQuoteRequestDto { origin, destination, amount_text: "5".into(), custom_recipient };
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::AnonCloud));
        assert!(matches!(rt.quote_chain_bridge_internal(q(BridgeAsset::ArcUsdc, BridgeAsset::BaseUsdc, None)).await, Err(AppError::SecurityProfileBlocked(_))));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::PrivateCloud));
        assert!(matches!(rt.quote_chain_bridge_internal(q(BridgeAsset::BaseUsdc, BridgeAsset::BaseUsdc, None)).await, Err(AppError::InvalidInput(_))));
        assert!(matches!(rt.quote_chain_bridge_internal(q(BridgeAsset::ArcUsdc, BridgeAsset::BaseUsdc, Some("not-an-evm-address".into()))).await, Err(AppError::InvalidInput(_))));
        let exec = BridgeExecuteRequestDto { request_id: "0x11223344556677889900aabbccddeeff".into(), quote: q(BridgeAsset::ArcUsdc, BridgeAsset::BaseUsdc, None) };
        assert!(matches!(rt.preflight_chain_bridge_prompt(&exec), Err(AppError::InvalidInput(_))));
        rt.door_state.update_config(|c| {
            c.wallet_terms_version = cloak_core::CURRENT_WALLET_TERMS_VERSION;
            c.wallet_terms_accepted_at = Some("2026-12-14T00:00:00Z".into());
        });
        assert!(matches!(rt.preflight_chain_bridge_prompt(&exec), Err(AppError::Bridge(_))));
        assert!(matches!(rt.execute_chain_bridge_internal(exec).await, Err(AppError::Bridge(_))) && rt.list_bridge_transfers_internal().unwrap().is_empty());
    }

    #[test]
    fn phase3_gguf_catalog_and_managed_llama_status_serialize_canonical_contract() {
        let (_tmp, rt) = test_rt("gguf");
        let cat = rt.list_gguf_catalog_internal().unwrap();
        let ids: Vec<&str> = cat.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!((cat.models.len(), cat.models.iter().filter(|m| m.role != "specialist").count(), cat.models.iter().filter(|m| m.role == "specialist").count()), (17, 12, 5));
        for id in ["nvidia-nemotron-3.5-decision-8b-nvfp4", "qwen3-4b", "qwen4-35b-a3b-ud-q3", "inkling-2-mini-2.6", "deepseek-v41-flash-1214-iq1m", "inkling-mini-cyber-iq4", "inkling-mini-cyber-q6k", "deepseek-v41-flash-1214-iq1s"] { assert!(ids.contains(&id)); }
        let nemotron = cat.models.iter().find(|m| m.id == "nvidia-nemotron-3.5-decision-8b-nvfp4").unwrap();
        assert_eq!((nemotron.catalog_category.as_str(), nemotron.engine.as_str()), ("fastDecisions", "vllm/sglang"));
        assert!(nemotron.external_runtime_note.as_deref().is_some_and(|n| n.contains("Blackwell") && n.contains("/v1/systemone")));
        let dsv4 = cat.models.iter().find(|m| m.id == "deepseek-v41-flash-1214-iq1s").unwrap();
        assert_eq!(dsv4.needs_memory_gb, 64);
        assert!(dsv4.capabilities.iter().any(|c| c == "Thinking depth") && !dsv4.capabilities.iter().any(|c| c == "Cybersecurity"));
        assert!(!rt.snapshot().orbio_tor, "Orbio must default to direct HTTPS (orbio_tor = false)");
        let cj = serde_json::to_value(&cat).unwrap();
        assert!(cj["gpuBackend"].is_string() && cj["modelsDir"].is_string() && cj["llamaServerAvailable"].is_boolean());
        assert_eq!((&cj["models"][0]["recommended"], &cj["models"][0]["hasVisionMmproj"], cj["models"][0]["sha256Prefix"].is_string()), (&json!(true), &json!(true), true));
        let lst = rt.managed_llama_status_dto(rt.managed_llama.status());
        let lj = serde_json::to_value(&lst).unwrap();
        assert!(!lst.running && lj["running"] == false && lj["gpuBackend"].is_string() && lj["summary"].is_string() && rt.delete_gguf_model_internal("../escape").is_err());
    }

    #[test]
    fn phase3_runtime_status_and_hyperv_vm_enforce_invariants_and_fail_closed() {
        let (_tmp, rt) = test_rt("phase3");
        let st = rt.phase3_runtime_status();
        let sj = serde_json::to_value(&st).unwrap();
        assert!(st.cover_traffic_locked_on && st.cover_target_count >= 50 && st.hyperv_preflight.nicless_guaranteed == cfg!(windows) && !st.zkapi_ready && st.zkapi_supported == cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current()));
        assert_eq!((&sj["coverTrafficLockedOn"], &sj["zkapiReady"], &sj["zkapiSupported"], &sj["hypervPreflight"]["niclessGuaranteed"], sj["hypervPreflight"]["checks"].is_array()), (&json!(true), &json!(false), &json!(st.zkapi_supported), &json!(cfg!(windows)), true));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        assert!(matches!(rt.start_tor_daemon_internal(), Err(AppError::SecurityProfileBlocked(_))) && matches!(rt.start_zkapi_vm_internal(), Err(AppError::SecurityProfileBlocked(_))));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::PrivateCloud));
        assert!(rt.start_zkapi_vm_internal().is_err());
        #[cfg(not(target_os = "linux"))]
        assert_eq!((rt.hyperv_supervisor.status().vm_id, rt.hyperv_supervisor.status().stop_reason, rt.phase3_runtime_status().vm_stop.unwrap().start_again), (None, Some(cloak_core::control::Reason::PartMissing), false));
    }
    #[test]
    fn corrupt_config_secret_backing_route_blocked_and_chat_spend_guardrails() {
        let dir = TempDirGuard::new("security-invariants");
        let (data, home) = (dir.path().join("data"), dir.path().join("home"));
        fs::create_dir_all(&data).unwrap(); fs::write(data.join("config.json"), b"{broken json").unwrap();
        let rt = CloakRuntime::open_in_dir(data, home);
        let snap = rt.snapshot();
        assert!(snap.security_profile == SecurityProfile::LocalOnly && snap.config_load_error.is_some() && snap.quarantined_config_path.is_some() && snap.secret_backing.is_some());
        rt.door_state.update_config(|c| { c.acknowledge_corrupt_config(); c.set_security_profile(SecurityProfile::LocalOnly); c.default_route = DoorRoute::Venice; });
        let created = rt.create_connected_app_internal("Agent".into()).unwrap();
        assert!(created.app.route_blocked && created.app.effective_route == DoorRoute::Venice);
        rt.door_state.update_config(|c| { c.set_security_profile(SecurityProfile::PrivateCloud); c.spend_policy.daily_limit_micro_usd = 10_000; });
        let req = ChatTurnRequest { turn_id: Uuid::new_v4(), chat_id: "c1".into(), route: DoorRoute::Venice, model: "llama".into(), prompt: "hi".into(), history: vec![], attachments: vec![], pays: Some(VenicePays::Wallet), wording: TurnWording::Original, reviewed: None, allow_scrub_and_send: false, allow_degraded_neural: false, use_rag: false, continued: false, local_server_url: None, omit_local_context: false };
        assert!(authorize_chat_spend(&rt, &rt.door_state.config(), &req, VenicePays::Wallet, 64).is_err());
    }

    #[test]
    fn locked_credentials_are_exposed_in_snapshot_and_recover_via_try_unlock() {
        let dir = TempDirGuard::new("locked-creds");
        let (data, home) = (dir.path().join("data"), dir.path().join("home"));
        fs::create_dir_all(&data).unwrap();
        let cred_path = data.join("credentials.enc");
        {
            let mut seeded = EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data)).unwrap();
            seeded.set_near_api_key(Some("near-unlock-test-key".into())).unwrap();
            seeded.create_wallet(WalletKind::Venice, "Base USDC").unwrap();
        }
        let valid_sealed = fs::read(&cred_path).unwrap();
        fs::write(&cred_path, b"corrupt-or-locked-at-startup").unwrap();

        let rt = CloakRuntime::open_in_dir(data, home);
        let snap = rt.snapshot();
        let cred_status = rt.provider_credentials_status().unwrap();
        assert!(snap.credentials_locked && snap.credentials_locked_reason.is_some());
        assert!(cred_status.credentials_locked && cred_status.credentials_locked_reason.is_some());
        assert!(!cred_status.has_near_key);

        fs::write(&cred_path, &valid_sealed).unwrap();
        assert!(rt.credentials.lock().unwrap().try_unlock().unwrap());
        let recovered_snap = rt.snapshot();
        let recovered_status = rt.provider_credentials_status().unwrap();
        assert!(!recovered_snap.credentials_locked && recovered_snap.credentials_locked_reason.is_none());
        assert!(!recovered_status.credentials_locked && recovered_status.has_near_key);
        assert_eq!(rt.credentials.lock().unwrap().list_wallets().len(), 1);
    }

    #[test]
    fn stale_tripwire_timeout_cannot_dismiss_newer_live_prompt() {
        let slot = Mutex::new(Some(TripwirePromptEvent { id: "prompt-new".into(), app_name: "Claude Code".into(), destination: "Direct Venice".into(), secret_kinds: vec!["OpenAI API Key".into()], can_reroute_local: true, timeout_seconds: 8 }));
        let (m, newer) = take_matching_tripwire(&slot, "prompt-old").unwrap();
        assert!(m.is_none() && newer);
        let (m, newer) = take_matching_tripwire(&slot, "prompt-new").unwrap();
        assert_eq!((m.unwrap().id.as_str(), newer), ("prompt-new", false));
    }

    #[test]
    fn stop_download_reserves_slot_until_cleanup_and_catalog_reports_active_downloads() {
        let (_tmp, rt) = test_rt("dl-slot");
        let (tx, mut rx) = oneshot::channel();
        rt.downloads.lock().unwrap().insert("qwen3-4b".into(), Some(tx));
        assert_eq!(rt.list_gguf_catalog_internal().unwrap().active_downloads, vec!["qwen3-4b"]);
        assert!(rt.is_downloading("qwen3-4b") && rt.stop_download("qwen3-4b", DownloadStop::Cancel).unwrap() && rx.try_recv().unwrap() == DownloadStop::Cancel);
        assert!(rt.is_downloading("qwen3-4b") && !rt.stop_download("qwen3-4b", DownloadStop::Cancel).unwrap());
    }

    #[test]
    fn linux_wayland_and_nvidia_webkit_dmabuf_guard() {
        for (st, wd, exp) in [(Some("wayland"), None, true), (Some("Wayland"), None, true), (Some("x11"), Some("wayland-0"), true), (Some("x11"), None, false), (None, Some("  "), false)] {
            assert_eq!(detect_wayland_from_env(st, wd), exp);
        }
        for (nv, wl, env, exp) in [(true, true, None, true), (true, true, Some(""), true), (true, true, Some("0"), false), (false, true, None, false), (true, false, None, false)] {
            assert_eq!(should_disable_webkit_dmabuf(nv, wl, env), exp);
        }
        let policy = cloak_core::LinuxSandboxPolicy::local_inference_worker("/usr/lib/Regents Cloak/llama-runtime", "/var/lib/cloak/models", None);
        let args = cloak_core::build_bwrap_args(&policy, Path::new("/usr/lib/Regents Cloak/llama-runtime/llama-server"), &[]).unwrap();
        let wrapper = render_linux_llama_bwrap_wrapper(Path::new("/usr/bin/bwrap"), &args, "/usr/lib/Regents Cloak/llama-runtime:/usr/lib/Regents Cloak/llama-runtime/vulkan");
        assert!(wrapper.contains("LD=\"$DEFAULT_LD${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}\"") && !wrapper.contains("${LD_LIBRARY_PATH:-$DEFAULT_LD}"));
    }

    #[test]
    fn linux_autostart_desktop_entry_enable_status_disable() {
        let dir = TempDirGuard::new("linux-autostart");
        let (xdg, home, exe) = (dir.path().join("xdg-config"), dir.path().join("home"), Path::new("/usr/bin/regents-cloak"));
        let path = linux_autostart_desktop_path(Some(&xdg), &home);
        assert!(path == xdg.join("autostart/sh.regents.cloak.desktop") && !path.exists() && set_linux_autostart_in(Some(&xdg), &home, exe, true).unwrap() && path.is_file());
        let content = fs::read_to_string(&path).unwrap();
        for needle in ["[Desktop Entry]", "Exec=\"/usr/bin/regents-cloak\" --background", "X-GNOME-Autostart-enabled=true"] { assert!(content.contains(needle)); }
        assert!(!set_linux_autostart_in(Some(&xdg), &home, exe, false).unwrap() && !path.exists() && linux_autostart_desktop_path(None, &home) == home.join(".config/autostart/sh.regents.cloak.desktop"));
    }

    #[test]
    fn command_wheel_and_os_memory_pressure_evict_idle_leases() {
        let (x, y) = clamped_wheel_origin(1735.0, 1410.0, 464, 464, 1728, 0, 2560, 1415, 12);
        assert!(command_wheel_shortcut().is_some() && x >= 1740 && y + 464 <= 1403 && clamped_wheel_origin(1000.0, 600.0, 464, 464, 0, 0, 1920, 1080, 12) == (768, 368));
        let (_tmp, rt) = test_rt("mem-pressure");
        let now = Instant::now();
        rt.memory_governor.acquire_heavy(cloak_core::HeavyModelKind::LocalChat, "qwen3-4b", 5_000_000_000, now);
        rt.memory_governor.release_heavy(cloak_core::HeavyModelKind::LocalChat, now);
        apply_memory_pressure(None, &rt, cloak_core::MemoryPressureLevel::Warning);
        let snap = rt.memory_governor.snapshot();
        assert_eq!((snap.active_heavy, snap.pressure_evictions), (None, 1));
        {
            let LeaseOutcome::Admitted(_guard, _) = HeavyLeaseGuard::try_acquire(Arc::clone(&rt.memory_governor), cloak_core::HeavyModelKind::Rewriter, "reword-2b", 2_000_000_000) else { panic!("expected rewriter lease admission"); };
            assert_eq!((rt.memory_governor.snapshot().active_heavy, rt.memory_governor.sweep_idle(Instant::now() + Duration::from_secs(600)).0), (Some(cloak_core::HeavyModelKind::Rewriter), None));
            // Oversized admission MUST fail closed and never construct a guard that drops the active lease.
            rt.memory_governor.set_memory_budget(4_000_000_000, 0, 0, 0);
            assert!(matches!(HeavyLeaseGuard::try_acquire(Arc::clone(&rt.memory_governor), cloak_core::HeavyModelKind::LocalChat, "huge-70b", 8_000_000_000), LeaseOutcome::Denied { .. }));
            assert!(matches!(AuxiliaryLeaseGuard::try_acquire(Arc::clone(&rt.memory_governor), cloak_core::AuxiliaryRuntimeKind::VisionProjector, 3_000_000_000, cloak_core::LeasePriority::ForegroundUser), LeaseOutcome::Denied { .. }));
            assert_eq!(rt.memory_governor.snapshot().active_heavy, Some(cloak_core::HeavyModelKind::Rewriter));
        }
        assert_eq!(rt.memory_governor.sweep_idle(Instant::now() + Duration::from_secs(600)).0, Some(cloak_core::HeavyModelKind::Rewriter));
    }

    #[test]
    fn model_switch_eviction_preserves_new_model_governor_reservation() {
        let (_tmp, rt) = test_rt("mem-switch");
        rt.memory_governor.set_memory_budget(6_000_000_000, 0, 0, 0);

        // Model A is loaded and becomes idle-resident.
        {
            let LeaseOutcome::Admitted(_guard_a, _) = HeavyLeaseGuard::try_acquire(
                Arc::clone(&rt.memory_governor),
                cloak_core::HeavyModelKind::LocalChat,
                "modelA",
                4_000_000_000,
            ) else {
                panic!("expected modelA admission");
            };
        }
        assert_eq!(rt.memory_governor.snapshot().active_heavy_model_id.as_deref(), Some("modelA"));

        // Switching to Model B evicts idle Model A; apply_eviction_plan MUST NOT erase Model B's slot.
        {
            let LeaseOutcome::Admitted(_guard_b, plan) = HeavyLeaseGuard::try_acquire(
                Arc::clone(&rt.memory_governor),
                cloak_core::HeavyModelKind::LocalChat,
                "modelB",
                4_000_000_000,
            ) else {
                panic!("expected modelB admission after evicting idle modelA");
            };
            assert!(
                plan.evict_model_reservations
                    .iter()
                    .any(|m| m.kind == cloak_core::HeavyModelKind::LocalChat && m.model_id == "modelA"),
                "expected modelA eviction reservation"
            );
            rt.apply_eviction_plan(&plan.evict_model_reservations, &plan.evict_auxiliary_reservations)
                .expect("eviction plan should confirm cleanly");
            let snap = rt.memory_governor.snapshot();
            assert_eq!(snap.active_heavy, Some(cloak_core::HeavyModelKind::LocalChat));
            assert_eq!(snap.active_heavy_model_id.as_deref(), Some("modelB"));
            assert_eq!(snap.resident_heavy_slots.len(), 1);
            assert_eq!(snap.resident_heavy_slots[0].model_id, "modelB");
            assert_eq!(snap.resident_heavy_slots[0].in_flight, 1);
            assert_eq!(snap.resident_heavy_slots[0].estimated_bytes, 4_000_000_000);
        }
        // After guard_b drops, modelB remains tracked as idle-resident until swept.
        let post_drop = rt.memory_governor.snapshot();
        assert_eq!(post_drop.resident_heavy_slots.len(), 1);
        assert_eq!(post_drop.resident_heavy_slots[0].model_id, "modelB");
        assert_eq!(post_drop.resident_heavy_slots[0].in_flight, 0);

        // Same invariant when switching Rewriter models: apply_eviction_plan must preserve rewriterB.
        {
            let LeaseOutcome::Admitted(_rw_a, plan_a) = HeavyLeaseGuard::try_acquire(
                Arc::clone(&rt.memory_governor),
                cloak_core::HeavyModelKind::Rewriter,
                "rewriterA",
                3_000_000_000,
            ) else {
                panic!("expected rewriterA admission");
            };
            rt.apply_eviction_plan(&plan_a.evict_model_reservations, &plan_a.evict_auxiliary_reservations)
                .expect("eviction of modelB for rewriterA should confirm");
        }
        {
            let LeaseOutcome::Admitted(_rw_b, plan_b) = HeavyLeaseGuard::try_acquire(
                Arc::clone(&rt.memory_governor),
                cloak_core::HeavyModelKind::Rewriter,
                "rewriterB",
                4_000_000_000,
            ) else {
                panic!("expected rewriterB admission");
            };
            assert!(
                plan_b
                    .evict_model_reservations
                    .iter()
                    .any(|m| m.kind == cloak_core::HeavyModelKind::Rewriter && m.model_id == "rewriterA")
            );
            rt.apply_eviction_plan(&plan_b.evict_model_reservations, &plan_b.evict_auxiliary_reservations)
                .expect("eviction of rewriterA should confirm");
            let snap = rt.memory_governor.snapshot();
            assert_eq!(snap.active_heavy, Some(cloak_core::HeavyModelKind::Rewriter));
            assert_eq!(snap.active_heavy_model_id.as_deref(), Some("rewriterB"));
            assert_eq!(snap.resident_heavy_slots.len(), 1);
            assert_eq!(snap.resident_heavy_slots[0].in_flight, 1);
        }
    }

    #[test]
    fn clearnet_gate_blocks_local_only_and_anon_cloud() {
        for (p, ok) in [(SecurityProfile::LocalOnly, false), (SecurityProfile::AnonCloud, false), (SecurityProfile::PrivateCloud, true)] {
            assert_eq!(require_clearnet_allowed(p, "Updates").is_ok(), ok);
        }
    }

    #[cfg(unix)]
    #[test]
    fn quickbar_unix_socket_enforces_owner_only_uid_and_line_cap() {
        use std::{io::Write, os::unix::{fs::PermissionsExt, net::UnixStream}};
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let sock = dir.path().join("qb.sock");
        let listener = bind_owner_only_unix_socket(&sock).unwrap();
        assert_eq!(fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
        for (payload, expected) in [(b"toggle-wheel\n".to_vec(), Some("toggle-wheel")), ([vec![b'a'; QUICKBAR_MAX_LINE_BYTES + 64], b"\n".to_vec()].concat(), None)] {
            let s = sock.clone();
            let t = std::thread::spawn(move || { let _ = UnixStream::connect(&s).unwrap().write_all(&payload); });
            let (mut srv, _) = listener.accept().unwrap();
            assert_eq!(read_quickbar_command(&mut srv).as_deref(), expected);
            t.join().unwrap();
        }
    }

    #[test]
    fn user_model_overrides_template_parses_custom_gguf_and_diagnostics() {
        let (_tmp, rt) = test_rt("overrides");
        let path = rt.ensure_user_model_overrides_template().unwrap();
        let gguf_path = rt.data_dir.join("redcat-8b.gguf");
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &4u64.to_le_bytes(), &5u64.to_le_bytes()].concat();
        let ps = |b: &mut Vec<u8>, s: &str| { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); };
        ps(&mut raw, "general.architecture"); raw.extend_from_slice(&8u32.to_le_bytes()); ps(&mut raw, "qwen3moe");
        for (k, v) in [("qwen3moe.expert_count", 64u32), ("qwen3moe.nextn_predict_layers", 2)] { ps(&mut raw, k); raw.extend_from_slice(&4u32.to_le_bytes()); raw.extend_from_slice(&v.to_le_bytes()); }
        for k in ["clip.has_vision_encoder", "clip.has_audio_encoder"] { ps(&mut raw, k); raw.extend_from_slice(&7u32.to_le_bytes()); raw.push(1); }
        fs::write(&gguf_path, &raw).unwrap();
        fs::write(&path, format!("[models.redcat-8b]\ndisplay_name = \"RedCat 8B\"\ngguf_path = \"{}\"\nctx_size = 16384\npinned = true\nunknown_key = 1\n", gguf_path.display())).unwrap();
        let rep = rt.user_model_overrides_internal();
        assert!(path.is_file() && rep.overrides.len() == 1 && rep.diagnostics.len() == 1 && rep.diagnostics[0].severity == "warning");
        let enhanced = rt.local_models_enhanced_internal().unwrap();
        let custom = enhanced.catalog.models.iter().find(|m| m.id == "redcat-8b").unwrap();
        assert!(enhanced.recommended_model_ids.len() <= 5 && enhanced.pinned_model_ids.iter().any(|s| s == "redcat-8b") && custom.is_user_override && custom.pinned && custom.installed);
        for badge in ["vision", "audio", "speculative", "moe"] { assert!(custom.gguf_capabilities.iter().any(|c| c == badge), "missing badge {badge}"); }
        assert!(rt.toggle_pin_local_model_internal("qwen3-4b").unwrap().iter().any(|s| s == "qwen3-4b") && !rt.toggle_pin_local_model_internal("qwen3-4b").unwrap().iter().any(|s| s == "qwen3-4b"));
    }

    #[test]
    fn encrypted_kv_cache_shreds_and_switches_persistence_mode() {
        let (_tmp, rt) = test_rt("kv-cache");
        assert_eq!(rt.kv_cache_status_internal().mode, "ephemeral");
        rt.kv_cache.lock().unwrap().put("sha-1", b"prefix-a", b"SECRET_KV_TENSOR").unwrap();
        assert_eq!((rt.kv_cache_status_internal().entry_count, rt.shred_kv_cache_internal().unwrap(), rt.kv_cache_status_internal().entry_count), (1, 1, 0));
        assert_eq!((rt.set_kv_cache_persistent_internal(true).unwrap().mode.as_str(), rt.set_kv_cache_persistent_internal(false).unwrap().mode.as_str()), ("sealed", "ephemeral"));
    }

    #[tokio::test]
    async fn model_update_check_is_strictly_profile_gated() {
        let (_tmp, rt) = test_rt("update-gate");
        for p in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            rt.door_state.update_config(|c| c.set_security_profile(p));
            assert!(matches!(rt.check_local_model_updates_internal("http://127.0.0.1:1").await, Err(AppError::SecurityProfileBlocked(_))));
        }
    }

    #[test]
    fn mesh_peer_registry_validates_pinning_and_roundtrips() {
        let (_tmp, rt) = test_rt("mesh-peers");
        let mut peer = cloak_door::MeshPeerConfig { id: "rig-1".into(), name: "Home GPU".into(), base_url: "http://100.64.0.1:9443".into(), spki_sha256_pin: "a".repeat(64), ed25519_pubkey_hex: "b".repeat(64), hmac_secret_hex: None, tailscale_host: Some("rig-1.ts.net".into()), enabled: true };
        assert!(rt.mesh_peers.pair(peer.clone()).is_err());
        peer.base_url = "https://rig-1.ts.net:9443".into();
        rt.mesh_peers.pair(peer).unwrap();
        assert!(rt.mesh_peers.list().len() == 1 && rt.mesh_peers.unpair("rig-1").unwrap() && rt.mesh_peers.list().is_empty());
    }

    #[tokio::test]
    async fn taskmarket_action_enforces_local_only_and_roundtrips_pin_and_prepare() {
        let (_tmp, rt) = test_rt("taskmarket");
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let tm = |a: &'static str, p: Value| run_taskmarket_action(&rt, a, p);
        let snap = tm("update_config", json!({ "securityProfile": "privateCloud", "requireTor": false, "enabled": true })).await.unwrap();
        assert_eq!((&snap["config"]["securityProfile"], &snap["networkGate"]["allowed"], &snap["capabilities"]["xmtpEnabled"], &snap["platformIsolation"]["untrustedCommandChecksEnabled"]), (&json!("localOnly"), &json!(false), &json!(false), &json!(false)));
        assert!(snap["platformIsolation"]["ownerAuthMode"].is_string());
        assert_eq!(snap["platformIsolation"]["ownerAuthFailClosed"], json!(true));
        assert!(snap["policyEpoch"].as_u64().unwrap_or(0) >= 1);
        assert!(matches!(tm("browse_tasks", json!({})).await, Err(AppError::SecurityProfileBlocked(_))));
        let addr = "0x1111111111111111111111111111111111111111";
        assert_eq!((tm("pin_withdrawal", json!({ "chainId": 84532, "address": addr })).await.unwrap()["pinnedAddress"].as_str(), tm("verify_withdrawal", json!({ "chainId": 84532, "serverReported": addr })).await.unwrap()["verified"].as_bool()), (Some(addr), Some(true)));
        let op = tm("prepare_op", json!({ "kind": "acceptSubmission", "taskId": "task-42", "workerAddress": addr, "body": {}, "escrowMicroUsd": 250000, "feeCeilingMicroUsd": 10000 })).await.unwrap();
        let prop_hash = op["proposalHash"].as_str().unwrap().to_string();
        let prop_epoch = op["policyEpoch"].as_u64().unwrap();
        assert!(prop_hash.starts_with("sha256:") && prop_epoch >= 1);
        assert!(tm("approve_op", json!({ "opId": op["opId"], "expectedProposalHash": "sha256:0000", "expectedPolicyEpoch": prop_epoch })).await.is_err());
        assert!(tm("approve_op", json!({ "opId": op["opId"], "expectedProposalHash": &prop_hash, "expectedPolicyEpoch": prop_epoch + 9 })).await.is_err());
        assert_eq!((op["phase"].as_str(), op["exactEffect"].as_str(), tm("approve_op", json!({ "opId": op["opId"], "biometricVerified": true, "expectedProposalHash": &prop_hash, "expectedPolicyEpoch": prop_epoch })).await.unwrap()["biometricVerified"].as_bool()), (Some("prepared"), Some(cloak_core::ACCEPT_HONEST_EFFECT), Some(true)));
        let raw_task = json!({ "id": "tm-99", "title": "Solidity security audit", "description": "Audit vault", "tags": ["security", "solidity"], "rewardMicroUsd": 2000000 });
        assert_eq!(tm("recommend_model", json!({ "rawTask": raw_task, "hostRamGib": 32, "installedModels": ["inkling-mini-cyber-iq4"] })).await.unwrap()["modelId"], "inkling-mini-cyber-iq4");
        assert!(Path::new(tm("create_isolated_workspace", json!({ "rawTask": raw_task })).await.unwrap()["briefPath"].as_str().unwrap()).is_file());
        assert_eq!(tm("record_outcome", json!({ "taskId": "tm-99", "category": "security", "tags": ["solidity"], "modelId": "inkling-mini-cyber-iq4", "accepted": true, "rating": 95, "netRewardMicroUsd": 2000000, "computeSecs": 600, "winningNotes": "Clean audit" })).await.unwrap()["playbookCount"], 1);
        assert_eq!((tm("match_playbook", json!({ "category": "security", "tags": ["solidity"] })).await.unwrap()["matches"].as_array().unwrap().len(), tm("export_lora_jsonl", json!({})).await.unwrap()["exportedCount"].as_u64()), (1, Some(1)));
        let (w, w2) = (tm("create_wallet", json!({})).await.unwrap(), tm("create_wallet", json!({})).await.unwrap());
        let w_addr = w["walletAddress"].as_str().unwrap();
        assert_eq!((w2["walletAddress"].as_str(), w["configured"].as_bool(), w["keyStoredInVault"].as_bool()), (Some(w_addr), Some(true), Some(true)));
        assert!(w_addr.starts_with("0x") && w_addr.len() == 42 && w_addr[2..].chars().all(|c| c.is_ascii_hexdigit()) && w.get("privateKey").is_none() && w.get("privateKeyHex").is_none() && !w.to_string().contains("privateKey"));
        let signer = cloak_core::TaskmarketController::open(rt.data_dir.clone()).unwrap().load_vault_signer().unwrap().unwrap();
        assert!(cloak_core::PaymentSigner::payer_address(&signer) == w_addr && tm("wallet_balance", json!({ "walletAddress": addr })).await.is_err());
        let snap2 = tm("snapshot", json!({})).await.unwrap();
        assert_eq!((snap2["operations"].as_array().unwrap().len(), snap2["playbookCount"].as_u64(), snap2["walletStatus"]["keyStoredInVault"].as_bool(), snap2["walletStatus"]["walletAddress"].as_str()), (1, Some(1), Some(true), Some(w_addr)));
    }

    #[test]
    fn window_ready_state_buffers_dedups_flushes_once_and_resets_on_destroy() {
        let st = WindowReadyState::default();
        assert!(st.enqueue_or_emit_now("tripwire", EVENT_TRIPWIRE_PROMPT, json!({"id":"p1"})).is_none());
        assert!(st.enqueue_or_emit_now("tripwire", EVENT_TRIPWIRE_PROMPT, json!({"id":"p2"})).is_none());
        let flushed = st.mark_ready_and_drain("tripwire");
        assert_eq!(flushed, vec![(EVENT_TRIPWIRE_PROMPT.into(), json!({"id":"p2"}))]);
        assert!(st.mark_ready_and_drain("tripwire").is_empty());
        assert_eq!(st.enqueue_or_emit_now("tripwire", EVENT_TRIPWIRE_PROMPT, json!({"id":"p3"})), Some(json!({"id":"p3"})));
        st.mark_destroyed("tripwire");
        assert!(st.enqueue_or_emit_now("tripwire", EVENT_TRIPWIRE_PROMPT, json!({"id":"p4"})).is_none());
        st.clear_queued("tripwire");
        assert!(st.mark_ready_and_drain("tripwire").is_empty());
    }

    #[test]
    fn pause_and_cancel_outcomes_never_verify_or_pin_hf_artifact() {
        use sha2::{Digest, Sha256};
        let (_tmp, rt) = test_rt("hf-typed-outcome");
        let payload = b"verified-gguf-weights-payload".to_vec();
        let sha = hex::encode(Sha256::digest(&payload));
        let artifact = cloak_core::ModelArtifact {
            artifact_id: "hf-demo-model-1234".into(),
            display_name: "Demo HF GGUF".into(),
            format: cloak_core::ArtifactFormat::Gguf,
            container_format: Some(cloak_core::ContainerFormat::Gguf),
            tensor_encoding: Some(cloak_core::TensorEncoding::GgufQuant { quant_label: "Q4_K_M".into() }),
            provenance: cloak_core::ArtifactProvenance::HuggingFace {
                repo_id: "org/demo".into(),
                revision: "0123456789abcdef0123456789abcdef01234567".into(),
                gated: false,
                browser_url: "https://huggingface.co/org/demo".into(),
            },
            files: vec![cloak_core::ArtifactFileEntry { path: "demo.gguf".into(), size_bytes: Some(payload.len() as u64), sha256: Some(sha.clone()), role: "weights".into() }],
            gguf_metadata: None,
            mlx_metadata: None,
            split_shard_count: 1,
            has_mmproj_sibling: false,
            compatibility: cloak_core::CompatibilityVerdict::Supported,
            resource_estimate: cloak_core::estimate_gguf_memory_range(&[], None, 4096, "q8_0", "cpu", 1, 16 << 30, Some(100 << 30)),
            local_dir: None,
            files_verified: false,
            distribution_trust: cloak_core::DistributionTrustStatus::LocalUnverifiedImport,
            installed_at: None,
            badge_text: "Not installed".into(),
        };
        // Pause MUST NOT mark files_verified or persist an installed artifact.
        let paused = finalize_hf_artifact_install(&rt.data_dir, artifact.clone(), &cloak_core::DownloadOutcome::Paused(cloak_core::DownloadResumeToken { target_id: artifact.artifact_id.clone(), retained_bytes: 12 })).unwrap();
        assert!(paused.artifacts.is_empty(), "Paused download must never persist an installed artifact");
        // Cancel MUST NOT mark files_verified or persist an installed artifact.
        let cancelled = finalize_hf_artifact_install(&rt.data_dir, artifact.clone(), &cloak_core::DownloadOutcome::Cancelled).unwrap();
        assert!(cancelled.artifacts.is_empty(), "Cancelled download must never persist an installed artifact");
        // Failed MUST return an error and persist nothing.
        assert!(finalize_hf_artifact_install(&rt.data_dir, artifact.clone(), &cloak_core::DownloadOutcome::Failed { code: "HashMismatch".into(), message: "bad hash".into() }).is_err());
        assert!(cloak_core::PinnedArtifactStore::open(&rt.data_dir).data.artifacts.is_empty());
        // CompletedVerified with real trusted receipt commits cleanly.
        let target_dir = default_models_dir(&rt.data_dir).join(&artifact.artifact_id);
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(target_dir.join("demo.gguf"), &payload).unwrap();
        let spec = ModelFileSpec { path: "demo.gguf".into(), remote_path: "demo.gguf".into(), source_repo: "org/demo".into(), source_revision: "0123456789abcdef0123456789abcdef01234567".into(), size: payload.len() as u64, sha256: sha };
        let receipt = cloak_core::verify_and_mint_install_receipt(&artifact.artifact_id, &target_dir, std::slice::from_ref(&spec)).unwrap();
        let installed = finalize_hf_artifact_install(&rt.data_dir, artifact, &cloak_core::DownloadOutcome::CompletedVerified(receipt)).unwrap();
        assert_eq!(installed.artifacts.len(), 1);
        assert!(installed.artifacts[0].files_verified);
    }

    #[test]
    fn offline_session_enforced_blocks_clearnet_and_provisioning_gates() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        assert!(require_clearnet_session(&cfg, "Update check").is_ok());
        assert!(cloak_core::check_provisioning_allowed(cfg.security_profile(), false, "Offline voice download").is_ok());
        cfg.offline_session_enforced = true;
        assert!(matches!(require_clearnet_session(&cfg, "Update check"), Err(AppError::SecurityProfileBlocked(_))));
        assert!(cloak_core::check_provisioning_allowed(cfg.security_profile(), true, "Offline voice download").is_err());
        cfg.offline_session_enforced = false;
        cfg.set_security_profile(SecurityProfile::AnonCloud);
        assert!(matches!(require_clearnet_session(&cfg, "Update check"), Err(AppError::SecurityProfileBlocked(_))));
        assert!(cloak_core::check_provisioning_allowed(cfg.security_profile(), false, "Offline dataset download").is_err());
        cfg.set_security_profile(SecurityProfile::LocalOnly);
        assert!(cloak_core::check_provisioning_allowed(cfg.security_profile(), false, "Hugging Face model download").is_err());

        let (_tmp, rt) = test_rt("offline-tor-vm-gate");
        rt.door_state.update_config(|c| {
            c.set_security_profile(SecurityProfile::PrivateCloud);
            c.offline_session_enforced = true;
        });
        assert_eq!(rt.door_state.config().effective_security_profile(), SecurityProfile::LocalOnly);
        assert!(matches!(rt.start_tor_daemon_internal(), Err(AppError::SecurityProfileBlocked(_))));
        assert!(matches!(rt.start_zkapi_vm_internal(), Err(AppError::SecurityProfileBlocked(_))));
    }

    #[test]
    fn agent_home_action_enforces_offline_profile_and_roundtrips_inbox() {
        let (_tmp, rt) = test_rt("agent-home");
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.offline_session_enforced = true;
        let ctx = agent_home_policy::host_policy_context(&rt, &cfg);

        // Offline session MUST coerce PolicySnapshot securityProfile to localOnly.
        let snap = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "policy_snapshot", json!({})).unwrap();
        assert_eq!(snap["policyEpoch"], json!(1));
        assert_eq!(snap["securityProfile"], json!("localOnly"));
        assert_eq!(snap["offlineSessionEnforced"], json!(true));
        assert_eq!(snap["servingEnabled"], json!(false));

        let project_id = Uuid::new_v4();
        let pack = run_agent_home_action(
            &rt.data_dir,
            &cfg,
            &ctx,
            "pack_upsert",
            json!({ "pack": { "projectId": project_id, "name": "Win Pack", "updatedAt": Utc::now().to_rfc3339() } }),
        )
        .unwrap();
        assert_eq!(pack["name"], json!("Win Pack"));

        let agent = cloak_core::Principal {
            principal_id: Uuid::new_v4(),
            kind: cloak_core::PrincipalKind::LocalApp,
            label: "Codex".into(),
            parent_principal_id: None,
            harness_id: Some("codex".into()),
        };
        let live: cloak_core::PolicySnapshot = serde_json::from_value(snap).unwrap();
        let prop = cloak_core::ProjectContextPackStore::open(&rt.data_dir)
            .unwrap()
            .rehearse_handoff(&agent, &live, project_id, "Win Handoff", "# Windows\nVerified.", Utc::now())
            .unwrap();

        let pending = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "pending_proposals", json!({})).unwrap();
        assert_eq!(pending["pendingCount"], json!(1));
        let draft = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "proposal_draft", json!({ "proposalId": prop.proposal_id })).unwrap();
        assert_eq!(draft["verified"], json!(true));

        // Missing, zero, or mismatched expectedPolicyEpoch MUST fail closed!
        for bad_params in [
            json!({ "proposalId": prop.proposal_id, "expectedProposalHash": prop.proposal_hash }),
            json!({ "proposalId": prop.proposal_id, "expectedProposalHash": prop.proposal_hash, "expectedPolicyEpoch": 0 }),
            json!({ "proposalId": prop.proposal_id, "expectedProposalHash": prop.proposal_hash, "expectedPolicyEpoch": 99 }),
        ] {
            assert!(run_agent_home_action(&rt.data_dir, &cfg, &ctx, "proposal_approve_handoff", bad_params).is_err());
        }
        assert!(run_agent_home_action(&rt.data_dir, &cfg, &ctx, "handoff_recover", json!({ "proposalId": prop.proposal_id })).is_err());
        assert!(run_agent_home_action(&rt.data_dir, &cfg, &ctx, "handoff_recover", json!({ "proposalId": prop.proposal_id, "expectedPolicyEpoch": 0 })).is_err());

        // Exact epoch + hash commits cleanly and mints verified Ed25519 receipt.
        let committed = run_agent_home_action(
            &rt.data_dir,
            &cfg,
            &ctx,
            "proposal_approve_handoff",
            json!({ "proposalId": prop.proposal_id, "expectedProposalHash": prop.proposal_hash, "expectedPolicyEpoch": 1 }),
        )
        .unwrap();
        assert_eq!(committed["job"]["state"], json!("completed"));
        // B4: handoff_recover is reachable through Tauri action and idempotently returns the completed commit.
        let recovered = run_agent_home_action(
            &rt.data_dir,
            &cfg,
            &ctx,
            "handoff_recover",
            json!({ "proposalId": prop.proposal_id, "expectedPolicyEpoch": 1 }),
        )
        .unwrap();
        assert_eq!(recovered["artifact"]["artifactId"], committed["artifact"]["artifactId"]);
        let receipts = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "receipt_list", json!({ "limit": 10 })).unwrap();
        assert_eq!(receipts.as_array().map(|a| a.len()), Some(1));
        assert_eq!(receipts[0]["verified"], json!(true));

        // SIWA CLI grant proposals surface in Agent Home inbox and enforce hash + PolicyEpoch on approve.
        let siwa_mgr = cloak_core::SiwaIdentityManager::with_local_key_store(&rt.data_dir, Default::default());
        let siwa_agent = siwa_mgr.create_identity("Inbox Bot", Some(8453)).unwrap();
        let siwa_prop = siwa_mgr
            .propose_action_grant(
                siwa_agent.agent_id,
                cloak_core::GrantCaller::NativeChat,
                cloak_core::DEFAULT_SIWA_AUDIENCE,
                vec![],
                vec![cloak_core::SiwaServiceAction::RegentsCheckIn],
                3,
                Some(30),
                Some("Check status".into()),
            )
            .unwrap();
        let unified = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "pending_proposals", json!({})).unwrap();
        assert_eq!(unified["countsByDomain"]["siwa"], json!(1));
        for bad_siwa in [
            json!({ "proposalId": siwa_prop.proposal_id, "expectedProposalHash": "sha256:bad", "expectedPolicyEpoch": 1 }),
            json!({ "proposalId": siwa_prop.proposal_id, "expectedProposalHash": siwa_prop.proposal_hash }),
            json!({ "proposalId": siwa_prop.proposal_id, "expectedProposalHash": siwa_prop.proposal_hash, "expectedPolicyEpoch": 0 }),
        ] {
            assert!(run_agent_home_action(&rt.data_dir, &cfg, &ctx, "siwa_grant_approve", bad_siwa).is_err());
        }
        let approved = run_agent_home_action(
            &rt.data_dir,
            &cfg,
            &ctx,
            "siwa_grant_approve",
            json!({ "proposalId": siwa_prop.proposal_id, "expectedProposalHash": siwa_prop.proposal_hash, "expectedPolicyEpoch": 1 }),
        )
        .unwrap();
        assert_eq!(approved["proposal"]["status"], json!("approved"));
        assert!(approved["grant"]["grantId"].is_string());

        // B5: Public request_stop -> confirm_stop succeeds across separate JobJournal::open calls!
        let live_job_id = Uuid::new_v4();
        cloak_core::JobJournal::open(&rt.data_dir)
            .unwrap()
            .upsert(cloak_core::DurableJob {
                job_id: live_job_id,
                principal_id: agent.principal_id,
                op_id: "win.test.stop".into(),
                state: cloak_core::JobState::Running,
                created_at: Utc::now(),
                updated_at: Utc::now(),
                ..Default::default()
            })
            .unwrap();
        let req = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "job_request_stop", json!({ "jobId": live_job_id })).unwrap();
        assert_eq!(req["state"], json!("stopRequested"));
        let conf = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "job_confirm_stop", json!({ "jobId": live_job_id })).unwrap();
        assert_eq!(conf["state"], json!("stopped"));
        // Terminal stopped job must refuse further stop requests without corrupting state.
        assert!(run_agent_home_action(&rt.data_dir, &cfg, &ctx, "job_request_stop", json!({ "jobId": live_job_id })).is_err());

        // SIWA grant approve rejects expectedPolicyEpoch == 0 fail-closed.
        let siwa_prop2 = siwa_mgr
            .propose_action_grant(
                siwa_agent.agent_id,
                cloak_core::GrantCaller::NativeChat,
                cloak_core::DEFAULT_SIWA_AUDIENCE,
                vec![],
                vec![cloak_core::SiwaServiceAction::RegentsWhoAmI],
                2,
                Some(15),
                None,
            )
            .unwrap();
        assert!(siwa_prop2.policy_epoch >= 1);
        assert!(
            run_agent_home_action(
                &rt.data_dir,
                &cfg,
                &ctx,
                "siwa_grant_approve",
                json!({ "proposalId": siwa_prop2.proposal_id, "expectedProposalHash": siwa_prop2.proposal_hash, "expectedPolicyEpoch": 0 }),
            )
            .is_err()
        );

        // Pre-V3 handoff proposal upgrade marks legacy proposal stale and creates a fresh V3-bound pending proposal.
        let legacy_prop = cloak_core::ProjectContextPackStore::open(&rt.data_dir)
            .unwrap()
            .rehearse_handoff(&agent, &live, project_id, "Legacy Upgrade Test", "Safe handoff note.", Utc::now())
            .unwrap();
        let packs_path = rt.data_dir.join("agent-home").join("packs.json");
        let mut packs_doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&packs_path).unwrap()).unwrap();
        for p in packs_doc["proposals"].as_array_mut().unwrap().iter_mut() {
            if p["proposalId"].as_str() == Some(&legacy_prop.proposal_id.to_string()) {
                p.as_object_mut().unwrap().remove("approvalBindingV3");
            }
        }
        std::fs::write(&packs_path, serde_json::to_vec_pretty(&packs_doc).unwrap()).unwrap();
        let upgraded = run_agent_home_action(
            &rt.data_dir,
            &cfg,
            &ctx,
            "proposal_upgrade_legacy",
            json!({ "proposalId": legacy_prop.proposal_id }),
        )
        .unwrap();
        assert_eq!(upgraded["status"], json!("pending"));
        assert!(upgraded["approvalBindingV3"].is_object());
        assert_ne!(upgraded["proposalId"], json!(legacy_prop.proposal_id));
        let after_upgrade = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "proposal_list", json!({})).unwrap();
        let old_row = after_upgrade.as_array().unwrap().iter().find(|p| p["proposalId"] == json!(legacy_prop.proposal_id)).unwrap();
        assert_eq!(old_row["status"], json!("stale"));
        // Replaying proposal_upgrade_legacy on the already-upgraded (now stale) proposal must fail without minting duplicates.
        assert!(
            run_agent_home_action(
                &rt.data_dir,
                &cfg,
                &ctx,
                "proposal_upgrade_legacy",
                json!({ "proposalId": legacy_prop.proposal_id }),
            )
            .is_err()
        );
        let after_replay = run_agent_home_action(&rt.data_dir, &cfg, &ctx, "proposal_list", json!({})).unwrap();
        assert_eq!(
            after_replay.as_array().unwrap().iter().filter(|p| p["status"] == json!("pending")).count(),
            1
        );
    }

    #[tokio::test]
    async fn arkhai_action_enforces_owner_auth_network_config_and_direct_https_guards() {
        let (_g, rt) = test_rt("arkhai-action");
        let empty = run_arkhai_action_with_app(&rt, None, "snapshot", json!({})).await.unwrap();
        assert_eq!(empty["deals"].as_array().map(|a| a.len()), Some(0));
        assert_eq!(empty["config"]["network"], json!("ethereumMainnet"));
        assert_eq!(empty["config"]["liveMode"], json!(false));

        // Update network config cleanly + return snapshot in one call (Phase 3B single-call pattern).
        let updated = run_arkhai_action_with_app(
            &rt, None, "update_config",
            json!({ "network": "baseSepolia", "liveMode": true, "includeSnapshot": true }),
        ).await.unwrap();
        assert_eq!(updated["result"]["network"], json!("baseSepolia"));
        assert_eq!(updated["snapshot"]["config"]["liveMode"], json!(true));

        // Live deal on Base Sepolia stages with pinned ERC20EscrowObligation; live_lock_escrow requires interactive OS auth.
        let live_deal = run_arkhai_action_with_app(
            &rt, None, "create_deal",
            json!({
                "reference": "rack-sepolia-01", "gpu": "H200", "gpuCount": 1, "hours": 2,
                "hourlyVmCents": 350, "feesCents": 50, "chainId": 84532, "liveBroadcast": true
            }),
        ).await.unwrap();
        let live_id = live_deal["dealId"].as_str().unwrap().to_string();
        assert_eq!(live_deal["network"], json!("baseSepolia"));
        assert_eq!(live_deal["escrowContract"], json!(cloak_core::arkhai::evm::BASE_SEPOLIA_ERC20_ESCROW));
        assert!(run_arkhai_action_with_app(
            &rt, None, "live_lock_escrow",
            json!({ "dealId": live_id, "expectedDigestB": live_deal["approvalDigestB"] }),
        ).await.is_err());

        // Simulation lifecycle round-trip + Polkit denial vs unavailability check.
        let sim = run_arkhai_action_with_app(
            &rt, None, "create_deal",
            json!({
                "reference": "rack-win-01", "gpu": "H200", "gpuCount": 2, "hours": 4,
                "hourlyVmCents": 650, "feesCents": 100, "liveBroadcast": false
            }),
        ).await.unwrap();
        let sim_id = sim["dealId"].as_str().unwrap().to_string();
        run_arkhai_action_with_app(&rt, None, "approve_step_a", json!({ "dealId": sim_id, "expectedDigestA": sim["approvalDigestA"] })).await.unwrap();
        assert!(run_arkhai_action_with_app(&rt, None, "approve_step_b", json!({ "dealId": sim_id, "expectedDigestB": sim["approvalDigestB"], "ownerAuthVerified": false })).await.is_err());
        let locked = run_arkhai_action_with_app(&rt, None, "approve_step_b", json!({ "dealId": sim_id, "expectedDigestB": sim["approvalDigestB"], "ownerAuthVerified": true, "liveBroadcast": true })).await.unwrap();
        assert_eq!(locked["stage"], json!("escrowLocked"));

        // Wallet isolation: Venice Base wallet is NEVER reused for Arkhai SCM.
        {
            let mut creds = lock_state(&rt.credentials).unwrap();
            creds.create_wallet(WalletKind::Venice, "Venice Base Wallet").unwrap();
        }
        let ws = run_arkhai_action_with_app(&rt, None, "wallet_status", json!({})).await.unwrap();
        assert_eq!(ws["hasWallet"], json!(false));

        // Dedicated Arkhai wallet creation requires wallet terms, then yields an isolated Arkhai Wallet.
        assert!(run_arkhai_action_with_app(&rt, None, "create_wallet", json!({})).await.is_err());
        let _ = rt.door_state.update_config(|c| {
            c.wallet_terms_version = cloak_core::CURRENT_WALLET_TERMS_VERSION;
            c.wallet_terms_accepted_at = Some("2026-12-15T00:00:00Z".into());
        });
        let created = run_arkhai_action_with_app(&rt, None, "create_wallet", json!({})).await.unwrap();
        assert_eq!(created["hasWallet"], json!(true));
        assert_eq!(created["walletLabel"], json!("Arkhai Wallet"));
        let arkhai_addr = created["walletAddress"].as_str().unwrap().to_string();
        assert!(arkhai_addr.starts_with("0x") && arkhai_addr.len() == 42);
        // Second call is idempotent and returns the same dedicated address.
        let again = run_arkhai_action_with_app(&rt, None, "create_wallet", json!({})).await.unwrap();
        assert_eq!(again["walletAddress"], json!(arkhai_addr));

        // P1-2: snapshot exposes localWallet immediately on mount and wallet_status remains readable offline (LocalOnly).
        let _ = rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let snap_offline = run_arkhai_action_with_app(&rt, None, "snapshot", json!({})).await.unwrap();
        assert_eq!(snap_offline["localWallet"]["hasWallet"], json!(true));
        assert_eq!(snap_offline["localWallet"]["walletAddress"], json!(arkhai_addr));
        let ws_offline = run_arkhai_action_with_app(&rt, None, "wallet_status", json!({})).await.unwrap();
        assert_eq!(ws_offline["hasWallet"], json!(true));
        assert_eq!(ws_offline["walletAddress"], json!(arkhai_addr));
        assert_eq!(ws_offline["balanceChecked"], json!(false));
        assert_eq!(cloak_core::arkhai::DEFAULT_ARKHAI_REGISTRY_URL, "https://registry.arkhai.io");
    }

    #[test]
    fn paranoid_mode_toggle_locks_posture_and_restores_in_tauri_runtime() {
        let (_tmp, rt) = test_rt("paranoid-phase2");
        rt.update_and_save_cfg(|c| {
            c.set_security_profile(SecurityProfile::PrivateCloud);
            c.firewall_snapshot.token_tor = false;
            c.firewall_snapshot.cover = false;
            c.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Off;
            c.firewall_snapshot.boundless_attribution = true;
        })
        .unwrap();

        rt.update_and_save_cfg(|c| {
            c.set_paranoid_mode(true);
            enforce_core_profile_invariants(c);
        })
        .unwrap();
        let locked = rt.snapshot();
        assert!(locked.paranoid_mode_enabled);
        assert_eq!(locked.security_profile, SecurityProfile::AnonCloud);
        assert!(locked.firewall_snapshot.token_tor);
        assert!(locked.firewall_snapshot.cover);
        assert_eq!(locked.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Review);
        assert!(!locked.firewall_snapshot.boundless_attribution);

        let cfg_now = rt.door_state.config();
        let dims = agent_home_policy::build_live_policy_dimensions(
            &cfg_now,
            &agent_home_policy::HostPolicyContext {
                tor_running: true,
                active_device_reservations: vec![],
                spend_daily_remaining_micro_usd: Some(1_000_000),
            },
        );
        assert!(dims.paranoid_mode_enabled);
        assert_eq!(dims.security_profile, SecurityProfile::AnonCloud);
        assert!(dims.cover_traffic_enabled && dims.local_rewriter_required && dims.require_tor_for_cloud);
        assert!(cfg_now.validate_firewall_patch(&FirewallRulePatch { cover: Some(false), ..Default::default() }).is_err());
        assert!(cfg_now.validate_firewall_patch(&FirewallRulePatch { token_tor: Some(false), ..Default::default() }).is_err());
        assert!(cfg_now.validate_firewall_patch(&FirewallRulePatch { rewrite_mode: Some(FirewallRewriteMode::Off), ..Default::default() }).is_err());

        rt.update_and_save_cfg(|c| {
            c.set_paranoid_mode(false);
            enforce_core_profile_invariants(c);
        })
        .unwrap();
        let restored = rt.snapshot();
        assert!(!restored.paranoid_mode_enabled);
        assert_eq!(restored.security_profile, SecurityProfile::PrivateCloud);
        assert!(!restored.firewall_snapshot.token_tor);
        assert!(!restored.firewall_snapshot.cover);
        assert_eq!(restored.firewall_snapshot.rewrite_mode, FirewallRewriteMode::Off);
        assert!(restored.firewall_snapshot.boundless_attribution);

        // Real local memory measurement: empty vault reports 0 chars (never fabricated 1,200).
        let cfg_empty = rt.door_state.config();
        let (u0, m0) = local_memory::read_memory_pair(&rt.data_dir, &cfg_empty);
        assert_eq!(u0.trim().chars().count() + m0.trim().chars().count(), 0);
        local_memory::write_memory_pair(&rt.data_dir, &cfg_empty, "Role: Engineer", "Project notes").unwrap();
        let (u1, m1) = local_memory::read_memory_pair(&rt.data_dir, &cfg_empty);
        assert_eq!(u1.trim().chars().count() + m1.trim().chars().count(), "Role: Engineer".len() + "Project notes".len());
    }
}
