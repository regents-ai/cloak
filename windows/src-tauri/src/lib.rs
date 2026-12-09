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
mod agent_tasks; mod attachments; mod chat_history; mod clipboard_guard; pub mod contract;
mod control; mod cover_traffic; mod diagnostics; mod expiry_care; mod feedback; mod funds;
mod library; mod local_memory; mod login_item; mod memory; mod near_traces; mod net_telemetry;
mod offline_data; mod parity_070; mod phone_companion; mod pins; mod platform_io;
mod recipes; mod regents_account; mod rewording; mod session_log; mod shielded_hw;
mod shielded_phase3; mod shielded_wallet; mod supertonic; mod trust_proofs;
mod wallet_vault; mod websites; mod workspace_agent; mod workspace_media; mod workspace_voice;
mod zcash_vault; mod zcash_wallet;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use chrono::Utc;
use cloak_core::{
    AgentAutoWirer, ArcBridgeJournal, BAD_QUOTE_WORDS, BridgeAsset, BridgeExecutionKind, HermesModelProfile, TargetShell,
    BridgeTransferJournal, BridgeTransferRecord, ChainBalanceInputs, ChainBalanceSummary,
    CloakConfig, CloudSpendSummary, ConnectedAppPolicy, ConnectedAppRecord, CoverTrafficPolicy,
    CrossRailBridgePolicy, CrossRailBridgeViolation, DEFAULT_DOOR_PORT,
    DEFAULT_HUGGINGFACE_BASE_URL, DEFAULT_KV_CACHE_MAX_BYTES, EncryptedCredentialStore,
    EncryptedKvCache, EncryptedKvCacheStatus, GgufMetadata, HyperVGuestConfig,
    HyperVGuestSupervisor, KvCacheKeyMode, LocalFolderRagIndex, LocalToolDetector, ModelError,
    ModelFileSpec, ModelUpdateInfo, PlatformKind, PrivacyShield, PrivacyShieldError,
    PrivacyShieldPolicy, RagWatcher, RedactionMap, RelayBridgeQuote, ScrubEngine, SecretStore,
    SpendLedger, SpendPolicyPatch as CoreSpendPatch, StreamingUnscrubber, TorManager,
    UserModelOverride, UserModelOverridesReport, WalletKind, autofit_context_tokens,
    check_model_updates, default_models_dir, delete_model_files,
    delete_model_preserving_shared_sidecars, detect_system_memory_gib,
    export_spend_receipts_csv, export_spend_receipts_json, find_curated_model, format_diem,
    format_micro_usd, generate_app_api_key, inspect_adapter_on_disk, inspect_model_on_disk,
    is_safe_model_id, is_valid_evm_address, is_valid_relay_request_id, load_curated_catalog,
    load_user_model_overrides, moe_offload_override_arg, parse_gguf_header_path,
    recommended_for_hardware, scan_installed_models, sha256_hex, storage, summarize_spend_receipts,
    verify_adapter, write_owner_only_atomically,
};
use cloak_door::{
    CircleCctpAttestation, CloudRouteSettings, CompositeUpstreamAdapter, DEFAULT_NEAR_MODEL,
    DoorServer, DoorState, LocalLoopbackClient, LoopbackUpstreamAdapter, ManagedLlamaConfig,
    ManagedLlamaRuntime, NEAR_KEY_WORDS, NearRoute, NearSidecarClient, SenderSidecarClient,
    StreamedReply, Tokens, VENICE_KEY_WORDS, VENICE_WALLET_WORDS, ValidatedBridgeExecution,
    VeniceClient, VeniceCost, VeniceStopKind, ZkApiClient, discover_loopback_servers,
    fresh_64_hex_identity, is_loopback_url, locate_llama_server, locate_near_sidecar,
    locate_sender_sidecar, shutdown_near_helper, verify_door_connection,
};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent, ipc::Channel,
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
    ActivityEntryDto, AppRulesDto, AppStateSnapshot, BridgeExecuteRequestDto, BridgeQuoteDto,
    BridgeQuoteRequestDto, BridgeTransferRecordDto, ChainBalanceSummaryDto, ChainWalletAddresses,
    ChatAttachment, ChatAttachmentKind, ChatHistoryMessage, ChatRole, ChatTurnFailure,
    ChatTurnRequest, ChatTurnResponse, ChatTurnReviewDto, CloudSpendExportResultDto,
    ConnectedAppDto, CreatedAppResponse, DetectedCodingTool, DiscoveredLocalServerDto,
    DoorConnectionCheck, DoorRefusalDto, DoorRoute, DoorStateDto, FirewallLevel, FirewallPreset,
    FirewallRewriteMode, FirewallRulePatch, GgufCatalogSnapshotDto, GgufModelStatusDto,
    LocalModelsEnhancedDto, ManagedLlamaStatusDto, ModelDownloadProgressEvent, ModelStopDto,
    NearAttestationResultDto, NearSignatureDto, NeuralPiiStatusSnapshot, Phase3RuntimeStatusDto,
    ProjectProfileInputDto, ProviderCredentialsStatusDto, RagCitationDto, RagFolderDto, RagHitDto,
    RagIndexSize, ResponseEffort, ReviewMessageDto, ScrubPreviewResult, SecurityProfile,
    SentRequestDto, ShredKvCacheOutcomeDto, SmartPrivatePreset, SmartPrivateSuggestionDto,
    SpendPolicyDto, SpendPolicyPatch, SpendSnapshot, TripwireDecision, TripwirePromptEvent,
    TurnWording, UnfilteredAdapterDto, VaultExportResultDto, VaultImportResultDto,
    VaultInspectResultDto, VaultWalletDto, VeniceConnectionCheckDto, VenicePays, WireOutcome,
    normalize_bridge_status, parse_network_id, takes_response_effort,
};
use crate::control::{Control, Part};
const EVENT_STATE_CHANGED: &str = "cloak://state-changed";
const EVENT_APPS_CHANGED: &str = "cloak://apps-changed";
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
const MAX_UI_ACTIVITY_ENTRIES: usize = 100;
const MAX_RAG_CONTEXT_CHARS: usize = 4_000;
const MAX_CHAT_HISTORY_CHARS: usize = 24_000;
const TRAY_ID: &str = "cloak-tray";
const SKILL_PILOT_URL: &str = "https://regents.sh/techtree/services/skills";
const TRAY_PANEL_REOPEN_DELAY: Duration = Duration::from_millis(300);
const MIN_DOOR_PORT: u16 = 1024;
const LOCAL_ONLY_WORDS: &str = "Cloak only works with model servers on this PC. Pick another one.";
const START_CLOAK_WORDS: &str = "Start Cloak, then try again.";
const STAYED_LOCAL: &str = "Stayed on this PC";
const NEAR_TOR_WORDS: &str = "Start Cloak to route NEAR AI through Tor.";
const REVIEW_CHANGED: &str = "The text, route, or context changed after preview. Review the updated request before sending.";
const NO_BACKUP_FILE: &str = "Choose a backup file.";
const PROJECT_GONE: &str = "That project is no longer saved.";
const APP_GONE: &str = "That app is no longer connected.";
#[derive(Debug, Error)]
pub enum AppError {
    #[error("Cloak needs to restart. Quit Cloak, then open it again.")]
    StateLock,
    #[error("{0}")] InvalidInput(String),
    #[error("{0}")] NotFound(String),
    #[error("{0}")] SecurityProfileBlocked(String),
    #[error("{0}")] Storage(String),
    #[error("{0}")] AgentWire(String),
    #[error("{0}")] Rag(String),
    #[error("{0}")] Vault(String),
    #[error("{0}")] Bridge(String),
    #[error("{0}")] Model(String),
    #[error("{0}")] Runtime(String),
    #[error("Cloak couldn't open that window. Try again.")]
    Window,
}
impl From<tokio::task::JoinError> for AppError {
    fn from(_: tokio::task::JoinError) -> Self { Self::Runtime("Cloak was interrupted. Try again.".to_string()) }
}
impl From<tauri::Error> for AppError {
    fn from(_: tauri::Error) -> Self { Self::Window }
}
impl serde::Serialize for AppError {
    fn serialize<S: serde::ser::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(&self.to_string()) }
}
pub(crate) fn lock_state<T>(m: &Mutex<T>) -> Result<MutexGuard<'_, T>, AppError> { m.lock().map_err(|_| AppError::StateLock) }
fn logged<E: std::fmt::Debug + std::fmt::Display>(part: &'static str, kind: fn(String) -> AppError) -> impl Fn(E) -> AppError {
    move |error| { session_log::note(part, format!("{error:?}")); kind(error.to_string()) }
}
fn note_failure(part: &'static str, failure: &cloak_door::DoorFailure) {
    session_log::note(part, match failure.detail.as_str() {
        "" => failure.code.to_string(),
        detail => format!("{}: {detail}", failure.code),
    });
}
async fn near_client() -> Result<NearSidecarClient, cloak_door::DoorFailure> {
    let (reason, detail) = match pins::checked(pins::NEAR, locate_near_sidecar()).await {
        Ok(helper) => return Ok(NearSidecarClient::new(helper)),
        Err(failure) => failure,
    };
    let code = match reason { cloak_core::control::Reason::PartChanged => "near_sidecar_changed", _ => "near_sidecar_missing" };
    Err(cloak_door::DoorFailure::new(reqwest::StatusCode::SERVICE_UNAVAILABLE, code, reason.to_string()).with_detail(detail))
}
type Helper = Arc<tokio::sync::Mutex<Option<Arc<SenderSidecarClient>>>>;
async fn start_helper(helper: Helper, data_dir: PathBuf) -> Result<Arc<SenderSidecarClient>, cloak_door::DoorFailure> {
    let mut running = helper.lock().await;
    if let Some(started) = running.as_ref() { return Ok(Arc::clone(started)); }
    let unavailable = |words: String| cloak_door::DoorFailure::new(reqwest::StatusCode::SERVICE_UNAVAILABLE, "sender_sidecar_unavailable", words);
    let started = async {
        let path = pins::checked(pins::SENDER, locate_sender_sidecar()).await
            .map_err(|(reason, detail)| unavailable(reason.to_string()).with_detail(detail))?;
        tokio::task::spawn_blocking(move || SenderSidecarClient::spawn(&path, &data_dir)).await
            .map_err(|_| unavailable("Cloak was interrupted. Try again.".to_string()))?
    }.await.inspect_err(|stop| note_failure("payment", stop))?;
    let started = Arc::new(started);
    *running = Some(Arc::clone(&started));
    Ok(started)
}
fn noted<E: std::fmt::Debug>(part: &'static str, words: &'static str) -> impl Fn(E) -> String {
    move |error| { session_log::note(part, format!("{error:?}")); words.to_string() }
}
#[derive(Debug, Clone)]
struct CachedBridgeQuote {
    origin: BridgeAsset, destination: BridgeAsset, recipient: String,
    quote: RelayBridgeQuote, fee_usd: String, amount_micros: Option<u64>,
}
pub struct CloakRuntime {
    data_dir: PathBuf, home_dir: PathBuf, door_state: DoorState,
    local_upstream: Arc<LoopbackUpstreamAdapter>, composite_upstream: Arc<CompositeUpstreamAdapter>,
    credentials: Arc<Mutex<EncryptedCredentialStore>>, rag_index: Arc<Mutex<LocalFolderRagIndex>>,
    rag_watcher: Mutex<Option<RagWatcher>>, bridge_journal: Mutex<BridgeTransferJournal>,
    cached_bridge_quotes: Mutex<HashMap<String, CachedBridgeQuote>>,
    bridge_fee_cache: Mutex<HashMap<String, String>>,
    arc_bridge_journal: Mutex<ArcBridgeJournal>,
    cctp_attestations: Mutex<HashMap<String, CircleCctpAttestation>>,
    managed_llama: Arc<ManagedLlamaRuntime>, rewording: rewording::Rewording,
    tor_manager: Arc<TorManager>, hyperv_supervisor: Arc<HyperVGuestSupervisor>,
    helper: Helper, zkapi_client: Mutex<Option<Arc<ZkApiClient>>>,
    door: Mutex<DoorStateDto>, door_server: tokio::sync::Mutex<Option<DoorServer>>,
    door_nudge: tokio::sync::Notify, persisted_apps: Mutex<Vec<ConnectedAppRecord>>,
    tool_app_links: Mutex<HashMap<String, Uuid>>, ui_activity: Mutex<Vec<ActivityEntryDto>>,
    active_tripwire: Mutex<Option<TripwirePromptEvent>>, workspace_runs: recipes::WorkspaceRuns,
    agent_tasks: agent_tasks::AgentTasks, guest_tor: agent_tasks::GuestTor,
    chat_turns: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
    chat_identities: Mutex<HashMap<String, (DoorRoute, String)>>,
    downloads: Mutex<HashMap<String, Option<oneshot::Sender<DownloadStop>>>>,
    model_stop: Mutex<Option<ModelStopDto>>, quick_bar_refusal: Mutex<Option<String>>,
    update_found: Mutex<Option<String>>, trust_state: trust_proofs::TrustState,
    expiry_nudge: tokio::sync::Notify, parity: Arc<parity_070::Parity070State>,
    pub(crate) neural_pii: Arc<cloak_core::NeuralPiiManager>,
    pub(crate) supertonic_voice: Arc<supertonic::SupertonicVoiceManager>,
    pub(crate) memory_governor: Arc<cloak_core::MemoryGovernor>,
    kv_cache: Mutex<Arc<EncryptedKvCache>>,
    pub(crate) mesh_peers: cloak_door::MeshPeerRegistry,
    user_overrides_path: PathBuf,
    expiry_schedule: expiry_care::ExpiryScheduleTracker,
    pub(crate) regents_account: regents_account::RegentsAccountRuntime,
    pub(crate) phone_companion: Arc<phone_companion::PhoneCompanionRuntime>,
    pub(crate) tempo_gate: Arc<tokio::sync::Mutex<()>>,
    pub(crate) surplus_gate: Arc<tokio::sync::Mutex<()>>,
    pub(crate) venice_top_up_gate: Arc<tokio::sync::Mutex<()>>,
    app_handle: std::sync::OnceLock<AppHandle>,
    vm_memory_reclaimed: AtomicBool,
}
pub(crate) struct HeavyLeaseGuard { governor: Arc<cloak_core::MemoryGovernor>, kind: cloak_core::HeavyModelKind }
impl HeavyLeaseGuard {
    pub(crate) fn acquire(
        governor: Arc<cloak_core::MemoryGovernor>,
        kind: cloak_core::HeavyModelKind,
        model_id: &str,
        estimated_bytes: u64,
    ) -> Self {
        Self::acquire_with_plan(governor, kind, model_id, estimated_bytes).0
    }
    pub(crate) fn acquire_with_plan(
        governor: Arc<cloak_core::MemoryGovernor>,
        kind: cloak_core::HeavyModelKind,
        model_id: &str,
        estimated_bytes: u64,
    ) -> (Self, cloak_core::AcquireHeavyPlan) {
        let plan = governor.acquire_heavy(kind, model_id, estimated_bytes, Instant::now());
        (Self { governor, kind }, plan)
    }
}
impl Drop for HeavyLeaseGuard {
    fn drop(&mut self) { self.governor.release_heavy(self.kind, Instant::now()); }
}
pub(crate) fn open_kv_cache_for_dir(data_dir: &Path) -> EncryptedKvCache {
    const KV_KEY_DOMAIN: &[u8] = b"regents-cloak/kv-cache-key/v1";
    let dir = EncryptedKvCache::default_dir(data_dir);
    let mode_raw = fs::read_to_string(data_dir.join("kv-cache-mode.txt")).unwrap_or_default();
    let mode = if mode_raw.trim() == "sealed" {
        let store = SecretStore::new(data_dir);
        let key_path = data_dir.join("kv-cache.key");
        let raw_key = fs::read(&key_path).ok().and_then(|enc| store.unprotect(&enc, KV_KEY_DOMAIN).ok()).filter(|b| b.len() == 32)
            .or_else(|| {
                let mut k = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut k);
                let enc = store.protect(&k, KV_KEY_DOMAIN).ok()?;
                write_owner_only_atomically(&key_path, &enc).ok()?;
                Some(k.to_vec())
            });
        raw_key.and_then(|b| <[u8; 32]>::try_from(b).ok()).map_or(KvCacheKeyMode::Ephemeral, KvCacheKeyMode::Sealed)
    } else { KvCacheKeyMode::Ephemeral };
    EncryptedKvCache::open(&dir, DEFAULT_KV_CACHE_MAX_BYTES, mode)
        .unwrap_or_else(|_| EncryptedKvCache::open(std::env::temp_dir().join("cloak-kv-cache-fallback"), DEFAULT_KV_CACHE_MAX_BYTES, KvCacheKeyMode::Ephemeral).expect("open fallback kv cache"))
}
pub(crate) fn inspect_gguf_file(path: &Path) -> Result<GgufMetadata, cloak_core::GgufError> { parse_gguf_header_path(path) }
pub(crate) fn extract_gguf_capabilities(weights_path: Option<&Path>, has_mmproj: bool, has_drafters: bool) -> Vec<String> {
    let mut caps = weights_path.and_then(|p| inspect_gguf_file(p).ok()).map(|m| m.capabilities).unwrap_or_default();
    if has_mmproj && !caps.iter().any(|c| c == "vision") { caps.push("vision".into()); }
    if has_drafters && !caps.iter().any(|c| c == "speculative") { caps.push("speculative".into()); }
    caps
}
fn build_custom_override_model_dto(ov: &UserModelOverride, path: &Path, pinned: bool) -> GgufModelStatusDto {
    let installed = path.is_file();
    let total_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let download_gb = ((total_bytes as f64 / 1_073_741_824.0) * 10.0).round() / 10.0;
    let working_memory_gb = (download_gb * 1.2).max(1.0);
    let meta = installed.then(|| inspect_gguf_file(path).ok()).flatten();
    let ctx = ov.ctx_size.or_else(|| meta.as_ref().and_then(|m| m.context_length)).unwrap_or(8_192);
    let gguf_capabilities = meta.as_ref().map(|m| m.capabilities.clone()).unwrap_or_default();
    let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| format!("{}.gguf", ov.id));
    GgufModelStatusDto {
        id: ov.id.clone(),
        name: ov.display_name.clone().or_else(|| meta.and_then(|m| m.name)).unwrap_or_else(|| ov.id.clone()),
        role: "specialist".into(), quant: "Custom GGUF".into(), repo: "local/models.user.toml".into(),
        filename, download_gb, working_memory_gb, needs_memory_gb: (working_memory_gb + 6.0).ceil() as u64,
        tested_context: format!("{}k", (ctx / 1024).max(1)),
        capabilities: vec!["Custom override".into()],
        has_vision_mmproj: gguf_capabilities.iter().any(|c| c == "vision"),
        recommended: false, installed, downloaded_bytes: if installed { total_bytes } else { 0 },
        total_bytes, local_path: Some(path.to_string_lossy().into_owned()), sha256_prefix: None,
        unfiltered: None, gguf_capabilities, pinned: pinned || ov.pinned, hardware_recommended: false,
        is_user_override: true,
    }
}
pub(crate) fn require_clearnet_allowed(profile: SecurityProfile, feature: &str) -> Result<(), AppError> {
    match profile {
        SecurityProfile::PrivateCloud => Ok(()),
        SecurityProfile::LocalOnly => Err(AppError::SecurityProfileBlocked(format!(
            "{feature} is disabled under Local PC only. Switch Allowed connections to Cloud allowed in General."
        ))),
        SecurityProfile::AnonCloud => Err(AppError::SecurityProfileBlocked(format!(
            "{feature} uses direct clearnet connections and is blocked under zkAPI only. Switch Allowed connections to Cloud allowed in General."
        ))),
    }
}
pub(crate) fn linux_llama_bwrap_wrapper_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    { Some(storage::default_runtime_dir().join("llama-bwrap-wrapper.sh")) }
    #[cfg(not(target_os = "linux"))]
    { None }
}
pub(crate) fn maybe_wrap_llama_with_bwrap(worker: &Path, models_dir: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let caps = cloak_core::probe_linux_sandbox_capabilities();
        if caps.bwrap_path.is_some() && caps.unprivileged_userns_allowed != Some(false) {
            let worker_dir = worker.parent().unwrap_or_else(|| Path::new("/")).to_path_buf();
            let policy = cloak_core::LinuxSandboxPolicy::local_inference_worker(&worker_dir, models_dir, None);
            if let (Some(bwrap), Ok(bwrap_args), Ok(_)) = (
                cloak_core::locate_bwrap_binary(),
                cloak_core::build_bwrap_args(&policy, worker, &[]),
                cloak_core::wrap_command_with_bwrap(&policy, worker, &[]),
            ) && let Some(wrapper) = linux_llama_bwrap_wrapper_path()
            {
                let rt_dir = storage::default_runtime_dir();
                if storage::make_owner_only_dir(&rt_dir).is_ok() {
                    let sh_quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
                    let mut parts = vec![sh_quote(&bwrap.to_string_lossy())];
                    if Path::new("/dev/dri").exists() {
                        parts.extend(["--dev-bind-try".into(), "/dev/dri".into(), "/dev/dri".into()]);
                    }
                    let ld_dir = worker_dir.to_string_lossy();
                    let vulkan_dir = worker_dir.join("vulkan");
                    let ld_val = if vulkan_dir.is_dir() { format!("{ld_dir}:{}", vulkan_dir.to_string_lossy()) } else { ld_dir.into_owned() };
                    parts.extend(["--setenv".into(), "LD_LIBRARY_PATH".into(), sh_quote(&ld_val)]);
                    parts.extend(bwrap_args.iter().map(|a| sh_quote(a)));
                    let script = format!("#!/bin/sh\nexec {} \"$@\"\n", parts.join(" "));
                    if storage::write_owner_only_atomically(&wrapper, script.as_bytes()).is_ok()
                        && fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).is_ok()
                    {
                        session_log::note("sandbox", format!("wrapping llama-server with bubblewrap ({})", bwrap.display()));
                        return wrapper;
                    }
                }
            }
        }
        session_log::note("sandbox", format!("llama-server running without bubblewrap: {}", caps.summary));
        worker.to_path_buf()
    }
    #[cfg(not(target_os = "linux"))]
    { let _ = models_dir; worker.to_path_buf() }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadStop { Pause, Cancel }
impl CloakRuntime {
    pub fn open_default() -> Self {
        Self::open_in_dir(storage::default_data_dir(), storage::user_home_dir().unwrap_or_else(|| PathBuf::from(".")))
    }
    pub fn open_in_dir(data_dir: PathBuf, home_dir: PathBuf) -> Self {
        let _ = storage::make_owner_only_dir(&data_dir);
        let (config_path, ledger_path, apps_path, rag_db_path) = (
            data_dir.join("config.json"), data_dir.join("spend-ledger.json"),
            data_dir.join("connected-apps.json"), data_dir.join("local-rag.sqlite3"),
        );
        let mut config = CloakConfig::load_or_default(&config_path);
        enforce_core_profile_invariants(&mut config);
        let local_upstream = Arc::new(
            LoopbackUpstreamAdapter::new(config.local_server_url.clone().filter(|u| is_loopback_url(u)))
                .expect("validated loopback local_server_url"),
        );
        let credentials = Arc::new(Mutex::new(
            [data_dir.join("credentials.enc"), data_dir.join("credentials.recovery.enc"), data_dir.join(format!("credentials.recovery.{}.enc", Uuid::new_v4()))]
                .into_iter().find_map(|p| EncryptedCredentialStore::open(&p, SecretStore::new(&data_dir))
                    .inspect_err(|e| session_log::note("app", format!("could not open the saved keys: {e}"))).ok())
                .unwrap_or_else(|| EncryptedCredentialStore::open(
                    std::env::temp_dir().join(format!("cloak-credentials-{}.enc", Uuid::new_v4())),
                    SecretStore::new(&data_dir),
                ).expect("initialize fallback credential store")),
        ));
        let (tempo_gate, surplus_gate, venice_top_up_gate) = (
            Arc::new(tokio::sync::Mutex::new(())), Arc::new(tokio::sync::Mutex::new(())), Arc::new(tokio::sync::Mutex::new(())),
        );
        let cloud_settings = Arc::new(Mutex::new(CloudRouteSettings::from_config(&config)));
        let helper = Helper::default();
        let (door_helper, helper_dir) = (Arc::clone(&helper), data_dir.clone());
        let tor_manager = Arc::new({
            let mgr = TorManager::new(&data_dir);
            #[cfg(target_os = "linux")]
            let mgr = mgr.with_unix_socket_dir(storage::default_runtime_dir());
            mgr
        });
        let door_tor = Arc::clone(&tor_manager);
        let composite_upstream = Arc::new(
            CompositeUpstreamAdapter::new(Arc::clone(&local_upstream), Arc::clone(&credentials), cloud_settings)
                .with_near_client(Arc::new(|| Box::pin(near_client())))
                .with_cloak_tor(Arc::new(move || door_tor.socks_addr()))
                .with_helper_sender(Arc::new(move || Box::pin(start_helper(Arc::clone(&door_helper), helper_dir.clone()))))
                .with_tempo_deposit_path(Some(data_dir.join("wallet").join("tempo-deposit.json")))
                .with_tempo_gate(Arc::clone(&tempo_gate)).with_surplus_gate(Arc::clone(&surplus_gate)),
        );
        let door_state = DoorState::new(config, SpendLedger::open(Some(ledger_path), 200), composite_upstream.clone());
        {
            let (reader_door, writer_door, writer_config_path) = (door_state.clone(), door_state.clone(), config_path.clone());
            composite_upstream.set_surplus_guard_hooks(
                Arc::new(move || reader_door.config().surplus_uncertain_payment),
                Arc::new(move |next_guard| {
                    let updated = writer_door.update_config(|c| c.surplus_uncertain_payment = next_guard);
                    updated.save(&writer_config_path).map_err(|e| e.to_string())
                }),
            );
        }
        let loaded_apps: Vec<ConnectedAppRecord> = fs::read(&apps_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for rec in &loaded_apps { door_state.insert_app_record(rec.clone()); }
        let rag_inner = LocalFolderRagIndex::open(&rag_db_path).unwrap_or_else(|err| {
            session_log::note("folders", format!("could not open the folder index, so it is kept in memory until Cloak closes: {err}"));
            LocalFolderRagIndex::in_memory().expect("open in-memory SQLite RAG index")
        });
        let existing_folders = rag_inner.list_folders().unwrap_or_default();
        let rag_index = Arc::new(Mutex::new(rag_inner));
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rag_for_worker = Arc::clone(&rag_index);
        let _ = std::thread::Builder::new().name("cloak-rag-watcher".to_string()).spawn(move || {
            while let Ok(first_id) = rx.recv() {
                let mut pending = HashSet::from([first_id]);
                while let Ok(more_id) = rx.recv_timeout(Duration::from_millis(350)) { pending.insert(more_id); }
                for id in pending {
                    if let Ok(mut idx) = rag_for_worker.lock() { let _ = idx.reindex_folder(&id); }
                }
            }
        });
        let rag_watcher = match RagWatcher::new(move |folder_id, _| { let _ = tx.send(folder_id); }) {
            Ok(mut w) => { for f in existing_folders { let _ = w.watch_folder(&f.id, Path::new(&f.path)); } Some(w) }
            Err(e) => { session_log::note("folders", format!("could not watch the approved folders for changes: {e}")); None }
        };
        let parity = Arc::new(parity_070::Parity070State::open(&data_dir));
        let neural_pii = Arc::new(cloak_core::NeuralPiiManager::new(data_dir.join("models").join("newmean-pii")));
        let supertonic_voice = Arc::new(supertonic::SupertonicVoiceManager::new(data_dir.join("models").join("supertonic-3")));
        let regents_account = regents_account::RegentsAccountRuntime::open(&data_dir);
        let phone_companion = Arc::new(phone_companion::PhoneCompanionRuntime::open(&data_dir));
        door_state.set_neural_pii(Arc::clone(&neural_pii) as Arc<dyn cloak_core::NeuralSpanDetector>);
        if door_state.config().neural_pii && neural_pii.is_installed_on_disk() {
            let loader = Arc::clone(&neural_pii);
            let _ = std::thread::Builder::new().name("cloak-neural-pii-load".to_string()).spawn(move || { let _ = loader.refresh_install_state(true); });
        }
        door_state.set_context_backend(Arc::new(parity_070::TauriContextBackend::new(Arc::clone(&parity), door_state.clone(), Arc::clone(&rag_index))));
        let memory_governor = Arc::new(cloak_core::MemoryGovernor::default());
        memory_governor.set_heavy_idle_timeout(door_state.config().free_memory.after());
        if let Some(gib) = detect_system_memory_gib() {
            let usable = gib.saturating_mul(1_073_741_824);
            let vm_reserve = if gib >= 24 { 2u64 << 30 } else { 1u64 << 30 };
            memory_governor.set_memory_budget(usable, vm_reserve, 0, 2u64 << 30);
        }
        let kv_cache = Arc::new(open_kv_cache_for_dir(&data_dir));
        let mesh_peers = cloak_door::MeshPeerRegistry::open(data_dir.join("mesh-peers.json"));
        let user_overrides_path = home_dir.join(".config").join("regents-cloak").join("models.user.toml");
        Self {
            bridge_journal: Mutex::new(BridgeTransferJournal::in_data_dir(&data_dir)),
            arc_bridge_journal: Mutex::new(ArcBridgeJournal::in_data_dir(&data_dir)),
            hyperv_supervisor: Arc::new(HyperVGuestSupervisor::new(&data_dir)),
            data_dir, home_dir, door_state, local_upstream, composite_upstream, credentials, rag_index,
            rag_watcher: Mutex::new(rag_watcher), cached_bridge_quotes: Mutex::new(HashMap::new()),
            bridge_fee_cache: Mutex::new(HashMap::new()), cctp_attestations: Mutex::new(HashMap::new()),
            managed_llama: Arc::new(ManagedLlamaRuntime::new()),
            rewording: rewording::Rewording::with_governor(Arc::clone(&memory_governor)),
            tor_manager, helper, zkapi_client: Mutex::new(None), door: Mutex::new(DoorStateDto::Closed),
            door_server: tokio::sync::Mutex::new(None), door_nudge: tokio::sync::Notify::new(),
            persisted_apps: Mutex::new(loaded_apps), tool_app_links: Mutex::new(HashMap::new()),
            ui_activity: Mutex::new(Vec::new()), active_tripwire: Mutex::new(None),
            workspace_runs: recipes::WorkspaceRuns::default(), agent_tasks: agent_tasks::AgentTasks::default(),
            guest_tor: agent_tasks::GuestTor::default(), chat_turns: Mutex::new(HashMap::new()),
            chat_identities: Mutex::new(HashMap::new()), downloads: Mutex::new(HashMap::new()),
            model_stop: Mutex::new(None), quick_bar_refusal: Mutex::new(None),
            update_found: Mutex::new(None), trust_state: trust_proofs::TrustState::default(),
            expiry_nudge: tokio::sync::Notify::new(), parity, neural_pii, supertonic_voice,
            memory_governor, kv_cache: Mutex::new(kv_cache), mesh_peers, user_overrides_path,
            expiry_schedule: expiry_care::ExpiryScheduleTracker::default(), regents_account,
            phone_companion, tempo_gate, surplus_gate, venice_top_up_gate,
            app_handle: std::sync::OnceLock::new(),
            vm_memory_reclaimed: AtomicBool::new(false),
        }
    }
    pub(crate) fn attach_app_handle(&self, app: AppHandle) { let _ = self.app_handle.set(app); }
    pub(crate) fn emit_apps_changed(&self) { if let Some(app) = self.app_handle.get() { let _ = app.emit(EVENT_APPS_CHANGED, ()); } }
    pub(crate) fn emit_activity_changed(&self) { if let Some(app) = self.app_handle.get() { let _ = app.emit(EVENT_ACTIVITY_CHANGED, ()); } }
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
    fn load_tempo_deposit(&self) -> Option<Value> {
        let bytes = fs::read(self.tempo_deposit_path()).ok()?;
        serde_json::from_slice(&bytes).ok().filter(|d: &Value| !d.is_null())
    }
    fn forget_tempo_deposit_if_unchanged(&self, previous: &Value) {
        if self.load_tempo_deposit().as_ref() == Some(previous) {
            let _ = storage::write_owner_only_atomically(&self.tempo_deposit_path(), b"null");
        }
    }
    fn chat_identity(&self, chat: &str, route: DoorRoute) -> Result<String, AppError> {
        let mut ids = lock_state(&self.chat_identities)?;
        let kept = ids.entry(chat.to_string()).or_insert_with(|| (route, fresh_64_hex_identity()));
        if kept.0 != route { *kept = (route, fresh_64_hex_identity()); }
        Ok(kept.1.clone())
    }
    fn forget_chat_identity(&self, chat: &str) {
        if let Ok(mut ids) = self.chat_identities.lock() { ids.remove(chat); }
    }
    fn current_zkapi_client(&self) -> Option<Arc<ZkApiClient>> {
        let client = self.zkapi_client.lock().ok().and_then(|g| g.clone());
        if client.is_some() { self.restore_vm_memory_if_reclaimed(); }
        client
    }
    fn set_zkapi_client(&self, client: Option<Arc<ZkApiClient>>) {
        self.composite_upstream.set_zkapi_client(client.clone());
        if let Ok(mut g) = self.zkapi_client.lock() { *g = client; }
    }
    fn vm_sender(&self) -> Option<Arc<SenderSidecarClient>> {
        let sender = self.composite_upstream.vm_sender_client();
        if sender.is_some() { self.restore_vm_memory_if_reclaimed(); }
        sender
    }
    async fn invalidate_sender_client(&self) { *self.helper.lock().await = None; }
    async fn ensure_sender_client(&self) -> Result<Arc<SenderSidecarClient>, AppError> {
        if self.door_state.config().firewall_snapshot.token_tor {
            return self.vm_sender().ok_or_else(|| AppError::Runtime(START_CLOAK_WORDS.to_string()));
        }
        self.helper_sender().await
    }
    async fn helper_sender(&self) -> Result<Arc<SenderSidecarClient>, AppError> {
        if self.door_state.config().security_profile() != cloak_core::SecurityProfile::PrivateCloud {
            return Err(AppError::SecurityProfileBlocked("Set Allowed connections to Cloud allowed to use this wallet.".to_string()));
        }
        start_helper(Arc::clone(&self.helper), self.data_dir.clone()).await.map_err(|s| AppError::Runtime(s.message))
    }
    fn shutdown_subprocesses(&self) {
        if self.kv_cache_status_internal().mode == "ephemeral" { let _ = self.shred_kv_cache_internal(); }
        let _ = self.managed_llama.stop();
        self.rewording.close();
        self.set_zkapi_client(None);
        self.composite_upstream.set_vm_sender_client(None);
        self.agent_tasks.vm_stopped();
        self.guest_tor.vm_stopped();
        let _ = self.hyperv_supervisor.stop();
        let _ = self.tor_manager.stop();
        self.phone_companion.shutdown();
        if let Ok(mut g) = self.helper.try_lock() { *g = None; }
        shutdown_near_helper();
    }
    pub fn door_port(&self) -> u16 { self.door_state.config().door_port }
    pub fn door(&self) -> DoorStateDto { *self.door.lock().unwrap_or_else(PoisonError::into_inner) }
    fn save_config_and_sync(&self, cfg: &CloakConfig) -> Result<(), AppError> {
        self.workspace_runs.invalidate();
        self.composite_upstream.sync_from_config(cfg);
        let base = format!("http://127.0.0.1:{}", cfg.door_port);
        let _ = AgentAutoWirer::sync_hermes_profile(&base, &format!("{base}/v1"), &HermesModelProfile::from_config(cfg), &self.home_dir);
        self.door_nudge.notify_one();
        cfg.save(&self.config_path()).map_err(|_| AppError::Storage("Couldn't save your settings. Check free space, then try again.".to_string()))
    }
    fn save_apps_snapshot(&self, apps: &[ConnectedAppRecord]) -> Result<(), AppError> {
        const UNSAVED: &str = "Couldn't save your connected apps. Check free space, then try again.";
        let bytes = serde_json::to_vec_pretty(apps).map_err(|_| AppError::Storage(UNSAVED.to_string()))?;
        storage::write_owner_only_atomically(&self.apps_path(), &bytes).map_err(|_| AppError::Storage(UNSAVED.to_string()))
    }
    fn door_opens_without_vm(&self) -> bool {
        let cfg = self.door_state.config();
        let (profile, sw) = (cfg.security_profile(), &cfg.firewall_snapshot);
        let without_vm = |r: cloak_core::DoorRoute| profile.allows_route(r) && match r {
            cloak_core::DoorRoute::Local => true,
            cloak_core::DoorRoute::Near => !sw.near_tor,
            cloak_core::DoorRoute::PrimeInference => !cfg.prime_tor,
            cloak_core::DoorRoute::Venice | cloak_core::DoorRoute::Surplus | cloak_core::DoorRoute::OpenRouter
            | cloak_core::DoorRoute::Engy | cloak_core::DoorRoute::DeepInfra | cloak_core::DoorRoute::AkashMl
            | cloak_core::DoorRoute::Chutes => !sw.token_tor,
            cloak_core::DoorRoute::Tempo | cloak_core::DoorRoute::Zkapi => false,
        };
        !profile.allows_any_cloud() || without_vm(cfg.default_route) || self.door_state.list_apps().iter().any(|app| {
            let route = if app.policy.local_only { cloak_core::DoorRoute::Local } else { app.policy.route.unwrap_or(cfg.default_route) };
            !app.policy.is_paused && (without_vm(route) || app.policy.allowed_alternatives.iter().any(|&r| without_vm(r)))
        })
    }
    async fn turn_door(&self, wanted: bool) -> bool {
        let port = self.door_port();
        let mut server = self.door_server.lock().await;
        let open_here = server.as_ref().is_some_and(|open| open.port() == port);
        if (!wanted || !open_here) && let Some(previous) = server.take() { tokio::spawn(previous.shutdown()); }
        let next = if !wanted {
            DoorStateDto::Closed
        } else if open_here {
            DoorStateDto::Open { port }
        } else {
            match DoorServer::bind(self.door_state.clone(), port).await {
                Ok(opened) => { *server = Some(opened); DoorStateDto::Open { port } }
                Err(error) => {
                    session_log::note("door", format!("could not listen for connected apps on 127.0.0.1:{port}: {error}"));
                    let refusal = match error.kind() {
                        std::io::ErrorKind::AddrInUse => DoorRefusalDto::PortTaken { port },
                        _ => DoorRefusalDto::Address,
                    };
                    DoorStateDto::Refused { refusal }
                }
            }
        };
        let mut door = self.door.lock().unwrap_or_else(PoisonError::into_inner);
        if *door == next { return false; }
        match &next {
            DoorStateDto::Open { port } => session_log::note("door", format!("listening for connected apps on 127.0.0.1:{port}")),
            DoorStateDto::Closed => session_log::note("door", "closed to connected apps".to_string()),
            DoorStateDto::Refused { .. } => {}
        }
        *door = next;
        true
    }
    pub fn move_door(&self, port: u16) -> Result<(), AppError> {
        if port < MIN_DOOR_PORT { return Err(AppError::InvalidInput("Use a number from 1024 to 65535.".to_string())); }
        if port == self.door_port() { return Ok(()); }
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .map_err(|_| AppError::InvalidInput("Another app is using this port.".to_string()))?;
        let updated = self.door_state.update_config(|cfg| cfg.door_port = port);
        self.save_config_and_sync(&updated)
    }
    pub fn snapshot(&self) -> AppStateSnapshot {
        let cfg = self.door_state.config();
        let core_spend = self.door_state.spend_snapshot();
        let level = FirewallLevel::detect(&cfg.firewall_snapshot);
        let highlights = if level == FirewallLevel::Custom { FirewallLevel::custom_highlights(&cfg.firewall_snapshot) } else { Vec::new() };
        let platform = match PlatformKind::current() { PlatformKind::Windows => "windows", PlatformKind::Macos => "macos", PlatformKind::Linux => "linux" };
        AppStateSnapshot {
            security_profile: cfg.security_profile(), firewall_level: level,
            firewall_snapshot: cfg.firewall_snapshot.clone(), firewall_custom_highlights: highlights,
            door_port: self.door_port(), door: self.door(), door_paused: cfg.door_paused,
            default_route: cfg.default_route, default_model: cfg.default_model.clone(),
            local_server_url: cfg.local_server_url.clone(), door_model: cfg.door_model.clone(),
            smart_auto_failover: cfg.smart_auto_failover, chat_models: cfg.chat_models.clone(),
            private_words: cfg.private_words.clone(), local_voice_auto_speak: cfg.local_voice_auto_speak,
            local_use_downloaded_voice: cfg.local_use_downloaded_voice, neural_pii: cfg.neural_pii,
            response_effort: cfg.response_effort, welcomed: cfg.welcomed,
            completed_coding_agent_quickstart: cfg.completed_coding_agent_quickstart,
            venice_all_tiers: cfg.venice_all_tiers, venice_pays: cfg.venice_pays,
            proof_freshness: cfg.proof_freshness, free_memory: cfg.free_memory,
            quick_bar_shortcut: cfg.quick_bar_shortcut.clone(),
            quick_bar_refusal: self.quick_bar_refusal.lock().ok().and_then(|r| r.clone()),
            check_updates_automatically: cfg.check_updates_automatically,
            update_available: self.update_found.lock().ok().and_then(|v| v.clone()),
            unfiltered_local: cfg.unfiltered_local,
            project_profiles: cfg.project_profiles.clone(),
            active_project_id: cfg.active_project_id.map(|id| id.to_string()),
            near_share_traces: cfg.near_share_traces, local_use_memory: cfg.local_use_memory,
            local_sync_hermes_memory: cfg.local_sync_hermes_memory,
            local_share_machine_info: cfg.local_share_machine_info,
            wallet_terms_accepted: cfg.wallet_terms_accepted(),
            wallet_terms_accepted_at: cfg.wallet_terms_accepted_at.clone(),
            anon_funds_terms_accepted: cfg.anon_funds_terms_accepted(),
            anon_funds_terms_accepted_at: cfg.anon_funds_terms_accepted_at.clone(),
            spend_snapshot: SpendSnapshot::from(&core_spend), spend_policy: SpendPolicyDto::from(&cfg.spend_policy),
            platform: platform.to_string(), auto_withdraw_before_expiry: cfg.auto_withdraw_before_expiry,
            surplus_privacy_level: cfg.surplus_privacy_level, surplus_require_zdr: cfg.surplus_require_zdr,
            surplus_trusted_only: cfg.surplus_trusted_only, surplus_route_objective: cfg.surplus_route_objective,
            surplus_min_discount_pct: cfg.surplus_min_discount_pct, surplus_provider_pin: cfg.surplus_provider_pin.clone(),
            surplus_max_turn_micro_usd: cfg.surplus_max_turn_micro_usd,
            surplus_prefer_permit2_upto: cfg.surplus_prefer_permit2_upto,
            surplus_uncertain_payment: cfg.surplus_uncertain_payment.clone(),
            venice_uncertain_top_up: cfg.venice_uncertain_top_up.clone(),
            local_use_ai_profile: cfg.local_use_ai_profile,
            tray_credit_glance: self.parity.compute_tray_glance(cfg.deposit_expires),
            prime_tor: cfg.prime_tor, prime_team_id: cfg.prime_team_id.clone(),
            prime_show_gateway_models: cfg.prime_show_gateway_models,
            openrouter_require_zdr: cfg.openrouter_require_zdr,
            openrouter_allowed_hosts: cfg.openrouter_allowed_hosts.clone(),
            openrouter_attribution: cfg.openrouter_attribution,
            engy_require_zdr: cfg.engy_require_zdr, engy_allowed_regions: cfg.engy_allowed_regions.clone(),
            engy_request_toploc: cfg.engy_request_toploc, chutes_e2ee_enabled: cfg.chutes_e2ee_enabled,
        }
    }
    fn set_local_url(&self, url: Option<String>) -> Result<(), AppError> {
        self.local_upstream.set_local_server_url(url).map_err(|e| {
            session_log::note("model", format!("{e:?}"));
            AppError::InvalidInput(LOCAL_ONLY_WORDS.to_string())
        })
    }
    pub fn set_local_server_internal(&self, base_url: Option<String>, model: Option<String>) -> Result<AppStateSnapshot, AppError> {
        let cleaned = base_url.map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
        self.set_local_url(cleaned.clone())?;
        let updated = self.door_state.update_config(|cfg| {
            cfg.local_server_url = cleaned;
            if let Some(m) = model.as_deref().map(str::trim).filter(|s| !s.is_empty()) { cfg.default_model = m.to_string(); }
        });
        self.point_local_upstream()?;
        self.save_config_and_sync(&updated)?;
        Ok(self.snapshot())
    }
    fn point_local_upstream(&self) -> Result<(), AppError> {
        self.set_local_url(self.door_state.config().local_server_url.or_else(|| self.managed_llama.base_url()))
    }
    pub fn provider_credentials_status(&self) -> Result<ProviderCredentialsStatusDto, AppError> {
        let (has_near_key, has_venice_key, has_surplus_key, configured_providers, provider_key_meta) = {
            let g = lock_state(&self.credentials)?;
            let mut meta = std::collections::BTreeMap::new();
            for pid in g.configured_provider_ids() {
                if let Some(m) = g.provider_key_meta(&pid) { meta.insert(pid, m.clone()); }
            }
            (g.has_near_key(), g.has_venice_key(), g.has_surplus_key(), g.configured_provider_ids(), meta)
        };
        let near_path = locate_near_sidecar();
        let tor_addr = self.tor_manager.socks_addr();
        let cfg = self.door_state.config();
        let sender_available = if cfg.firewall_snapshot.token_tor {
            self.hyperv_supervisor.preflight().ready_to_boot
        } else { locate_sender_sidecar().is_some() };
        Ok(ProviderCredentialsStatusDto {
            has_near_key, has_venice_key, has_surplus_key, configured_providers, provider_key_meta,
            near_sidecar_available: near_path.is_some(),
            near_sidecar_path: near_path.map(|p| p.to_string_lossy().into_owned()),
            sender_sidecar_available: sender_available,
            tor_socks_available: tor_addr.is_some(),
            tor_socks_addr: tor_addr.map(|a| a.to_string()),
            active_local_server_url: cfg.local_server_url.or_else(|| self.managed_llama.base_url()),
        })
    }
    async fn ready_cloud_providers(&self) -> Result<Vec<cloak_core::DoorRoute>, AppError> {
        let cfg = self.door_state.config();
        let (has_near, has_venice, has_surplus, venice_w, surplus_w, tempo_addr) = {
            let g = lock_state(&self.credentials)?;
            (g.has_near_key(), g.has_venice_key(), g.has_surplus_key(),
             g.wallet_address_for_kind(WalletKind::Venice).is_some(),
             g.wallet_address_for_kind(WalletKind::Surplus).is_some(),
             g.wallet_address_for_kind(WalletKind::Tempo).map(str::to_string))
        };
        let mut ready = Vec::new();
        let token_ok = || funds::ensure_token_wallet(&cfg, self.vm_sender().is_some()).is_ok();
        if has_near { ready.push(DoorRoute::Near); }
        if match cfg.venice_pays { VenicePays::Key => has_venice, VenicePays::Wallet => venice_w && token_ok() } {
            ready.push(DoorRoute::Venice);
        }
        if cfg.security_profile().allows_route(DoorRoute::Surplus) && (has_surplus || (surplus_w && token_ok())) {
            ready.push(DoorRoute::Surplus);
        }
        if let Some(addr) = tempo_addr && cfg.security_profile().allows_token_inference() && cfg.wallet_terms_accepted()
            && let Ok(sender) = self.ensure_sender_client().await
            && let Ok(w) = sender.read_tempo_balance(&addr, self.load_tempo_deposit()).await
            && (w.deposit_remaining_micro_usd > 0 || w.balance_micro_usd >= w.least_deposit_micro_usd)
        { ready.push(DoorRoute::Tempo); }
        if cfg.security_profile().allows_zkapi() && cfg.wallet_terms_accepted()
            && let Some(zkapi) = self.current_zkapi_client()
            && let Ok(w) = zkapi.read_wallet().await
            && matches!(w.state(), cloak_door::ZkApiState::Ready | cloak_door::ZkApiState::Settling)
        { ready.push(DoorRoute::Zkapi); }
        Ok(ready)
    }
    async fn smart_private_suggestions(&self) -> Result<Vec<SmartPrivateSuggestionDto>, AppError> {
        let ready = self.ready_cloud_providers().await?;
        let profile = self.door_state.config().security_profile();
        Ok([SmartPrivatePreset::Coding, SmartPrivatePreset::Reasoning, SmartPrivatePreset::Fast].into_iter().map(|preset| {
            let first = self.door_state.smart_private_plan(preset, |r| ready.contains(&r)).first().copied();
            let suggested = match (profile, preset) {
                (SecurityProfile::AnonCloud, _) => DoorRoute::Zkapi,
                (_, SmartPrivatePreset::Reasoning) => DoorRoute::Near,
                _ => DoorRoute::Venice,
            };
            SmartPrivateSuggestionDto { preset, route: first.unwrap_or(suggested), ready: first.is_some() }
        }).collect())
    }
    pub fn list_rag_folders_internal(&self) -> Result<Vec<RagFolderDto>, AppError> {
        let summaries = lock_state(&self.rag_index)?.list_folders().map_err(logged("library", AppError::Rag))?;
        let wg = lock_state(&self.rag_watcher)?;
        Ok(summaries.into_iter().map(|s| {
            let watching = wg.as_ref().is_some_and(|w| w.is_watching(&s.id));
            RagFolderDto::from_core(s, watching)
        }).collect())
    }
    pub fn add_rag_folder_internal(&self, path: &str) -> Result<RagFolderDto, AppError> {
        let trimmed = path.trim();
        if trimmed.is_empty() { return Err(AppError::InvalidInput("Choose a folder.".to_string())); }
        let summary = lock_state(&self.rag_index)?.add_and_index_folder(Path::new(trimmed)).map_err(logged("library", AppError::Rag))?;
        let watching = lock_state(&self.rag_watcher)?.as_mut().is_some_and(|w| w.watch_folder(&summary.id, Path::new(&summary.path)).is_ok());
        Ok(RagFolderDto::from_core(summary, watching))
    }
    fn restore_settings(&self) -> Result<(), AppError> {
        let _ = self.managed_llama.stop();
        let updated = self.door_state.update_config(|cfg| {
            let mut chat_models = std::mem::take(&mut cfg.chat_models);
            chat_models.remove(&DoorRoute::Near);
            let mut restored = CloakConfig {
                door_port: cfg.door_port, welcomed: cfg.welcomed,
                completed_coding_agent_quickstart: cfg.completed_coding_agent_quickstart,
                chat_models, project_profiles: std::mem::take(&mut cfg.project_profiles),
                wallet_terms_version: cfg.wallet_terms_version,
                wallet_terms_accepted_at: cfg.wallet_terms_accepted_at.take(),
                anon_funds_terms_version: cfg.anon_funds_terms_version,
                anon_funds_terms_accepted_at: cfg.anon_funds_terms_accepted_at.take(),
                spend_policy: cfg.spend_policy.clone(), quick_bar_shortcut: cfg.quick_bar_shortcut.take(),
                offline_data_levels: std::mem::take(&mut cfg.offline_data_levels),
                deposit_expires: cfg.deposit_expires, venice_pays: cfg.venice_pays,
                surplus_uncertain_payment: cfg.surplus_uncertain_payment.take(),
                venice_uncertain_top_up: cfg.venice_uncertain_top_up.take(),..CloakConfig::default()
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
        let summary = lock_state(&self.rag_index)?.reindex_folder(folder_id).map_err(logged("library", AppError::Rag))?;
        let watching = self.rag_watcher.lock().ok().and_then(|g| g.as_ref().map(|w| w.is_watching(&summary.id))).unwrap_or(false);
        Ok(RagFolderDto::from_core(summary, watching))
    }
    pub fn rag_index_size_internal(&self) -> Result<RagIndexSize, AppError> {
        lock_state(&self.rag_index)?.index_size().map_err(logged("library", AppError::Rag))
    }
    pub fn clear_rag_index_internal(&self) -> Result<RagIndexSize, AppError> {
        self.workspace_runs.invalidate();
        let mut g = lock_state(&self.rag_index)?;
        g.clear().map_err(logged("library", AppError::Rag))?;
        g.index_size().map_err(logged("library", AppError::Rag))
    }
    pub fn search_rag_internal(&self, query: &str, limit: usize) -> Result<Vec<cloak_core::RagHit>, AppError> {
        self.search_rag_scoped(query, limit, None)
    }
    pub async fn embed_query_if_ready(&self, query: &str) -> Option<Vec<f32>> {
        let base = self.managed_llama.status().base_url.or_else(|| self.door_state.config().local_server_url.clone())?;
        let client = LocalLoopbackClient::new(base).ok()?;
        let body = serde_json::to_vec(&serde_json::json!({ "input": query })).ok()?;
        let raw = tokio::time::timeout(Duration::from_millis(1200), client.embeddings(&body)).await.ok()?.ok()?;
        let parsed: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        let arr = parsed.get("data")?.as_array()?.first()?.get("embedding")?.as_array()?;
        let vec: Vec<f32> = arr.iter().filter_map(|v| v.as_f64().map(|f| f as f32)).collect();
        (!vec.is_empty()).then_some(vec)
    }
    pub fn search_rag_scoped(&self, query: &str, limit: usize, approved_folders: Option<&[String]>) -> Result<Vec<cloak_core::RagHit>, AppError> {
        let guard = lock_state(&self.rag_index)?;
        let Some(folders) = approved_folders else {
            return guard.hybrid_search(None, query, None, limit).map_err(|e| AppError::Rag(e.to_string()));
        };
        let norm = |s: &str| s.trim().trim_end_matches(['/', '\\']).replace('\\', "/").to_ascii_lowercase();
        let wanted: HashSet<String> = folders.iter().map(|f| norm(f)).collect();
        let allowed_ids: HashSet<String> = guard.list_folders().map_err(logged("library", AppError::Rag))?
            .into_iter().filter(|f| wanted.contains(&norm(&f.id)) || wanted.contains(&norm(&f.path))).map(|f| f.id).collect();
        if allowed_ids.is_empty() { return Ok(Vec::new()); }
        let mut hits = guard.hybrid_search(None, query, None, limit.saturating_mul(4).max(16)).map_err(|e| AppError::Rag(e.to_string()))?;
        hits.retain(|hit| allowed_ids.contains(&hit.folder_id));
        hits.truncate(limit);
        Ok(hits)
    }
    fn key_fingerprint_for(&self, app_id: Uuid) -> String {
        if let Ok(g) = self.persisted_apps.lock() && let Some(r) = g.iter().find(|r| r.id == app_id) {
            return format_key_fingerprint(&r.key_sha256_hex);
        }
        "cloak-•••".to_string()
    }
    pub fn list_connected_apps_dto(&self) -> Vec<ConnectedAppDto> {
        let (cfg, spend) = (self.door_state.config(), self.door_state.spend_snapshot());
        let (profile, default_route) = (cfg.security_profile(), cfg.default_route);
        self.door_state.list_apps().iter()
            .map(|a| ConnectedAppDto::from_core(a, self.key_fingerprint_for(a.id), default_route, profile, spend.spend_summary_for(a.id)))
            .collect()
    }
    pub fn create_connected_app_internal(&self, display_name: String) -> Result<CreatedAppResponse, AppError> {
        let one_time_api_key = generate_app_api_key();
        let record = ConnectedAppRecord::new(display_name, &one_time_api_key);
        let (core_dto, fp) = (record.to_dto(), format_key_fingerprint(&record.key_sha256_hex));
        self.door_state.insert_app_record(record.clone());
        self.door_nudge.notify_one();
        let snap = { let mut g = lock_state(&self.persisted_apps)?; g.push(record); g.clone() };
        self.save_apps_snapshot(&snap)?;
        self.emit_apps_changed();
        let cfg = self.door_state.config();
        Ok(CreatedAppResponse {
            app: ConnectedAppDto::from_core(&core_dto, fp, cfg.default_route, cfg.security_profile(), cloak_core::AppSpendSummary::default()),
            one_time_api_key,
        })
    }
    pub fn remove_connected_app_internal(&self, app_id: Uuid) -> Result<bool, AppError> {
        let removed_door = self.door_state.remove_app(app_id);
        self.door_nudge.notify_one();
        let (removed_store, snap) = {
            let mut g = lock_state(&self.persisted_apps)?;
            let before = g.len();
            g.retain(|r| r.id != app_id);
            (g.len() < before, g.clone())
        };
        if let Ok(mut links) = self.tool_app_links.lock() { links.retain(|_, v| *v != app_id); }
        if removed_door || removed_store { self.save_apps_snapshot(&snap)?; self.emit_apps_changed(); Ok(true) } else { Ok(false) }
    }
    fn update_app_policy(&self, app_id: Uuid, change: impl FnOnce(&mut ConnectedAppPolicy)) -> Result<(), AppError> {
        let mut g = lock_state(&self.persisted_apps)?;
        let mut records = g.clone();
        let rec = records.iter_mut().find(|r| r.id == app_id)
            .ok_or_else(|| AppError::NotFound("That app isn't connected anymore.".to_string()))?;
        change(&mut rec.policy);
        let policy = rec.policy.clone();
        self.save_apps_snapshot(&records)?;
        *g = records;
        self.door_state.set_app_policy(app_id, policy);
        self.door_nudge.notify_one();
        self.emit_apps_changed();
        Ok(())
    }
    fn remove_apps_matching_tool(&self, tool_id: &str, tool_name: &str) -> Result<bool, AppError> {
        let linked = self.tool_app_links.lock().ok().and_then(|mut m| m.remove(tool_id));
        let wsl_label = format!("{tool_name} (WSL2)");
        let mut ids: Vec<Uuid> = self.door_state.list_apps().into_iter()
            .filter(|a| a.name == tool_name || a.name == wsl_label).map(|a| a.id).collect();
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
        let mut combined: Vec<ActivityEntryDto> = self.door_state.list_recent_activity().into_iter().map(ActivityEntryDto::from).collect();
        if let Ok(g) = self.ui_activity.lock() { combined.extend(g.iter().cloned()); }
        combined.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        combined.truncate(cloak_door::MAX_ACTIVITY_ENTRIES);
        combined
    }
    pub fn scrub_text(&self, text: &str, mask_entities: bool) -> ScrubPreviewResult {
        let cfg = self.door_state.config();
        scrub_with_cloak_core(text, mask_entities, &cfg.effective_private_words(None))
    }
    pub fn wire_coding_tool_internal(&self, tool_id: &str) -> Result<WireOutcome, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id)
            .ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".to_string()))?;
        let base_url = format!("http://127.0.0.1:{}", self.door_port());
        let openai_base_url = format!("{base_url}/v1");
        let detected = LocalToolDetector::detect_installed(&self.home_dir, &base_url, &openai_base_url, None, true)
            .into_iter().find(|t| t.id == spec.id)
            .unwrap_or_else(|| DetectedCodingTool {
                id: spec.id.to_string(), name: spec.name.to_string(),
                path: spec.binaries.first().copied().unwrap_or(spec.id).to_string(),
                wired: false, wsl: false,
            });
        let _ = self.remove_apps_matching_tool(spec.id, spec.name)?;
        let created = self.create_connected_app_internal(spec.name.to_string())?;
        if let Ok(id) = Uuid::parse_str(&created.app.id) && let Ok(mut links) = self.tool_app_links.lock() {
            links.insert(spec.id.to_string(), id);
        }
        let backups = self.backups_dir();
        let hp = (spec.id == "hermes").then(|| HermesModelProfile::from_config(&self.door_state.config()));
        let outcome = AgentAutoWirer::wire_with_options(&detected, &base_url, &openai_base_url, &created.one_time_api_key, &self.home_dir, Some(&backups), TargetShell::current(), hp.as_ref())
            .map_err(logged("apps", AppError::AgentWire))?;
        Ok(outcome)
    }
    pub fn unwire_coding_tool_internal(&self, tool_id: &str) -> Result<bool, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id)
            .ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".to_string()))?;
        let restored = AgentAutoWirer::unwire(spec.id, &self.home_dir, Some(&self.backups_dir())).map_err(logged("apps", AppError::AgentWire))?;
        let removed = self.remove_apps_matching_tool(spec.id, spec.name)?;
        Ok(restored || removed)
    }
    pub async fn compute_wallet_balances(&self) -> Result<ChainBalanceSummaryDto, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();
        let (mut addresses, has_near_key, has_venice_key) = {
            let g = lock_state(&self.credentials)?;
            (ChainWalletAddresses {
                arc: g.wallet_address_for_kind(WalletKind::Arc).map(str::to_string),
                base: g.wallet_address_for_kind(WalletKind::Venice).map(str::to_string),
                tempo: g.wallet_address_for_kind(WalletKind::Tempo).map(str::to_string),
                ethereum: None,
            }, g.has_near_key(), g.has_venice_key())
        };
        let mut inputs = ChainBalanceInputs {
            profile, venice_key_saved: has_venice_key, venice_uses_key: cfg.venice_pays == VenicePays::Key,
            near_key_saved: has_near_key, ..Default::default()
        };
        if profile == SecurityProfile::LocalOnly || !cfg.wallet_terms_accepted() {
            return Ok(ChainBalanceSummaryDto::from_core(ChainBalanceSummary::compute(&inputs), &addresses));
        }
        if profile.allows_token_inference() && (addresses.base.is_some() || addresses.tempo.is_some() || addresses.arc.is_some())
            && let Ok(sender) = self.ensure_sender_client().await
        {
            if let Some(ref tempo_addr) = addresses.tempo {
                let deposit = self.load_tempo_deposit();
                if let Ok(snap) = sender.read_tempo_balance(tempo_addr, deposit.clone()).await {
                    inputs.boundless_wallet_micro_usd = snap.balance_micro_usd;
                    inputs.boundless_deposit_micro_usd = snap.deposit_remaining_micro_usd;
                    if snap.deposit_gone && let Some(prev) = &deposit { self.forget_tempo_deposit_if_unchanged(prev); }
                }
            }
            if let Some(ref base_addr) = addresses.base && let Ok(m) = sender.read_venice_base_balance(base_addr).await {
                inputs.venice_wallet_micro_usd = m;
            }
            if let Some(ref arc_addr) = addresses.arc && let Ok(s) = sender.read_arc_balance(arc_addr).await {
                inputs.arc_bridge_micro_usd = s.erc20_micro_usd;
            }
        }
        if profile.allows_zkapi() && let Some(zkapi) = self.current_zkapi_client()
            && let Ok(w) = zkapi.read_wallet().await && let Ok(wei) = w.funding.eth_balance.parse::<u128>()
        {
            inputs.zkapi_private_gwei = w.withdrawal.private_balance;
            inputs.zkapi_funding_wei = wei;
            if is_valid_evm_address(&w.funding.address) { addresses.ethereum = Some(w.funding.address); }
        }
        Ok(ChainBalanceSummaryDto::from_core(ChainBalanceSummary::compute(&inputs), &addresses))
    }
    pub async fn quote_chain_bridge_internal(&self, request: BridgeQuoteRequestDto) -> Result<BridgeQuoteDto, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();
        if profile != SecurityProfile::PrivateCloud {
            return Err(AppError::SecurityProfileBlocked(CrossRailBridgeViolation::ProfileBlocked(profile).to_string()));
        }
        if request.origin == request.destination {
            return Err(AppError::InvalidInput(CrossRailBridgeViolation::SameChain(request.origin).to_string()));
        }
        if cfg.spend_policy.enabled {
            for net in [request.origin.network_id(), request.destination.network_id()] {
                if !cfg.spend_policy.allowed_networks.contains(&net) {
                    return Err(AppError::SecurityProfileBlocked(CrossRailBridgeViolation::NetworkBlocked(net).to_string()));
                }
            }
        }
        let amount_atomic = request.origin.parse_atomic_amount(&request.amount_text)
            .ok_or_else(|| AppError::InvalidInput(format!("Enter a valid positive {} amount.", request.origin.symbol())))?;
        let custom_recipient = request.custom_recipient.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if let Some(ref custom) = custom_recipient && !is_valid_evm_address(custom) {
            return Err(AppError::InvalidInput(CrossRailBridgeViolation::InvalidRecipient.to_string()));
        }
        let (origin_opt, dest_opt) = {
            let g = lock_state(&self.credentials)?;
            (wallet_kind_for_asset(request.origin).and_then(|k| g.wallet_address_for_kind(k)).map(str::to_string),
             wallet_kind_for_asset(request.destination).and_then(|k| g.wallet_address_for_kind(k)).map(str::to_string))
        };
        let zkapi_eth = if request.origin == BridgeAsset::EthereumEth || (request.destination == BridgeAsset::EthereumEth && custom_recipient.is_none()) {
            match self.current_zkapi_client() {
                Some(zk) => zk.read_wallet().await.ok().map(|w| w.funding.address).filter(|a| is_valid_evm_address(a)),
                None => None,
            }
        } else { None };
        let origin_addr = match request.origin {
            BridgeAsset::EthereumEth => zkapi_eth.clone().ok_or_else(|| AppError::Bridge("Bridging from ETH uses your zkAPI funding wallet. Start the Sealed VM in Private Cloud first.".to_string()))?,
            _ => origin_opt.ok_or_else(|| missing_bridge_wallet(request.origin))?,
        };
        let recipient = if let Some(c) = custom_recipient { c }
            else if request.destination == BridgeAsset::EthereumEth {
                zkapi_eth.ok_or_else(|| AppError::Bridge("Start the Sealed VM in Private Cloud, or enter a custom Ethereum address.".to_string()))?
            } else {
                dest_opt.ok_or_else(|| AppError::Bridge(format!("Create or open your {} wallet in Private Cloud first, or enter a custom address.", request.destination.short_label())))?
            };
        let quote = self.ensure_sender_client().await?
            .relay_quote(request.origin, request.destination, &origin_addr, &recipient, &amount_atomic).await
            .map_err(|e| { note_failure("bridge", &e); AppError::Bridge(e.message) })?;
        CrossRailBridgePolicy::validate(profile, &cfg.spend_policy, request.origin, request.destination, &recipient, &quote)
            .map_err(|v| AppError::Bridge(v.to_string()))?;
        let dto = BridgeQuoteDto::from_core(request.origin, request.destination, &quote);
        let cached = CachedBridgeQuote {
            origin: request.origin, destination: request.destination, recipient, quote,
            fee_usd: dto.fee_usd.clone(), amount_micros: request.origin.parse_stablecoin_micros(&request.amount_text),
        };
        let mut cache = lock_state(&self.cached_bridge_quotes)?;
        if cache.len() >= 32 { cache.clear(); }
        cache.insert(dto.request_id.clone(), cached);
        Ok(dto)
    }
    pub async fn execute_chain_bridge_internal(&self, request: BridgeExecuteRequestDto) -> Result<BridgeTransferRecordDto, AppError> {
        let trimmed_id = request.request_id.trim();
        if !is_valid_relay_request_id(trimmed_id) { return Err(AppError::InvalidInput(BAD_QUOTE_WORDS.to_string())); }
        let cached = lock_state(&self.cached_bridge_quotes)?.get(trimmed_id).cloned()
            .ok_or_else(|| AppError::Bridge("This quote expired. Get a new quote.".to_string()))?;
        if cached.origin != request.origin || cached.destination != request.destination {
            return Err(AppError::Bridge("The networks changed after this quote. Get a new quote.".to_string()));
        }
        if let Some(custom) = request.custom_recipient.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && !custom.eq_ignore_ascii_case(&cached.recipient)
        { return Err(AppError::Bridge("The recipient changed after this quote. Get a new quote.".to_string())); }
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();
        CrossRailBridgePolicy::validate(profile, &cfg.spend_policy, cached.origin, cached.destination, &cached.recipient, &cached.quote)
            .map_err(|v| AppError::SecurityProfileBlocked(v.to_string()))?;
        let origin_wallet_kind = wallet_kind_for_asset(cached.origin)
            .ok_or_else(|| AppError::Bridge("Bridging from ETH isn't available on Windows yet. Choose another network to send from.".to_string()))?;
        let amount_micros = cached.amount_micros.or_else(|| cached.origin.parse_stablecoin_micros(&request.amount_text))
            .ok_or_else(|| AppError::InvalidInput("Bridge amount must be a positive stablecoin value.".to_string()))?;
        if let Some(err) = lock_state(&self.bridge_journal)?.corruption_error() { return Err(AppError::Storage(err.to_string())); }
        let _tempo_lock = if cached.origin == BridgeAsset::TempoUsdce { Some(self.tempo_gate.lock().await) } else { None };
        let private_key_hex = Zeroizing::new(lock_state(&self.credentials)?.wallet_private_key_for_kind(origin_wallet_kind)
            .map(str::to_string).ok_or_else(|| missing_bridge_wallet(cached.origin))?);
        let sender = self.ensure_sender_client().await?;
        let execution = sender.execute_validated_bridge(
            profile, &cfg.spend_policy, cached.origin, cached.destination, &cached.recipient, &cached.quote, &private_key_hex, amount_micros,
        ).await.map_err(|e| { note_failure("bridge", &e); AppError::Bridge(e.message) })?;
        drop(private_key_hex);
        if let Ok(mut cache) = self.cached_bridge_quotes.lock() { cache.remove(trimmed_id); }
        let now = Utc::now();
        let (origin_tx_hash, initial_status) = match execution {
            ValidatedBridgeExecution::Deposit(r) => (Some(r.tx_hash), "pending".to_string()),
            ValidatedBridgeExecution::Permit(r) => (None, normalize_bridge_status(&r.status)),
        };
        let record = BridgeTransferRecord {
            request_id: cached.quote.request_id.clone(), origin: cached.origin, destination: cached.destination,
            amount_in_formatted: cached.quote.amount_in_formatted.clone(), amount_in_symbol: cached.quote.amount_in_symbol.clone(),
            amount_out_formatted: cached.quote.amount_out_formatted.clone(), amount_out_symbol: cached.quote.amount_out_symbol.clone(),
            recipient: cached.recipient.clone(), deposit_address: cached.quote.deposit_address.clone(),
            origin_tx_hash, destination_tx_hash: None, status: initial_status, created_at: now, updated_at: now,
            gasless_permit: matches!(cached.quote.execution_kind, BridgeExecutionKind::BaseEip3009Permit),
        };
        lock_state(&self.bridge_journal)?.record(record.clone()).map_err(|_| {
            AppError::Storage("The bridge was sent, but Cloak couldn't save it in your history. Check free space.".to_string())
        })?;
        if let Ok(mut fees) = self.bridge_fee_cache.lock() { fees.insert(record.request_id.clone(), cached.fee_usd.clone()); }
        let dto = BridgeTransferRecordDto::from_core(&record, Some(cached.fee_usd));
        self.record_ui_activity(ActivityEntryDto {
            id: Uuid::new_v4().to_string(), timestamp: now.to_rfc3339(), app_name: "Cross-Rail Bridge".to_string(),
            route: DoorRoute::Tempo, model: "Relay.link".to_string(), status: "allowed".to_string(),
            secrets_blocked: 0, entities_masked: 0, secret_kinds: Vec::new(), cost_micro_usd: 0,
            summary: dto.summary.clone(), destination_host: "api.relay.link".to_string(),
            privacy_mode: if record.gasless_permit { "Gasless EIP-3009 permit" } else { "Validated Relay deposit" }.to_string(),
            signature_status: None,
            redacted_wire_preview: format!("Bridge intent {} submitted (signing key remained strictly local).", record.request_id),
        });
        Ok(dto)
    }
    pub fn list_bridge_transfers_internal(&self) -> Result<Vec<BridgeTransferRecordDto>, AppError> {
        let (journal, fees) = (lock_state(&self.bridge_journal)?, lock_state(&self.bridge_fee_cache)?);
        Ok(journal.records().iter().map(|r| BridgeTransferRecordDto::from_core(r, fees.get(&r.request_id).cloned())).collect())
    }
    pub async fn refresh_bridge_transfer_status_internal(&self, request_id: &str) -> Result<BridgeTransferRecordDto, AppError> {
        const MISSING: &str = "Couldn't find this bridge transfer.";
        funds::ensure_token_wallet(&self.door_state.config(), self.vm_sender().is_some())?;
        let trimmed = request_id.trim();
        if !is_valid_relay_request_id(trimmed) { return Err(AppError::InvalidInput(MISSING.to_string())); }
        {
            let j = lock_state(&self.bridge_journal)?;
            if let Some(err) = j.corruption_error() { return Err(AppError::Storage(err.to_string())); }
            if j.get(trimmed).is_none() { return Err(AppError::NotFound(MISSING.to_string())); }
        }
        let status = self.ensure_sender_client().await?.relay_status(trimmed).await
            .map_err(|e| { note_failure("bridge", &e); AppError::Bridge(e.message) })?;
        let updated = lock_state(&self.bridge_journal)?
            .update_status(trimmed, &normalize_bridge_status(&status.status), status.in_tx_hashes.first().cloned(), status.tx_hashes.first().cloned())
            .map_err(|_| AppError::Storage("Couldn't save this transfer's status. Check free space, then try again.".to_string()))?
            .ok_or_else(|| AppError::NotFound(MISSING.to_string()))?;
        let cached_fee = self.bridge_fee_cache.lock().ok().and_then(|m| m.get(trimmed).cloned());
        Ok(BridgeTransferRecordDto::from_core(&updated, cached_fee))
    }
    pub fn list_gguf_catalog_internal(&self) -> Result<GgufCatalogSnapshotDto, AppError> {
        let models_dir = default_models_dir(&self.data_dir);
        let installed = scan_installed_models(&models_dir, None).map_err(logged("model", AppError::Model))?;
        let (llama_status, llama_path) = (self.managed_llama.status(), locate_llama_server());
        let mut active_downloads: Vec<String> = self.downloads.lock().ok().map(|g| g.keys().cloned().collect()).unwrap_or_default();
        active_downloads.sort();
        let pinned_ids: HashSet<String> = self.pinned_model_ids_internal().into_iter().collect();
        let catalog_specs: Vec<_> = installed.iter().map(|m| m.spec.clone()).collect();
        let ram_bytes = detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824);
        let rec_ids: HashSet<String> = recommended_for_hardware(&catalog_specs, ram_bytes, u32::MAX).into_iter().map(|m| m.id).collect();
        let mut models: Vec<GgufModelStatusDto> = installed.iter().map(|st| {
            let mut dto = GgufModelStatusDto::from(st);
            dto.pinned = pinned_ids.contains(&dto.id);
            dto.hardware_recommended = rec_ids.contains(&dto.id);
            dto.gguf_capabilities = extract_gguf_capabilities(st.weights_path.as_deref(), st.spec.has_mmproj, !st.spec.drafters.is_empty());
            dto
        }).collect();
        let overrides = self.user_model_overrides_internal();
        for ov in &overrides.overrides {
            if let Some(existing) = models.iter_mut().find(|m| m.id == ov.id) {
                if ov.pinned { existing.pinned = true; }
                if let Some(name) = &ov.display_name { existing.name = name.clone(); }
                if let Some(ctx) = ov.ctx_size { existing.tested_context = format!("{}k", (ctx / 1024).max(1)); }
            } else if let Some(path) = &ov.gguf_path {
                models.push(build_custom_override_model_dto(ov, path, pinned_ids.contains(&ov.id)));
            }
        }
        Ok(GgufCatalogSnapshotDto {
            gpu_backend: if llama_status.running { llama_status.gpu_backend.label() } else { "Automatic (CPU / Vulkan)" }.to_string(),
            models_dir: models_dir.to_string_lossy().into_owned(),
            llama_server_available: llama_path.is_some(),
            llama_server_path: llama_path.map(|p| p.to_string_lossy().into_owned()),
            memory_gb: detect_system_memory_gib(),
            models,
            active_downloads,
        })
    }
    pub fn local_models_enhanced_internal(&self) -> Result<LocalModelsEnhancedDto, AppError> {
        let catalog = self.list_gguf_catalog_internal()?;
        let recommended_model_ids = catalog.models.iter().filter(|m| m.hardware_recommended).map(|m| m.id.clone()).collect();
        let pinned_model_ids = catalog.models.iter().filter(|m| m.pinned).map(|m| m.id.clone()).collect();
        Ok(LocalModelsEnhancedDto {
            catalog, recommended_model_ids, pinned_model_ids,
            user_overrides: self.user_model_overrides_internal(),
            kv_cache: self.kv_cache_status_internal(),
            memory_governor: self.memory_governor.snapshot(),
        })
    }
    pub async fn check_local_model_updates_internal(&self, base_url: &str) -> Result<Vec<ModelUpdateInfo>, AppError> {
        let profile = self.door_state.config().security_profile();
        require_clearnet_allowed(profile, "Model update checks")?;
        let models_dir = default_models_dir(&self.data_dir);
        let installed = tokio::task::spawn_blocking(move || scan_installed_models(&models_dir, None))
            .await.map_err(|e| AppError::Model(e.to_string()))?.map_err(logged("model", AppError::Model))?;
        check_model_updates(profile, &installed, base_url).await.map_err(logged("model", AppError::Model))
    }
    fn pinned_models_path(&self) -> PathBuf { self.data_dir.join("pinned-models.json") }
    pub fn pinned_model_ids_internal(&self) -> Vec<String> {
        let mut ids: Vec<String> = fs::read(self.pinned_models_path()).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for ov in self.user_model_overrides_internal().overrides {
            if ov.pinned && !ids.contains(&ov.id) { ids.push(ov.id); }
        }
        ids
    }
    pub fn toggle_pin_local_model_internal(&self, model_id: &str) -> Result<Vec<String>, AppError> {
        let id = model_id.trim();
        if !is_safe_model_id(id) { return Err(AppError::InvalidInput(format!("Invalid model id '{id}'."))); }
        let mut ids: Vec<String> = fs::read(self.pinned_models_path()).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if let Some(pos) = ids.iter().position(|x| x == id) { ids.remove(pos); } else { ids.push(id.to_string()); }
        let bytes = serde_json::to_vec_pretty(&ids).map_err(|e| AppError::Storage(e.to_string()))?;
        write_owner_only_atomically(&self.pinned_models_path(), &bytes).map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(ids)
    }
    pub fn user_model_overrides_internal(&self) -> UserModelOverridesReport { load_user_model_overrides(&self.user_overrides_path) }
    pub fn ensure_user_model_overrides_template(&self) -> Result<PathBuf, AppError> {
        if let Some(parent) = self.user_overrides_path.parent() {
            storage::make_owner_only_dir(parent).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        if !self.user_overrides_path.exists() {
            const TEMPLATE: &str = "# Regents Cloak custom local model overrides (~/.config/regents-cloak/models.user.toml)\n\
# Uncomment to register custom/obliterated local GGUFs (e.g. RedCat, ARTEX) or tune context/MoE/speculative decoding.\n\n\
# [models.redcat-custom]\n\
# display_name = \"RedCat Custom 8B\"\n\
# gguf_path = \"/path/to/redcat-8b-q4_k_m.gguf\"\n\
# ctx_size = 16384\n\
# temp = 0.6\n\
# cache_type_k = \"q8_0\"\n\
# cache_type_v = \"q8_0\"\n\
# spec_draft_model = \"/path/to/draft-0.5b.gguf\"\n\
# moe_resident_ratio = 0.75\n\
# pinned = true\n";
            write_owner_only_atomically(&self.user_overrides_path, TEMPLATE.as_bytes()).map_err(|e| AppError::Storage(e.to_string()))?;
        }
        Ok(self.user_overrides_path.clone())
    }
    pub fn kv_cache_status_internal(&self) -> EncryptedKvCacheStatus {
        self.kv_cache.lock().unwrap_or_else(PoisonError::into_inner).status()
    }
    pub fn shred_kv_cache_internal(&self) -> Result<usize, AppError> {
        self.kv_cache.lock().unwrap_or_else(PoisonError::into_inner).shred_all().map_err(|e| AppError::Storage(e.to_string()))
    }
    pub fn set_kv_cache_persistent_internal(&self, persistent: bool) -> Result<EncryptedKvCacheStatus, AppError> {
        let _ = self.shred_kv_cache_internal();
        let mode_path = self.data_dir.join("kv-cache-mode.txt");
        write_owner_only_atomically(&mode_path, if persistent { b"sealed" } else { b"ephemeral" })
            .map_err(|e| AppError::Storage(e.to_string()))?;
        let next = Arc::new(open_kv_cache_for_dir(&self.data_dir));
        let status = next.status();
        *self.kv_cache.lock().unwrap_or_else(PoisonError::into_inner) = next;
        Ok(status)
    }
    pub fn delete_gguf_model_internal(&self, model_id: &str) -> Result<bool, AppError> {
        let trimmed = model_id.trim();
        if !is_safe_model_id(trimmed) { return Err(AppError::Model(ModelError::UnsafePath(trimmed.to_string()).to_string())); }
        let st = self.managed_llama.status();
        if st.running && st.model_id.as_deref() == Some(trimmed) { let _ = self.managed_llama.stop(); self.point_local_upstream()?; }
        let models_dir = default_models_dir(&self.data_dir);
        let deleted = match load_curated_catalog(None) {
            Ok(cat) => {
                let outcome = delete_model_preserving_shared_sidecars(&models_dir, trimmed, &cat)
                    .map_err(logged("model", AppError::Model))?;
                outcome.removed_dir || !outcome.removed_files.is_empty()
            }
            Err(_) => delete_model_files(&models_dir, trimmed).map_err(logged("model", AppError::Model))?,
        };
        self.clear_model_stop(trimmed);
        Ok(deleted)
    }
    fn set_model_stop(&self, stop: Option<ModelStopDto>) { *self.model_stop.lock().unwrap_or_else(PoisonError::into_inner) = stop; }
    fn clear_model_stop(&self, model_id: &str) {
        let mut stop = self.model_stop.lock().unwrap_or_else(PoisonError::into_inner);
        if stop.as_ref().is_some_and(|s| s.model_id == model_id) { *stop = None; }
    }
    fn stop_download(&self, model_id: &str, stop: DownloadStop) -> Result<bool, AppError> {
        let sender = lock_state(&self.downloads)?.get_mut(model_id.trim()).and_then(Option::take);
        Ok(sender.is_some_and(|tx| tx.send(stop).is_ok()))
    }
    fn is_downloading(&self, model_id: &str) -> bool { self.downloads.lock().ok().is_some_and(|g| g.contains_key(model_id.trim())) }
    pub fn managed_llama_status_dto(&self, status: cloak_door::ManagedLlamaStatus) -> ManagedLlamaStatusDto {
        ManagedLlamaStatusDto::new(status, self.model_stop.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }
    pub fn phase3_runtime_status(&self) -> Phase3RuntimeStatusDto { self.phase3_status_for_vm(self.hyperv_supervisor.status()) }
    fn phase3_status_for_vm(&self, vm: cloak_core::VmStatus) -> Phase3RuntimeStatusDto {
        let cover = CoverTrafficPolicy::embedded();
        Phase3RuntimeStatusDto::from_core(
            self.tor_manager.status(), cover.locked_on_for_zkapi(), cover.target_count(), self.hyperv_supervisor.preflight(), vm,
        )
    }
    pub fn start_tor_daemon_internal(&self) -> Result<Phase3RuntimeStatusDto, AppError> {
        if self.door_state.config().security_profile() == SecurityProfile::LocalOnly {
            return Err(AppError::SecurityProfileBlocked("Tor is off under Local PC only. Switch Allowed connections to zkAPI only or Cloud allowed in General.".to_string()));
        }
        self.tor_manager.start(|b| pins::check(pins::PINS, pins::TOR, Some(b))).map_err(|e| {
            session_log::note("tor", format!("the detail: {e:?}"));
            AppError::Runtime(e.to_string())
        })?;
        Ok(self.phase3_runtime_status())
    }
    pub fn stop_tor_daemon_internal(&self) -> Phase3RuntimeStatusDto { let _ = self.tor_manager.stop(); self.phase3_runtime_status() }
    pub fn start_zkapi_vm_internal(&self) -> Result<Phase3RuntimeStatusDto, AppError> {
        if !self.door_state.config().security_profile().allows_zkapi() {
            return Err(AppError::SecurityProfileBlocked("The Sealed VM is off under Local PC only. Switch Allowed connections to zkAPI only or Cloud allowed in General.".to_string()));
        }
        let vm = self.hyperv_supervisor.start(|g: &HyperVGuestConfig| {
            pins::check(pins::PINS, pins::KERNEL, Some(&g.kernel_path))?;
            pins::check(pins::PINS, pins::INITRD, Some(&g.initrd_path))
        }).map_err(|e| { session_log::note("vm", format!("the detail: {e:?}")); AppError::Runtime(e.to_string()) })?;
        self.vm_memory_reclaimed.store(false, Ordering::SeqCst);
        if let Some(id) = vm.vm_id.as_deref() { self.agent_tasks.vm_started(self, id); self.guest_tor.vm_started(self, id); }
        #[cfg(windows)]
        {
            let make_vsock_opener = |port: u32, timeout: Option<Duration>, label: &'static str, on_err: fn() -> cloak_door::DoorFailure| -> cloak_door::PayStreamOpener {
                let supervisor = Arc::clone(&self.hyperv_supervisor);
                Arc::new(move || {
                    let vsock_err = |detail: String| { session_log::note("vm", format!("could not reach {label} in the Sealed VM: {detail}")); on_err() };
                    let stream = supervisor.connect_vsock_port(port).map_err(|e| vsock_err(format!("{e:?}")))?;
                    if let Some(t) = timeout { let _ = stream.set_read_timeout(Some(t)); let _ = stream.set_write_timeout(Some(t)); }
                    let peer = stream.try_clone().map_err(|e| vsock_err(format!("{e:?}")))?;
                    Ok(cloak_door::PayConnection { stream: Box::new(stream), hang_up: Box::new(move || { let _ = peer.shutdown(std::net::Shutdown::Both); }) })
                })
            };
            if vm.vm_id.is_some() {
                let opener = make_vsock_opener(cloak_core::VSOCK_PORT_SENDER, Some(cloak_door::SENDER_IO_TIMEOUT), "the sender", cloak_door::cloak_stopped);
                self.composite_upstream.set_vm_sender_client(Some(Arc::new(SenderSidecarClient::with_opener(opener))));
            }
            if vm.zkapi_ready {
                let opener = make_vsock_opener(cloak_core::VSOCK_PORT_PAY, None, "zkAPI", || {
                    cloak_door::DoorFailure::new(cloak_door::DoorFailure::connected_apps_paused().status, "zkapi_unreachable", "Cloak couldn't reach the Sealed VM. Start it again in Private Cloud.")
                });
                self.set_zkapi_client(Some(Arc::new(ZkApiClient::with_opener(opener))));
            } else { self.set_zkapi_client(None); }
        }
        Ok(self.phase3_status_for_vm(vm))
    }
    pub fn stop_zkapi_vm_internal(&self) -> Phase3RuntimeStatusDto {
        self.vm_memory_reclaimed.store(false, Ordering::SeqCst);
        self.set_zkapi_client(None);
        self.composite_upstream.set_vm_sender_client(None);
        self.agent_tasks.vm_stopped();
        self.guest_tor.vm_stopped();
        self.phase3_status_for_vm(self.hyperv_supervisor.stop())
    }
}
fn wallet_kind_for_asset(asset: BridgeAsset) -> Option<WalletKind> {
    match asset {
        BridgeAsset::ArcUsdc => Some(WalletKind::Arc),
        BridgeAsset::BaseUsdc => Some(WalletKind::Venice),
        BridgeAsset::TempoUsdce => Some(WalletKind::Tempo),
        BridgeAsset::EthereumEth => None,
    }
}
fn missing_bridge_wallet(asset: BridgeAsset) -> AppError {
    AppError::Bridge(format!("Create or open your {} wallet in Private Cloud first.", asset.short_label()))
}
fn format_key_fingerprint(sha256_hex: &str) -> String {
    format!("cloak-•••{}", sha256_hex.chars().take(6).collect::<String>())
}
fn enforce_core_profile_invariants(cfg: &mut CloakConfig) {
    let profile = cfg.security_profile();
    if profile.enforces_tor_and_cover() {
        cfg.firewall_snapshot.token_tor = true;
        cfg.firewall_snapshot.cover = true;
        cfg.firewall_snapshot.boundless_attribution = false;
    }
    if profile.enforces_prompt_rewriting() && cfg.firewall_snapshot.rewrite_mode == FirewallRewriteMode::Off {
        cfg.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Automatic;
    }
    if !profile.allows_boundless_attribution() { cfg.firewall_snapshot.boundless_attribution = false; }
    if !profile.allows_route(cfg.default_route) { cfg.default_route = DoorRoute::Local; }
}
pub fn scrub_with_cloak_core(text: &str, mask_entities: bool, private_words_csv: &str) -> ScrubPreviewResult {
    let mut secret_kinds = Vec::new();
    for f in PrivacyShield::detect_secrets(text) {
        if !secret_kinds.iter().any(|k| k == &f.kind) { secret_kinds.push(f.kind); }
    }
    let result = ScrubEngine::scrub_text(text, mask_entities, &PrivacyShieldPolicy::parse_private_terms(private_words_csv));
    ScrubPreviewResult {
        scrubbed: result.scrubbed, secret_count: result.secret_count.max(secret_kinds.len()),
        secret_kinds, entity_count: result.entity_count,
    }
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
tauri_rt_cmd!(get_app_state() -> AppStateSnapshot, |rt| Ok(rt.snapshot()));
#[tauri::command]
async fn set_security_profile(
    profile: SecurityProfile, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>,
    shielded_wallet: State<'_, Arc<shielded_wallet::ShieldedWalletManager>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev_tor = runtime.door_state.config().firewall_snapshot.token_tor;
    let updated = runtime.door_state.update_config(|cfg| { cfg.set_security_profile(profile); enforce_core_profile_invariants(cfg); });
    if !updated.security_profile().allows_near() { runtime.trust_state.clear_checks(); }
    runtime.save_config_and_sync(&updated)?;
    if !updated.security_profile().allows_any_cloud() {
        if let Some(control) = app.try_state::<Arc<Control>>() { control.force_local_only().await; return Ok(runtime.snapshot()); }
        let rt = Arc::clone(&runtime);
        let _ = tokio::task::spawn_blocking(move || { let _ = rt.stop_tor_daemon_internal(); let _ = rt.stop_zkapi_vm_internal(); }).await;
        runtime.invalidate_sender_client().await;
        shielded_wallet.stop_session().await;
        runtime.door_nudge.notify_one();
        let snapshot = emit_snapshot(&app, &runtime);
        let _ = app.emit(EVENT_TOR_CHANGED, ());
        return Ok(snapshot);
    }
    if updated.firewall_snapshot.token_tor != prev_tor { runtime.invalidate_sender_client().await; }
    shielded_wallet.stop_session().await;
    let snapshot = emit_snapshot(&app, &runtime);
    Ok(snapshot)
}
#[tauri::command]
async fn apply_firewall_preset(
    preset: FirewallPreset, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>,
    shielded_wallet: State<'_, Arc<shielded_wallet::ShieldedWalletManager>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev = runtime.door_state.config();
    let updated = runtime.door_state.update_config(|cfg| { cfg.apply_firewall_preset(preset); enforce_core_profile_invariants(cfg); });
    runtime.save_config_and_sync(&updated)?;
    let tor_changed = updated.firewall_snapshot.token_tor != prev.firewall_snapshot.token_tor;
    if tor_changed { runtime.invalidate_sender_client().await; }
    if updated.security_profile() != prev.security_profile() || tor_changed || matches!(preset, FirewallPreset::Strict | FirewallPreset::Paranoid) {
        shielded_wallet.stop_session().await;
        runtime.trust_state.clear_checks();
    }
    let snapshot = emit_snapshot(&app, &runtime);
    if tor_changed { let _ = app.emit(EVENT_TOR_CHANGED, ()); }
    Ok(snapshot)
}
#[tauri::command]
async fn update_firewall_rule(
    patch: FirewallRulePatch, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>,
    shielded_wallet: State<'_, Arc<shielded_wallet::ShieldedWalletManager>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev = runtime.door_state.config();
    let (prev_tor, tor_patch_sent, profile) = (prev.firewall_snapshot.token_tor, patch.token_tor.is_some(), prev.security_profile());
    if patch.rewrite_mode == Some(FirewallRewriteMode::Off) && profile.enforces_prompt_rewriting() {
        return Err(AppError::SecurityProfileBlocked("Rewrite wording stays on under zkAPI only.".to_string()));
    }
    if patch.token_tor == Some(false) && profile.enforces_tor_and_cover() {
        return Err(AppError::SecurityProfileBlocked("Tor for Boundless & Venice stays on under zkAPI only.".to_string()));
    }
    if patch.cover == Some(false) && profile.enforces_tor_and_cover() {
        return Err(AppError::SecurityProfileBlocked("Cover traffic stays on under zkAPI only.".to_string()));
    }
    if patch.boundless_attribution == Some(true) && !profile.allows_boundless_attribution() {
        return Err(AppError::SecurityProfileBlocked("Boundless attribution is off unless Allowed connections is Cloud allowed.".to_string()));
    }
    let neural_pii_patch = patch.neural_pii;
    let updated = runtime.door_state.update_config(|cfg| { cfg.apply_firewall_patch(patch); enforce_core_profile_invariants(cfg); });
    runtime.save_config_and_sync(&updated)?;
    if let Some(enabled) = neural_pii_patch {
        if enabled {
            if runtime.neural_pii.is_installed_on_disk() {
                let mgr = Arc::clone(&runtime.neural_pii);
                let _ = tokio::task::spawn_blocking(move || mgr.refresh_install_state(true)).await;
            }
        } else { runtime.neural_pii.unload_model(); }
    }
    if updated.firewall_snapshot.token_tor != prev_tor { runtime.invalidate_sender_client().await; }
    if tor_patch_sent || updated.firewall_snapshot.token_tor != prev_tor { shielded_wallet.stop_session().await; }
    Ok(emit_snapshot(&app, &runtime))
}
tauri_rt_cmd!(get_neural_pii_status() -> NeuralPiiStatusSnapshot, |rt| Ok(rt.neural_pii.snapshot()));
tauri_emit_cmd!(download_neural_pii_model() -> NeuralPiiStatusSnapshot, |app, rt| {
    require_clearnet_allowed(rt.door_state.config().security_profile(), "Smart masking model download")?;
    update_cfg_and_emit(&app, rt, |cfg| cfg.neural_pii = true)?;
    rt.neural_pii.download_and_load().await.map_err(AppError::Model)
});
tauri_emit_cmd!(remove_neural_pii_model() -> NeuralPiiStatusSnapshot, |_app, rt| {
    let updated = rt.door_state.update_config(|cfg| cfg.neural_pii = false);
    rt.save_config_and_sync(&updated)?;
    let _ = rt.neural_pii.remove_model();
    Ok(rt.neural_pii.snapshot())
});
tauri_emit_cmd!(update_spend_policy(patch: SpendPolicyPatch) -> AppStateSnapshot, |app, rt| {
    let monthly_override = if patch.clear_monthly_limit == Some(true) { Some(None) } else { patch.monthly_limit_micro_usd.map(Some) };
    let core_patch = CoreSpendPatch {
        enabled: patch.enabled, daily_limit_micro_usd: patch.daily_limit_micro_usd,
        monthly_limit_micro_usd: monthly_override, per_call_limit_micro_usd: patch.per_call_limit_micro_usd,
        allowed_networks: patch.allowed_networks.map(|l| l.iter().filter_map(|s| parse_network_id(s)).collect()),
        allowed_providers: None, allowed_recipients: None,
    };
    update_cfg_and_emit(&app, rt, |cfg| cfg.apply_spend_policy_patch(core_patch))
});
fn emit_snapshot(app: &AppHandle, runtime: &CloakRuntime) -> AppStateSnapshot {
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(app, &snapshot);
    snapshot
}
fn update_cfg_and_emit(app: &AppHandle, runtime: &CloakRuntime, mutate: impl FnOnce(&mut CloakConfig)) -> Result<AppStateSnapshot, AppError> {
    let updated = runtime.door_state.update_config(mutate);
    runtime.save_config_and_sync(&updated)?;
    Ok(emit_snapshot(app, runtime))
}
#[tauri::command]
async fn update_settings(patch: contract::AppSettingsPatch, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<AppStateSnapshot, AppError> {
    if let Some(Some(pct)) = patch.surplus_min_discount_pct && !(1..=99).contains(&pct) {
        return Err(AppError::InvalidInput("Minimum discount must be between 1% and 99%.".to_string()));
    }
    if patch.surplus_max_turn_micro_usd == Some(0) {
        return Err(AppError::InvalidInput("Per-turn cap must be greater than $0.00.".to_string()));
    }
    if patch.check_updates_automatically == Some(true) {
        require_clearnet_allowed(runtime.door_state.config().security_profile(), "Automatic update checks")?;
    }
    if let Some(shortcut) = patch.quick_bar_shortcut { choose_quick_bar_shortcut(&app, &runtime, shortcut)?; }
    if let Some(fm) = patch.free_memory { runtime.memory_governor.set_heavy_idle_timeout(fm.after()); }
    let notify_expiry = patch.auto_withdraw_before_expiry.is_some();
    let check_updates = patch.check_updates_automatically == Some(true);
    let now_terms = (patch.accept_wallet_terms == Some(true)).then(|| Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let now_anon_terms = (patch.accept_anon_funds_terms == Some(true)).then(|| Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let snap = update_cfg_and_emit(&app, &runtime, |cfg| {
        macro_rules! set_opt { ($field:ident) => { if let Some(v) = patch.$field { cfg.$field = v; } }; }
        set_opt!(door_paused); set_opt!(local_voice_auto_speak); set_opt!(local_use_downloaded_voice);
        set_opt!(response_effort); set_opt!(free_memory); set_opt!(unfiltered_local);
        if let Some(m) = patch.door_model { cfg.door_model = m.trim().to_string(); }
        set_opt!(venice_all_tiers); set_opt!(venice_pays); set_opt!(proof_freshness);
        set_opt!(welcomed); set_opt!(completed_coding_agent_quickstart);
        set_opt!(check_updates_automatically); set_opt!(smart_private_preset); set_opt!(auto_withdraw_before_expiry);
        set_opt!(local_use_memory); set_opt!(local_sync_hermes_memory); set_opt!(local_share_machine_info); set_opt!(local_use_ai_profile);
        if let Some(at) = now_terms { cfg.wallet_terms_version = cloak_core::CURRENT_WALLET_TERMS_VERSION; cfg.wallet_terms_accepted_at = Some(at); }
        if let Some(at) = now_anon_terms { cfg.anon_funds_terms_version = cloak_core::CURRENT_ANON_FUNDS_TERMS_VERSION; cfg.anon_funds_terms_accepted_at = Some(at); }
        if patch.clear_venice_uncertain_top_up == Some(true) { cfg.venice_uncertain_top_up = None; }
        if patch.clear_surplus_uncertain_payment == Some(true) { cfg.surplus_uncertain_payment = None; }
        set_opt!(surplus_privacy_level); set_opt!(surplus_require_zdr); set_opt!(surplus_trusted_only);
        set_opt!(surplus_route_objective); set_opt!(surplus_min_discount_pct);
        if let Some(p) = patch.surplus_provider_pin { cfg.surplus_provider_pin = p.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()); }
        set_opt!(surplus_max_turn_micro_usd); set_opt!(surplus_prefer_permit2_upto);
        set_opt!(prime_tor); set_opt!(prime_show_gateway_models);
        if let Some(t) = patch.prime_team_id { cfg.prime_team_id = t.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()); }
        set_opt!(openrouter_require_zdr); set_opt!(openrouter_allowed_hosts); set_opt!(openrouter_attribution);
        set_opt!(engy_require_zdr); set_opt!(engy_allowed_regions); set_opt!(engy_request_toploc);
        set_opt!(chutes_e2ee_enabled);
    })?;
    if notify_expiry { runtime.expiry_nudge.notify_one(); }
    if check_updates { tauri::async_runtime::spawn(look_for_update(app.clone())); }
    Ok(snap)
}
fn choose_quick_bar_shortcut(app: &AppHandle, runtime: &CloakRuntime, shortcut: Option<String>) -> Result<(), AppError> {
    let keys = app.global_shortcut();
    let saved = runtime.door_state.config().quick_bar_shortcut;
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
        let updated = runtime.door_state.update_config(|cfg| cfg.quick_bar_shortcut = value);
        runtime.save_config_and_sync(&updated)?;
    }
    *lock_state(&runtime.quick_bar_refusal)? = refusal;
    Ok(())
}
async fn look_for_update(app: AppHandle) {
    let runtime = app.state::<Arc<CloakRuntime>>();
    let profile = runtime.door_state.config().security_profile();
    if require_clearnet_allowed(profile, "Automatic update checks").is_err() {
        session_log::note("update", format!("skipped automatic update check under {profile:?}"));
        return;
    }
    let found = match app.updater_builder().timeout(Duration::from_secs(15)).build() { Ok(u) => u.check().await, Err(e) => Err(e) };
    let Ok(update) = found else { session_log::note("update", "the automatic update check failed"); return; };
    match &update {
        Some(u) => session_log::note("update", format!("version {} is available", u.version)),
        None => session_log::note("update", "this is the newest version"),
    }
    if let Ok(mut slot) = runtime.update_found.lock() { *slot = update.map(|u| u.version); }
    emit_snapshot(&app, &runtime);
}
tauri_emit_cmd!(set_door_port(port: u16) -> AppStateSnapshot, |_app, rt| { rt.move_door(port)?; Ok(rt.snapshot()) });
tauri_sync_cmd!(open_door_again(runtime: State<'_, Arc<CloakRuntime>>) => runtime.door_nudge.notify_one());
tauri_emit_cmd!(clear_spend_receipts() -> AppStateSnapshot, |app, rt| {
    rt.door_state.clear_spend_receipts();
    let _ = app.emit(EVENT_ACTIVITY_CHANGED, ());
    Ok(rt.snapshot())
});
tauri_rt_cmd!(get_cloud_spend_summary(timeframe: String, provider: String) -> CloudSpendSummary, |rt| {
    Ok(summarize_spend_receipts(&rt.door_state.all_spend_receipts(), &timeframe, &provider, Utc::now()))
});
#[tauri::command]
async fn export_cloud_spend_report(format: String, timeframe: String, provider: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Option<CloudSpendExportResultDto>, AppError> {
    let is_json = match format.trim().to_ascii_lowercase().as_str() {
        "csv" => false, "json" => true,
        _ => return Err(AppError::InvalidInput("Export format must be 'csv' or 'json'.".to_string())),
    };
    let now = Utc::now();
    let summary = summarize_spend_receipts(&runtime.door_state.all_spend_receipts(), &timeframe, &provider, now);
    let entry_count = summary.receipts.len();
    let bytes = if is_json { export_spend_receipts_json(&summary).map_err(|e| AppError::Storage(format!("Failed to encode JSON report: {e}")))? }
        else { export_spend_receipts_csv(&summary).into_bytes() };
    let (ext, filter_name) = if is_json { ("json", "JSON Report") } else { ("csv", "CSV Spreadsheet") };
    let file_name = format!("cloak-cloud-activity-{}.{ext}", now.format("%Y-%m-%dT%H-%M-%SZ"));
    Ok(platform_io::save_owner_only_dialog(app, "Export Cloud Activity", file_name, filter_name, ext, bytes, "Couldn't write the activity export. Check free space and permissions.").await?
        .map(|file_name| CloudSpendExportResultDto { file_name, entry_count, format: ext.to_string() }))
}
#[tauri::command]
async fn reveal_ledger_backup(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let backup = runtime.door_state.quarantined_spend_ledger().ok_or_else(|| AppError::NotFound("No spending ledger backup.".to_string()))?;
    app.opener().reveal_item_in_dir(&backup).map_err(|_| AppError::Runtime("Couldn't show the backup in File Explorer. Try again.".to_string()))
}
tauri_emit_cmd!(reset_spend_ledger() -> AppStateSnapshot, |_app, rt| { rt.door_state.recover_corrupt_spend_ledger(0); Ok(rt.snapshot()) });
fn saved_project_id(cfg: &CloakConfig, raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).ok().filter(|id| cfg.project_by_id(*id).is_some())
        .ok_or_else(|| AppError::InvalidInput(PROJECT_GONE.to_string()))
}
tauri_emit_cmd!(upsert_project_profile(input: ProjectProfileInputDto) -> AppStateSnapshot, |_app, rt| {
    let name = input.name.trim();
    if name.is_empty() { return Err(AppError::InvalidInput("Project name cannot be empty.".to_string())); }
    if name.chars().count() > 80 { return Err(AppError::InvalidInput("Project name must be 80 characters or fewer.".to_string())); }
    let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Uuid::parse_str(raw).map_err(|_| AppError::InvalidInput(PROJECT_GONE.to_string()))?,
        None => Uuid::new_v4(),
    };
    let now = Utc::now();
    let updated = rt.door_state.update_config(|cfg| {
        let created_at = cfg.project_profiles.iter().find(|p| p.id == id).map(|p| p.created_at).unwrap_or(now);
        let profile = cloak_core::ProjectProfile {
            id, name: name.to_string(), approved_folders: input.approved_folders.clone(),
            private_terms: input.private_terms.clone(), route: input.route,
            door_model_override: input.door_model_override.clone(), local_notes: input.local_notes.clone(),
            escalation_policy: cloak_core::EscalationPolicy::default(), allowed_providers: Vec::new(), allowed_hosts: Vec::new(),
            retention_requirement: cloak_core::RetentionRequirement::default(), max_task_cost_micro_usd: None, pinned_model_ids: std::collections::BTreeMap::new(),
            created_at, updated_at: now,
        }.normalized();
        if let Some(existing) = cfg.project_profiles.iter_mut().find(|p| p.id == id) { *existing = profile; } else { cfg.project_profiles.push(profile); }
    });
    rt.save_config_and_sync(&updated)?;
    Ok(rt.snapshot())
});
tauri_emit_cmd!(delete_project_profile(project_id: String) -> AppStateSnapshot, |_app, rt| {
    let id = Uuid::parse_str(project_id.trim()).map_err(|_| AppError::InvalidInput(PROJECT_GONE.to_string()))?;
    let updated = rt.door_state.update_config(|cfg| {
        cfg.project_profiles.retain(|p| p.id != id);
        if cfg.active_project_id == Some(id) { cfg.active_project_id = None; }
    });
    rt.save_config_and_sync(&updated)?;
    for app_id in rt.door_state.list_apps().into_iter().filter(|a| a.policy.project_id == Some(id)).map(|a| a.id) {
        let _ = rt.update_app_policy(app_id, |p| if p.project_id == Some(id) { p.project_id = None; });
    }
    Ok(rt.snapshot())
});
tauri_emit_cmd!(set_active_project_profile(project_id: Option<String>) -> AppStateSnapshot, |_app, rt| {
    let parsed = match project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(saved_project_id(&rt.door_state.config(), raw)?), None => None,
    };
    let updated = rt.door_state.update_config(|cfg| cfg.active_project_id = parsed);
    rt.save_config_and_sync(&updated)?;
    Ok(rt.snapshot())
});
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
tauri_rt_cmd!(smart_private_suggestions() -> Vec<SmartPrivateSuggestionDto>, |rt| rt.smart_private_suggestions().await);
tauri_emit_cmd!(set_chat_model(route: DoorRoute, model: String) -> AppStateSnapshot, |_app, rt| {
    let model = model.trim().to_string();
    if !route.is_cloud() || model.is_empty() { return Err(AppError::InvalidInput("Pick a model for a cloud provider.".to_string())); }
    let updated = rt.door_state.update_config(|cfg| { cfg.chat_models.insert(route, model); });
    rt.save_config_and_sync(&updated)?;
    Ok(rt.snapshot())
});
tauri_emit_cmd!(set_default_route(route: DoorRoute, smart_auto_failover: Option<bool>) -> AppStateSnapshot, |_app, rt| {
    if let Some(refusal) = rt.door_state.config().security_profile().route_refusal(route) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let updated = rt.door_state.update_config(|cfg| {
        cfg.default_route = route;
        if let Some(f) = smart_auto_failover { cfg.smart_auto_failover = f; }
        enforce_core_profile_invariants(cfg);
    });
    rt.save_config_and_sync(&updated)?;
    Ok(rt.snapshot())
});
blocking_rt_cmd!(detect_coding_tools() -> Vec<DetectedCodingTool>, |rt| {
    let base = format!("http://127.0.0.1:{}", rt.door_port());
    let mut combined = LocalToolDetector::detect_installed(&rt.home_dir, &base, &format!("{base}/v1"), None, true);
    let mut seen: HashSet<(String, bool)> = combined.iter().map(|t| (t.id.clone(), t.wsl)).collect();
    for t in LocalToolDetector::detect_wsl_tools() { if seen.insert((t.id.clone(), t.wsl)) { combined.push(t); } }
    Ok(combined)
});
tauri_emit_cmd!(wire_coding_tool(tool_id: String) -> WireOutcome, |_app, rt| {
    let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.wire_coding_tool_internal(&tool_id)).await?
});
tauri_emit_cmd!(unwire_coding_tool(tool_id: String) -> bool, |_app, rt| {
    let r = Arc::clone(rt); tokio::task::spawn_blocking(move || r.unwire_coding_tool_internal(&tool_id)).await?
});
tauri_rt_cmd!(test_door_connection() -> DoorConnectionCheck, |rt| {
    let (cfg, port) = (rt.door_state.config(), rt.door_port());
    let live = verify_door_connection(port, None).await;
    if !live.ok { return Ok(live); }
    if cfg.door_paused {
        return Ok(DoorConnectionCheck {
            ok: false, status_code: 503, latency_ms: live.latency_ms,
            summary: format!("503 Paused · 127.0.0.1:{port} reachable ({}ms), but Connected Apps are paused.", live.latency_ms),
        });
    }
    let fw = &cfg.firewall_snapshot;
    let shield = if fw.block_secrets && fw.mask_entities { "Privacy Shield ON" }
        else if fw.block_secrets { "Secrets blocked · Masking OFF" } else { "Custom Firewall" };
    Ok(DoorConnectionCheck {
        ok: true, status_code: live.status_code, latency_ms: live.latency_ms,
        summary: format!("200 OK · {}ms · 127.0.0.1:{port} · {shield}", live.latency_ms),
    })
});
tauri_rt_cmd!(list_connected_apps() -> Vec<ConnectedAppDto>, |rt| Ok(rt.list_connected_apps_dto()));
fn parse_app_id(raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim()).map_err(|_| AppError::InvalidInput(APP_GONE.to_string()))
}
tauri_emit_cmd!(create_connected_app(name: String) -> CreatedAppResponse, |_app, rt| {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() { return Err(AppError::InvalidInput("App name cannot be empty.".to_string())); }
    if trimmed.len() > 80 { return Err(AppError::InvalidInput("App name must be 80 characters or fewer.".to_string())); }
    rt.create_connected_app_internal(trimmed)
});
tauri_emit_cmd!(remove_connected_app(app_id: String) -> bool, |_app, rt| rt.remove_connected_app_internal(parse_app_id(&app_id)?));
tauri_emit_cmd!(set_app_pinned(app_id: String, pinned: bool) -> (), |_app, rt| rt.update_app_policy(parse_app_id(&app_id)?, |p| p.pinned_to_menu_bar = pinned));
tauri_emit_cmd!(set_app_paused(app_id: String, paused: bool) -> (), |_app, rt| rt.update_app_policy(parse_app_id(&app_id)?, |p| p.is_paused = paused));
tauri_emit_cmd!(set_app_rules(app_id: String, rules: AppRulesDto) -> (), |_app, rt| {
    let uuid = parse_app_id(&app_id)?;
    let project_id = match rules.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(saved_project_id(&rt.door_state.config(), raw)?),
        None => None,
    };
    rt.update_app_policy(uuid, |p| {
        if let Some(lo) = rules.local_only { p.local_only = lo; }
        p.route = rules.route;
        let m = rules.model_override.trim();
        p.model_override = (!m.is_empty()).then(|| m.to_string());
        p.allowed_alternatives.clear();
        for alt in rules.allowed_alternatives {
            if p.route != Some(alt) && !p.allowed_alternatives.contains(&alt) { p.allowed_alternatives.push(alt); }
        }
        p.daily_limit_micro_usd = rules.daily_limit_micro_usd;
        p.monthly_limit_micro_usd = rules.monthly_limit_micro_usd;
        p.per_request_limit_micro_usd = rules.per_request_limit_micro_usd;
        p.project_id = project_id;
        p.is_paused = rules.paused;
    })
});
tauri_rt_cmd!(list_recent_activity() -> Vec<ActivityEntryDto>, |rt| Ok(rt.merged_recent_activity()));
tauri_rt_cmd!(scrub_preview(text: String, mask_entities: bool) -> ScrubPreviewResult, |rt| Ok(rt.scrub_text(&text, mask_entities)));
#[tauri::command]
async fn send_chat_turn(request: ChatTurnRequest, on_reply: Channel<String>, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<ChatTurnResponse, AppError> {
    let turn = request.turn_id;
    let (stop, stopped) = watch::channel(false);
    lock_state(&runtime.chat_turns)?.insert(turn, stop);
    let response = answer_chat_turn(request, &on_reply, stopped, &app, &runtime).await;
    lock_state(&runtime.chat_turns)?.remove(&turn);
    response
}
tauri_rt_cmd!(stop_chat_turn(turn_id: Uuid) -> (), |rt| {
    if let Some(stop) = lock_state(&rt.chat_turns)?.get(&turn_id) { stop.send_replace(true); }
    Ok(())
});
async fn stop_pressed(mut stopped: watch::Receiver<bool>) { let _ = stopped.wait_for(|s| *s).await; }
async fn unless_stopped<T>(stopped: &watch::Receiver<bool>, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! { biased; () = stop_pressed(stopped.clone()) => None, done = work => Some(done) }
}
tauri_rt_cmd!(review_chat_turn(request: ChatTurnRequest) -> ChatTurnReviewDto, |rt| {
    if request.route == DoorRoute::Local { return Err(AppError::InvalidInput("Local AI requests stay on this PC.".to_string())); }
    let cfg = rt.door_state.config();
    let turn = prepare_turn(&request, &cfg, rt).await?;
    if blocks_before_send(&request, cfg.firewall_snapshot.block_secrets, turn.scrub.secret_count) {
        return Ok(ChatTurnReviewDto::Blocked { reason: secret_block_reason(&turn.scrub), neural_pii_blocked: false });
    }
    let cloud = match prepare_cloud_request(&request, &cfg, &turn, &rt.neural_pii)? {
        CloudPrepareOutcome::Ready(c) => c,
        CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => {
            return Ok(ChatTurnReviewDto::Blocked { reason: message, neural_pii_blocked: true });
        }
    };
    let earlier = protected_earlier(&cloud.body).ok_or_else(unreadable_message)?;
    let mut est_msgs: Vec<String> = earlier.iter().map(|m| m.content.clone()).collect();
    est_msgs.push(cloud.sent.message.clone());
    let (has_v, has_s) = rt.credentials.lock().map(|g| (g.has_venice_key(), g.has_surplus_key())).unwrap_or((false, false));
    let cost_estimate = Some(Box::new(rt.parity.estimate_turn_cost_internal(request.route, &request.model, &est_msgs, &cfg, has_v, has_s)));
    Ok(ChatTurnReviewDto::Ready {
        earlier, request: Box::new(cloud.sent), fingerprint: cloud.fingerprint,
        cost_estimate, degraded_privacy_reason: cloud.degraded_privacy_reason,
    })
});
struct PreparedTurn<'r> {
    prompt: &'r str, history: &'r [ChatHistoryMessage],
    rag_hits: Vec<cloak_core::RagHit>, rag_context: Option<String>, scrub: ScrubPreviewResult,
}
async fn prepare_turn<'r>(request: &'r ChatTurnRequest, cfg: &CloakConfig, runtime: &Arc<CloakRuntime>) -> Result<PreparedTurn<'r>, AppError> {
    let trimmed = request.prompt.trim();
    let has_local_images = request.route == DoorRoute::Local
        && request.attachments.iter().any(|a| a.kind == ChatAttachmentKind::Image && a.image_data_base64.is_some());
    let written: &'r str = if !trimmed.is_empty() { trimmed }
        else if has_local_images { "Describe what you see in the attached image." }
        else { return Err(AppError::InvalidInput("Prompt cannot be empty.".to_string())); };
    if let Some(refusal) = cfg.security_profile().route_refusal(request.route) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let prompt = sent_text(request.route, written, &request.wording, cfg.firewall_snapshot.rewrite_mode, cfg.security_profile())?;
    if !attachments_stay_local(request) {
        return Err(AppError::InvalidInput("Attached files stay on this PC. Use them in a Local AI chat.".to_string()));
    }
    if request.route == DoorRoute::Local { validate_local_image_limits(&request.attachments)?; }
    if request.route.uses_spend_ledger() && runtime.door_state.spend_snapshot().corruption.is_some() {
        return Err(AppError::SecurityProfileBlocked("Paid cloud requests stay blocked until you reset the ledger in Apps & Firewall.".to_string()));
    }
    let rag_hits = if !request.continued && request.use_rag {
        let (rt_rag, q, approved) = (Arc::clone(runtime), prompt.to_string(), cfg.active_project().map(|p| p.approved_folders.clone()));
        tokio::task::spawn_blocking(move || rt_rag.search_rag_scoped(&q, 4, approved.as_deref())).await.ok().and_then(Result::ok).unwrap_or_default()
    } else { Vec::new() };
    let rag_context = (!rag_hits.is_empty()).then(|| LocalFolderRagIndex::format_context_block(&rag_hits, MAX_RAG_CONTEXT_CHARS));
    let history = recent_history(&request.history);
    let scan = chat_scan_text(prompt, &request.attachments, rag_context.as_deref(), history);
    let scrub = scrub_with_cloak_core(&scan, cfg.firewall_snapshot.mask_entities, &cfg.effective_private_words(None));
    Ok(PreparedTurn { prompt, history, rag_hits, rag_context, scrub })
}
fn sent_text<'r>(route: DoorRoute, written: &'r str, wording: &'r TurnWording, rewrite_mode: FirewallRewriteMode, profile: SecurityProfile) -> Result<&'r str, AppError> {
    let locked = || AppError::SecurityProfileBlocked(format!("Prompt rewriting is locked ON with the '{}' security profile.", profile.title()));
    match wording {
        TurnWording::Reworded { text } if text.trim().is_empty() => Err(AppError::InvalidInput("Reword it to send.".to_string())),
        TurnWording::Reworded { text } => Ok(text.trim()),
        TurnWording::Original if profile.enforces_prompt_rewriting() => Err(locked()),
        TurnWording::Original => Ok(written),
        TurnWording::AsWritten if !route.rewords() => Ok(written),
        TurnWording::AsWritten if profile.enforces_prompt_rewriting() => Err(locked()),
        TurnWording::AsWritten if rewrite_mode == FirewallRewriteMode::Off => Ok(written),
        TurnWording::AsWritten => Err(AppError::InvalidInput("Rewording is on, so this message goes only once it is reworded on this PC.".to_string())),
    }
}
struct CloudRequest {
    body: Vec<u8>, masked_count: usize, redaction_map: RedactionMap, restores: bool,
    sent: SentRequestDto, fingerprint: String, pays: VenicePays, degraded_privacy_reason: Option<String>,
}
enum CloudPrepareOutcome { Ready(Box<CloudRequest>), NeuralPiiBlocked { reason: String, message: String } }
fn prepare_cloud_request(request: &ChatTurnRequest, cfg: &CloakConfig, turn: &PreparedTurn, neural_pii: &cloak_core::NeuralPiiManager) -> Result<CloudPrepareOutcome, AppError> {
    let scrub_secrets = request.allow_scrub_and_send && turn.scrub.secret_count > 0;
    let messages = cloud_chat_messages(None, turn.history, turn.prompt, scrub_secrets);
    let mut asked = json!({ "model": request.model, "messages": messages, "stream": request.route == DoorRoute::Venice });
    if request.route == DoorRoute::Venice {
        asked["venice_parameters"] = json!({ "include_venice_system_prompt": false, "strip_thinking_response": true, "enable_web_search": "off" });
    }
    let raw_body = serde_json::to_vec(&asked).map_err(|_| AppError::InvalidInput("Couldn't send this message. Try again.".to_string()))?;
    let mut policy = cfg.privacy_shield_policy();
    if request.allow_scrub_and_send { policy.block_secrets = false; }
    if request.allow_degraded_neural { policy.neural_pii_failure_policy = cloak_core::NeuralPIIFailurePolicy::AllowDegradedRegexOnly; }
    let mut redaction_map = RedactionMap::new();
    let protected = match PrivacyShield::protect_request_json_with_neural(&raw_body, &mut redaction_map, &policy, Some(neural_pii)) {
        Ok(p) => p,
        Err(PrivacyShieldError::NeuralPiiUnavailable { reason, message }) => return Ok(CloudPrepareOutcome::NeuralPiiBlocked { reason, message }),
        Err(PrivacyShieldError::SecretBlocked { message, .. }) => return Err(AppError::SecurityProfileBlocked(message)),
        Err(other) => return Err(AppError::InvalidInput(other.to_string())),
    };
    let pays = request.pays.unwrap_or(cfg.venice_pays);
    let (spending_method, spending_detail) = request.route.spending(pays);
    let note_files = Vec::new();
    let fw = &cfg.firewall_snapshot;
    let sent = SentRequestDto {
        turn_id: request.turn_id.to_string(),
        sent_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        route: request.route, model: request.model.clone(),
        destination: request.route.destination_host().to_string(),
        via_tor: match request.route { DoorRoute::Near => fw.near_tor, DoorRoute::Zkapi => true, DoorRoute::PrimeInference => cfg.prime_tor, _ => fw.token_tor },
        message: protected_prompt(&protected.data).ok_or_else(unreadable_message)?,
        rewritten_locally: matches!(request.wording, TurnWording::Reworded { .. }),
        masked_count: protected.masked_count as u32, masked_kinds: masked_kinds(&redaction_map),
        secrets_scrubbed: if scrub_secrets { turn.scrub.secret_count as u32 } else { 0 },
        secret_kinds: if scrub_secrets { turn.scrub.secret_kinds.clone() } else { Vec::new() },
        earlier_messages: turn.history.len() as u32, note_files,
        spending_method: spending_method.to_string(), spending_detail: spending_detail.to_string(),
    };
    let fingerprint = request_fingerprint(&sent, &protected.data);
    Ok(CloudPrepareOutcome::Ready(Box::new(CloudRequest {
        body: protected.data, masked_count: protected.masked_count, redaction_map,
        restores: policy.mask_entities, sent, fingerprint, pays,
        degraded_privacy_reason: protected.degraded_privacy_reason,
    })))
}
fn request_fingerprint(sent: &SentRequestDto, body: &[u8]) -> String {
    let mut bytes = format!("{:?} {} {}\n", sent.route, sent.via_tor, sent.spending_method).into_bytes();
    bytes.extend_from_slice(body);
    sha256_hex(&bytes)
}
fn matches_review(request: &ChatTurnRequest, cloud: &CloudRequest) -> bool {
    request.reviewed.as_ref().is_none_or(|r| *r == cloud.fingerprint)
}
fn secret_block_reason(scrub: &ScrubPreviewResult) -> String {
    let s = if scrub.secret_count == 1 { "1 secret".to_string() } else { format!("{} secrets", scrub.secret_count) };
    format!("Blocked before leaving this PC: detected {s} ({}). Scrub secrets or switch to Local AI.", scrub.secret_kinds.join(", "))
}
fn unreadable_message() -> AppError { AppError::InvalidInput("Could not read the outgoing message.".to_string()) }
fn append_context_chips(g: &mut Vec<String>, masked_count: usize, citations: Option<&[RagCitationDto]>) {
    if masked_count > 0 { g.push(masked_chip(masked_count)); }
    if let Some(c) = citations { g.push(citations_chip(c.len())); }
}
fn restore_bytes_if(restores: bool, bytes: Vec<u8>, map: &RedactionMap) -> (Vec<u8>, u32) {
    if restores { let (b, n) = PrivacyShield::restore_completion_json(&bytes, map); (b, n as u32) } else { (bytes, 0) }
}
#[allow(clippy::too_many_arguments)]
fn make_chat_activity(
    id: &str, timestamp: &str, route: DoorRoute, model: &str, status: &str,
    secrets_blocked: u32, entities_masked: u32, secret_kinds: Vec<String>, cost_micro_usd: u64,
    summary: String, privacy_mode: String, signature_status: Option<String>, redacted_wire_preview: String,
) -> ActivityEntryDto {
    ActivityEntryDto {
        id: id.to_string(), timestamp: timestamp.to_string(), app_name: "Cloak Chat".to_string(),
        route, model: model.to_string(), status: status.to_string(), secrets_blocked, entities_masked,
        secret_kinds, cost_micro_usd, summary, destination_host: route.destination_host().to_string(),
        privacy_mode, signature_status, redacted_wire_preview,
    }
}
async fn answer_chat_turn(
    request: ChatTurnRequest, on_reply: &Channel<String>, stopped: watch::Receiver<bool>,
    app: &AppHandle, runtime: &Arc<CloakRuntime>,
) -> Result<ChatTurnResponse, AppError> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let turn = prepare_turn(&request, &cfg, runtime).await?;
    let citations = (!turn.rag_hits.is_empty()).then(|| turn.rag_hits.iter().map(RagCitationDto::from).collect::<Vec<_>>());
    let (fw, now, turn_id) = (&cfg.firewall_snapshot, Utc::now().to_rfc3339(), request.turn_id.to_string());
    if blocks_before_send(&request, fw.block_secrets, turn.scrub.secret_count) {
        let scrub = turn.scrub;
        let reason = secret_block_reason(&scrub);
        let summary = match scrub.secret_count {
            1 => format!("Blocked 1 secret before {}", request.route.display_name()),
            n => format!("Blocked {n} secrets before {}", request.route.display_name()),
        };
        runtime.record_ui_activity(make_chat_activity(
            &turn_id, &now, request.route, &request.model, "blocked", scrub.secret_count as u32, scrub.entity_count as u32,
            scrub.secret_kinds.clone(), 0, summary, "Blocked before sending".to_string(), None,
            format!("Found {}. Nothing was sent.", scrub.secret_kinds.join(", ")),
        ));
        if fw.tripwire_hud {
            let _ = present_tripwire_hud(app, runtime, TripwirePromptEvent {
                id: turn_id.clone(), app_name: "Cloak Chat".to_string(), destination: request.route.display_name().to_string(),
                secret_kinds: scrub.secret_kinds.clone(), can_reroute_local: true, timeout_seconds: 8,
            });
        }
        emit_snapshot(app, runtime);
        return Ok(ChatTurnResponse {
            id: turn_id, route: request.route, model: request.model, reply: reason.clone(),
            blocked: true, block_reason: Some(reason), secrets_detected: scrub.secret_count as u32,
            secret_kinds: scrub.secret_kinds, entities_masked: scrub.entity_count as u32,
            guarantees: vec!["Nothing sent".to_string(), "Secret never saved".to_string()],
            timestamp: now, citations, ..ChatTurnResponse::default()
        });
    }
    if request.route == DoorRoute::Local {
        let scrub = turn.scrub;
        let needs_vision = sent_images(&request.attachments).next().is_some()
            || turn.history.iter().any(|m| sent_images(&m.attachments).next().is_some());
        if needs_vision && cfg.local_server_url.is_none() {
            let st = runtime.managed_llama.status();
            if st.running && !st.has_vision_mmproj
                && let Some(model_id) = st.model_id.as_deref()
                && let Ok(spec) = find_curated_model(model_id, None)
                && inspect_model_on_disk(&default_models_dir(&runtime.data_dir), spec).mmproj_path.is_some()
            { let _ = start_managed_llama_internal(runtime, model_id, true).await; }
        }
        let local_ctx = local_memory::build_local_context_prefix(&runtime.data_dir, &cfg);
        let messages = local_chat_messages(local_ctx.as_deref(), turn.rag_context.as_deref(), turn.history, turn.prompt, &request.attachments);
        let answering = dispatch_local_loopback(runtime, &cfg, &request.model, &messages, scrub.secret_count, |p| { let _ = on_reply.send(p.to_string()); });
        let LocalReply { reply, model: used_model, mut guarantees, failure, stopped: local_stopped } =
            unless_stopped(&stopped, answering).await.unwrap_or_else(|| LocalReply::stopped(&request.model));
        append_context_chips(&mut guarantees, 0, citations.as_deref());
        let summary = match (local_stopped, failure) {
            (true, _) => "Stopped before Local AI finished",
            (false, None) => "Answered locally on this PC · $0.00",
            (false, Some(_)) => "Local AI did not answer",
        };
        runtime.record_ui_activity(make_chat_activity(
            &turn_id, &now, DoorRoute::Local, &used_model, "allowed", 0, 0, Vec::new(), 0,
            summary.to_string(), guarantees.join(" · "), None, "Answered on this PC. Nothing left this PC.".to_string(),
        ));
        emit_snapshot(app, runtime);
        return Ok(ChatTurnResponse {
            id: turn_id, route: DoorRoute::Local, model: used_model, reply, failure, stopped: local_stopped,
            secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds, guarantees,
            timestamp: now, citations, ..ChatTurnResponse::default()
        });
    }
    let prepared = match prepare_cloud_request(&request, &cfg, &turn, &runtime.neural_pii)? {
        CloudPrepareOutcome::Ready(p) => p,
        CloudPrepareOutcome::NeuralPiiBlocked { reason, message } => {
            runtime.record_ui_activity(make_chat_activity(
                &turn_id, &now, request.route, &request.model, "blocked", 0, 0, Vec::new(), 0,
                format!("Blocked before {} (Smart masking unavailable)", request.route.display_name()),
                "Smart masking unavailable · Blocked".to_string(), None, format!("{reason} Nothing was sent."),
            ));
            emit_snapshot(app, runtime);
            return Ok(ChatTurnResponse {
                id: turn_id, route: request.route, model: request.model.clone(), reply: message.clone(),
                blocked: true, block_reason: Some(message), failure: Some(ChatTurnFailure::NotSent),
                secrets_detected: turn.scrub.secret_count as u32, secret_kinds: turn.scrub.secret_kinds,
                guarantees: vec!["Nothing sent".to_string(), "Smart masking unavailable".to_string()],
                timestamp: now, citations, neural_pii_blocked: true, degraded_privacy_reason: Some(reason),
                ..ChatTurnResponse::default()
            });
        }
    };
    if !matches_review(&request, &prepared) { return Err(AppError::InvalidInput(REVIEW_CHANGED.to_string())); }
    let scrub = turn.scrub;
    let CloudRequest { body, masked_count, redaction_map, restores, sent: mut sent_request, pays, degraded_privacy_reason, .. } = *prepared;
    let requested_model = request.model.clone();
    let sent_flag = AtomicBool::new(false);
    let announce_sending = || { sent_flag.store(true, Ordering::SeqCst); let _ = app.emit(EVENT_CHAT_OUTGOING, &sent_request); };
    let stopped_reply = |rail: &str, g| CloudReply::stopped(rail, sent_flag.load(Ordering::SeqCst), g);
    let not_sent = |msg: &str, g, summary: &str| CloudReply::failed(ChatTurnFailure::NotSent, msg.into(), g, summary.into());
    let not_started = |name: &str, g| not_sent(&format!("{name} couldn't start on this PC. Restart Cloak, then try again."), g, &format!("{name} couldn't start"));
    let cloud = match request.route {
        DoorRoute::Near => {
            let near_key = lock_state(&runtime.credentials)?.near_api_key().map(str::to_string);
            let mut g = vec!["Encrypted end to end".to_string(), transport_chip(fw.near_tor)];
            append_context_chips(&mut g, masked_count, citations.as_deref());
            match (near_key, NearRoute::pick(fw.near_tor, runtime.tor_manager.socks_addr()), near_client().await) {
                (None, _, _) => not_sent(NEAR_KEY_WORDS, g, "No NEAR key"),
                (Some(_), None, _) => not_sent(NEAR_TOR_WORDS, g, "Tor isn't running"),
                (Some(key), Some(via), Ok(client)) => match unless_stopped(&stopped, async {
                    announce_sending();
                    client.ask(&requested_model, &key, &body, via, cfg.proof_freshness.seconds(), false, fw.near_require_signature).await
                }).await {
                    None => stopped_reply("NEAR TEE", g),
                    Some(Ok(res)) => {
                        runtime.trust_state.check_passed(&requested_model, &res.proof, fw.near_tor);
                        let (tokens, (rb, rc), att) = (completion_tokens(&res.reply_bytes), restore_bytes_if(restores, res.reply_bytes, &redaction_map), res.proof.summary());
                        g.push(att.clone());
                        CloudReply { tokens, restored_count: rc, ..CloudReply::completed("NEAR TEE", &requested_model, extract_assistant_text(&rb), Some(res.signature.into()), Some(att), g) }
                    }
                    Some(Err(stop)) => {
                        note_failure("near", &stop.failure);
                        if trust_proofs::stop_drops_check(stop.failure.code) { runtime.trust_state.check_stopped(&requested_model, stop.failure.code); }
                        let f = if stop.sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent };
                        match stop.signature_block {
                            Some(b) => CloudReply { near_signature: Some(b.into()), ..CloudReply::failed(f, "Cloak blocked this NEAR reply before showing it.".into(), g, "NEAR reply blocked by its signature check".into()) },
                            None => CloudReply::failed(f, format!("NEAR stopped before it answered. {}", stop.failure.message), g, "NEAR didn't answer".into()),
                        }
                    }
                },
                (Some(_), Some(_), Err(err)) => {
                    note_failure("near", &err);
                    runtime.trust_state.check_stopped(&requested_model, err.code);
                    not_sent(&format!("Nothing was sent. {}", err.message), g, "NEAR helper missing")
                }
            }
        }
        DoorRoute::Venice => {
            let mut g = vec![transport_chip(fw.token_tor), "Zero retention".to_string()];
            if pays == VenicePays::Wallet { g.push("Pays per prompt in USDC on Base".to_string()); }
            append_context_chips(&mut g, masked_count, citations.as_deref());
            let identity = runtime.chat_identity(&request.chat_id, DoorRoute::Venice)?;
            let mut shown = StreamingUnscrubber::new(redaction_map.clone());
            let mut show = |piece: &str| { let s = if restores { shown.push(piece) } else { piece.into() }; if !s.is_empty() { let _ = on_reply.send(s); } };
            let answered = |raw: StreamedReply, g: Vec<String>| {
                let (ans, rc) = if restores { redaction_map.restore_counting(&raw.text) } else { (raw.text, 0) };
                CloudReply { tokens: raw.tokens, venice_cost: raw.cost, restored_count: rc as u32, ..CloudReply::completed("Direct Venice", &requested_model, Some(ans).filter(|t| !t.trim().is_empty()), None, None, g) }
            };
            match pays {
                VenicePays::Key => {
                    let venice_key = lock_state(&runtime.credentials)?.venice_api_key().map(str::to_string);
                    match venice_key {
                        None => not_sent(VENICE_KEY_WORDS, g, "No Venice key"),
                        Some(_) if fw.token_tor && runtime.vm_sender().is_none() => not_sent(START_CLOAK_WORDS, g, "Cloak isn't running"),
                        Some(key) => match runtime.ensure_sender_client().await {
                            Err(_) => not_started("Venice", g),
                            Ok(sender) => {
                                let client = VeniceClient::new(sender, identity, fw.token_tor);
                                match unless_stopped(&stopped, async { announce_sending(); client.stream_chat_completions(&key, &requested_model, &body, &mut show).await }).await {
                                    None => stopped_reply("Direct Venice", g),
                                    Some(Ok(raw)) => answered(raw, g),
                                    Some(Err(err)) => {
                                        note_failure("venice", &err);
                                        if matches!(err.code, "venice_unavailable" | "venice_failed" | "venice_stream_failed" | "venice_upstream_error") { runtime.forget_chat_identity(&request.chat_id); }
                                        CloudReply::failed(
                                            if err.code == "venice_unavailable" { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent },
                                            if err.code == "venice_other_model" { err.message } else { format!("Venice stopped before it answered. {}", err.message) },
                                            g, "Venice didn't answer".into(),
                                        )
                                    }
                                }
                            }
                        },
                    }
                }
                VenicePays::Wallet => {
                    funds::ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
                    let wallet = {
                        let guard = lock_state(&runtime.credentials)?;
                        guard.wallet_address_for_kind(WalletKind::Venice).zip(guard.wallet_private_key_for_kind(WalletKind::Venice)).map(|(a, k)| (a.to_string(), Zeroizing::new(k.to_string())))
                    };
                    match wallet {
                        None => not_sent(VENICE_WALLET_WORDS, g, "No Venice wallet"),
                        Some((address, key)) => match runtime.ensure_sender_client().await {
                            Err(_) => not_started("Venice", g),
                            Ok(sender) => {
                                let client = VeniceClient::new(Arc::clone(&sender), identity, fw.token_tor);
                                match unless_stopped(&stopped, async {
                                    let sign_in = sender.venice_sign_in(&key, &address, &client.chat_url()).await?;
                                    announce_sending();
                                    client.stream_wallet_chat_completions(&sign_in, &requested_model, &body, &mut show).await
                                }).await {
                                    None => stopped_reply("Direct Venice", g),
                                    Some(Ok(raw)) => answered(raw, g),
                                    Some(Err(stop)) => {
                                        session_log::note("venice", stop.detail);
                                        if matches!(stop.kind, VeniceStopKind::Unreachable | VeniceStopKind::Failed | VeniceStopKind::TorExitBlocked) { runtime.forget_chat_identity(&request.chat_id); }
                                        CloudReply::failed(if stop.sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent }, stop.kind.words(fw.token_tor).into(), g, stop.kind.title(fw.token_tor).into())
                                    }
                                }
                            }
                        },
                    }
                }
            }
        }
        DoorRoute::Tempo => {
            let tempo_key = lock_state(&runtime.credentials)?.wallet_private_key_for_kind(WalletKind::Tempo).map(|k| Zeroizing::new(k.to_string()));
            let mut g = vec![transport_chip(fw.token_tor), "Pays per prompt in USDC.e on Tempo".to_string()];
            append_context_chips(&mut g, masked_count, citations.as_deref());
            match tempo_key.as_deref() {
                None => not_sent("Set up your Boundless Tempo wallet.\n\nCreate a local Tempo wallet in **Private Cloud** and add USDC.e to pay per request through Boundless over Tor.", g, "Boundless Tempo wallet required"),
                Some(_) if fw.token_tor && runtime.vm_sender().is_none() => not_sent(START_CLOAK_WORDS, g, "Cloak isn't running"),
                Some(key) => match runtime.ensure_sender_client().await {
                    Err(_) => not_started("Boundless", g),
                    Ok(sender) => {
                        let _tempo_lock = runtime.tempo_gate.lock().await;
                        let (deposit, deposit_path, identity) = (runtime.load_tempo_deposit(), runtime.tempo_deposit_path(), runtime.chat_identity(&request.chat_id, DoorRoute::Tempo)?);
                        announce_sending();
                        match sender.boundless_chat_completion(key, deposit, &body, &identity, fw.boundless_attribution && profile.allows_boundless_attribution(), move |s| storage::write_owner_only_atomically(&deposit_path, s).map_err(|e| e.to_string())).await {
                            Ok(raw) => { let (rb, rc) = restore_bytes_if(restores, raw, &redaction_map); CloudReply { restored_count: rc, ..CloudReply::completed("Boundless Tempo", &requested_model, extract_assistant_text(&rb), None, None, g) } }
                            Err(err) => {
                                note_failure("payment", &err);
                                if matches!(err.code, "tor_down" | "tor_exit_blocked" | "sender_failed") { runtime.forget_chat_identity(&request.chat_id); }
                                CloudReply::failed(ChatTurnFailure::MayHaveSent, format!("Boundless stopped before it answered. {}", err.message), g, "Boundless didn't answer".into())
                            }
                        }
                    }
                },
            }
        }
        DoorRoute::Surplus => {
            const SURPLUS_UNCERTAIN: &str = "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base USDC balance in Private Cloud and clear the alert before sending again.";
            let mut g = vec![transport_chip(fw.token_tor), if cfg.surplus_require_zdr { "Zero Data Retention" } else { "Surplus marketplace" }.to_string()];
            append_context_chips(&mut g, masked_count, citations.as_deref());
            let (api_key, signing_wallet) = {
                let guard = lock_state(&runtime.credentials)?;
                (guard.surplus_api_key().map(str::to_string),
                 guard.wallet_address_for_kind(WalletKind::Surplus).zip(guard.wallet_private_key_for_kind(WalletKind::Surplus)).map(|(a, k)| (a.to_string(), cloak_core::WalletSigningKey::new(k.to_string()))))
            };
            if cfg.surplus_uncertain_payment.is_some() { not_sent(SURPLUS_UNCERTAIN, g, "Surplus uncertain payment guard active") }
            else if fw.token_tor && runtime.vm_sender().is_none() { not_sent(START_CLOAK_WORDS, g, "Cloak isn't running") }
            else if api_key.is_none() && signing_wallet.is_none() { not_sent(cloak_door::SURPLUS_WALLET_WORDS, g, "No Surplus wallet or key") }
            else if let Ok(sender) = runtime.ensure_sender_client().await {
                let _surplus_lock = runtime.surplus_gate.lock().await;
                let live_cfg = runtime.door_state.config();
                if live_cfg.surplus_uncertain_payment.is_some() { not_sent(SURPLUS_UNCERTAIN, g, "Surplus uncertain payment guard active") }
                else {
                    let client = cloak_door::SurplusClient::new(sender, runtime.chat_identity(&request.chat_id, DoorRoute::Surplus)?, fw.token_tor);
                    let signed_guard = Arc::new(AtomicBool::new(false));
                    let sg_cb = Arc::clone(&signed_guard);
                    match unless_stopped(&stopped, async {
                        announce_sending();
                        client.chat_completions(
                            &body, Some(&requested_model), live_cfg.surplus_require_zdr, live_cfg.surplus_privacy_level,
                            live_cfg.surplus_route_objective, live_cfg.surplus_min_discount_pct, live_cfg.surplus_provider_pin.as_deref(),
                            api_key.as_deref(), signing_wallet.as_ref().map(|(a, k)| (a.as_str(), k)),
                            live_cfg.surplus_max_turn_micro_usd, live_cfg.surplus_prefer_permit2_upto, Some(&live_cfg.spend_policy),
                            |entry| { sg_cb.store(true, Ordering::SeqCst); let u = runtime.door_state.update_config(|c| c.surplus_uncertain_payment = Some(entry)); runtime.save_config_and_sync(&u).map_err(|e| e.to_string()) },
                        ).await
                    }).await {
                        None => stopped_reply("Surplus", g),
                        Some(Ok(res)) => {
                            if signed_guard.load(Ordering::SeqCst) { let _ = runtime.save_config_and_sync(&runtime.door_state.update_config(|c| c.surplus_uncertain_payment = None)); }
                            let (tokens, (rb, rc)) = (completion_tokens(&res.body), restore_bytes_if(restores, res.body, &redaction_map));
                            if let Some(ref p) = res.receipt.provider { g.push(format!("Served by {p}")); }
                            if let Some(ref c) = res.receipt.cost_usd { g.push(format!("Paid {c}")); }
                            CloudReply { tokens, restored_count: rc, cost_micro_usd: res.receipt.buyer_cost_micro_usd.unwrap_or(0), surplus_receipt: Some(res.receipt), ..CloudReply::completed("Surplus", &requested_model, extract_assistant_text(&rb), None, None, g) }
                        }
                        Some(Err(err)) => {
                            note_failure("surplus", &err);
                            let f = if matches!(err.code, "surplus_unreachable" | "surplus_cap_exceeded" | "surplus_guard_persist_failed") { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent };
                            CloudReply::failed(f, format!("Surplus stopped before it answered. {}", err.message), g, "Surplus didn't answer".into())
                        }
                    }
                }
            } else { not_started("Surplus", g) }
        }
        DoorRoute::Zkapi => {
            let mut g = vec!["Runs in the Sealed VM, which has no network card".into(), "Tor and Cover Traffic always on".into(), "Nothing links to your account or wallet".into()];
            append_context_chips(&mut g, masked_count, citations.as_deref());
            match runtime.current_zkapi_client() {
                None => not_sent("zkAPI Anon Inference needs the Sealed VM. Start it in **Private Cloud**, then try again.", g, "zkAPI sealed VM stopped"),
                Some(_) if *stopped.borrow() => stopped_reply("zkAPI sealed VM", g),
                Some(zkapi) => {
                    let identity = runtime.chat_identity(&request.chat_id, DoorRoute::Zkapi)?;
                    announce_sending();
                    let asked = zkapi.chat_completion(&body, &identity, stop_pressed(stopped.clone())).await;
                    if let Err(err) = &asked && !matches!(err.code, "zkapi_unreachable" | "pay_frame_too_large" | "funding_required" | "withdrawal_pending" | "busy" | "invalid_model" | "model_budget_unavailable" | "invalid_request_error" | "request_cancelled" | "request_stopped") {
                        runtime.forget_chat_identity(&request.chat_id);
                    }
                    match asked {
                        Err(_) if *stopped.borrow() => stopped_reply("zkAPI sealed VM", g),
                        Ok(raw) => { let (rb, rc) = restore_bytes_if(restores, raw, &redaction_map); CloudReply { restored_count: rc, ..CloudReply::completed("zkAPI sealed VM", &requested_model, extract_assistant_text(&rb), None, None, g) } }
                        Err(err) => { note_failure("zkapi", &err); CloudReply::failed(ChatTurnFailure::MayHaveSent, format!("zkAPI stopped before it answered. {}\n\nCheck that Tor is connected and your zkAPI deposit is funded in **Private Cloud**.", err.message), g, "zkAPI didn't answer".into()) }
                    }
                }
            }
        }
        route @ (DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy
            | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes) => {
            let pid = route.as_str();
            let via_tor = if route == DoorRoute::PrimeInference { cfg.prime_tor } else { fw.token_tor };
            let mut g = vec![transport_chip(via_tor)];
            if route == DoorRoute::Chutes { g.push("Standard HTTPS (not client-encrypted)".into()); }
            if route == DoorRoute::AkashMl { g.push("Transient · 30d error-log exception".into()); }
            append_context_chips(&mut g, masked_count, citations.as_deref());
            let key = lock_state(&runtime.credentials)?.provider_api_key(pid).map(str::to_string);
            match key {
                None => not_sent(&format!("Add your {} API key in Private Cloud.", route.display_name()), g, &format!("No {} key", route.display_name())),
                Some(_) if via_tor && runtime.vm_sender().is_none() => not_sent(START_CLOAK_WORDS, g, "Cloak isn't running"),
                Some(k) => {
                    let transport = if via_tor {
                        match runtime.ensure_sender_client().await {
                            Ok(s) => Ok(cloak_door::CompatTransport::via_sender(s, &runtime.chat_identity(&request.chat_id, route)?, true)),
                            Err(_) => Err(()),
                        }
                    } else if let Ok(s) = runtime.ensure_sender_client().await {
                        Ok(cloak_door::CompatTransport::via_sender(s, &runtime.chat_identity(&request.chat_id, route)?, false))
                    } else { cloak_door::CompatTransport::direct().map_err(|_| ()) };
                    match transport {
                        Err(_) => not_started(route.display_name(), g),
                        Ok(tr) => {
                            let s = cloak_door::CloudRouteSettings::from_config(&cfg);
                            match unless_stopped(&stopped, async {
                                announce_sending();
                                let mut rx = cloak_door::compat_stream(route, &s, &k, body, restores.then(|| redaction_map.clone()), tr).await?;
                                let (mut text, mut tokens) = (String::new(), None);
                                while let Some(ev) = rx.recv().await {
                                    match ev {
                                        cloak_door::StreamEvent::TextDelta { text: d } => { text.push_str(&d); let _ = on_reply.send(d); }
                                        cloak_door::StreamEvent::Completed { usage, .. } => {
                                            tokens = usage.and_then(|u| Some(Tokens { input: u.prompt_tokens?, output: u.completion_tokens? }));
                                        }
                                        cloak_door::StreamEvent::Failed { code, message } => return Err(cloak_door::DoorFailure::new(reqwest::StatusCode::BAD_GATEWAY, "provider_stream_failed", format!("{code}: {message}"))),
                                        _ => {}
                                    }
                                }
                                Ok((text, tokens))
                            }).await {
                                None => stopped_reply(route.display_name(), g),
                                Some(Ok((ans, tokens))) => CloudReply { tokens, ..CloudReply::completed(route.display_name(), &requested_model, Some(ans).filter(|t| !t.trim().is_empty()), None, None, g) },
                                Some(Err(err)) => {
                                    note_failure(pid, &err);
                                    let f = if matches!(err.code, "provider_unreachable" | "engy_no_eligible_worker" | "chutes_attestation_failed") { ChatTurnFailure::NotSent } else { ChatTurnFailure::MayHaveSent };
                                    CloudReply::failed(f, format!("{} stopped before it answered. {}", route.display_name(), err.message), g, format!("{} didn't answer", route.display_name()))
                                }
                            }
                        }
                    }
                }
            }
        }
        DoorRoute::Local => unreachable!(),
    };
    let reported_cost_micro_usd = cloud.venice_cost.and_then(|c| c.total_compute_micro_usd()).unwrap_or(0);
    if let Some(cost) = cloud.venice_cost {
        let mut parts = Vec::new();
        if let Some(d) = cost.diem_micro_units() { parts.push(format_diem(d)); }
        if let Some(u) = cost.usd_micro_units() { parts.push(format!("{} USD credit", format_micro_usd(u))); }
        if !parts.is_empty() {
            sent_request.spending_detail = format!("Reported usage: {} ({} compute value).", parts.join(" + "), format_micro_usd(reported_cost_micro_usd));
        }
    }
    let status = if scrub.secret_count > 0 || masked_count > 0 { "scrubbed" } else { "allowed" };
    let usage_receipt = (cloud.failure.is_none() && !cloud.stopped).then(|| {
        let (pt, ct) = (cloud.tokens.as_ref().map(|t| t.input), cloud.tokens.as_ref().map(|t| t.output));
        let total_tokens = match (pt, ct) { (Some(p), Some(c)) => Some(p.saturating_add(c)), (p, c) => p.or(c) };
        let nz = (cloud.cost_micro_usd > 0).then_some(cloud.cost_micro_usd);
        let (fk, cs, cm, rl) = match request.route {
            DoorRoute::Surplus => (cloak_core::CloudFundingKind::WalletPayment, if nz.is_some() { cloak_core::CloudCostSource::Reported } else { cloak_core::CloudCostSource::Unknown }, nz, "Base USDC (Surplus)"),
            DoorRoute::Venice => (match pays { VenicePays::Key => cloak_core::CloudFundingKind::AccountCredit, VenicePays::Wallet => cloak_core::CloudFundingKind::WalletPayment }, cloak_core::CloudCostSource::Unknown, nz, match pays { VenicePays::Key => "Venice API Key", VenicePays::Wallet => "Base USDC (Venice)" }),
            DoorRoute::Tempo => (cloak_core::CloudFundingKind::WalletPayment, cloak_core::CloudCostSource::Unknown, nz, "Tempo USDC.e"),
            DoorRoute::Zkapi => (cloak_core::CloudFundingKind::WalletPayment, cloak_core::CloudCostSource::Unknown, None, "zkAPI ETH"),
            DoorRoute::Near => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, None, "NEAR TEE"),
            DoorRoute::PrimeInference => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, nz, "Prime Inference"),
            DoorRoute::OpenRouter => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, nz, "OpenRouter"),
            DoorRoute::Engy => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, nz, "Engy (SN53)"),
            DoorRoute::DeepInfra => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, nz, "DeepInfra"),
            DoorRoute::AkashMl => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, nz, "AkashML"),
            DoorRoute::Chutes => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, nz, "Chutes (SN64)"),
            DoorRoute::Local => (cloak_core::CloudFundingKind::AccountCredit, cloak_core::CloudCostSource::Unknown, Some(0), "Local PC"),
        };
        let receipt = cloak_core::CloudUsageReceipt {
            funding_kind: fk, cost_source: cs, status: cloak_core::CloudUsageStatus::Settled,
            prompt_tokens: pt, completion_tokens: ct, total_tokens, compute_value_micro_usd: cm,
            diem_credits_micro_usd: None, usd_credits_micro_usd: None, eth_spent_gwei: None,
            rail_label: Some(rl.to_string()),
            note: cloud.surplus_receipt.as_ref().and_then(|r| r.provider.as_ref()).map(|p| format!("Served by {p}")),
            cached_input_tokens: None, reasoning_tokens: None, upstream_request_id: None,
            cancellation_confirmed: None, metering_delay_warning: false,
        };
        runtime.parity.record_cloud_activity(cloak_core::CloudActivityEvent {
            id: turn_id.clone(), timestamp: Utc::now(), source: "chat".to_string(), app_name: "Cloak Chat".to_string(),
            provider: request.route.display_name().to_string(), model: requested_model.clone(),
            funding_kind: receipt.funding_kind, cost_source: receipt.cost_source, status: receipt.status,
            prompt_tokens: receipt.prompt_tokens, completion_tokens: receipt.completion_tokens,
            compute_value_micro_usd: receipt.compute_value_micro_usd, diem_credits_micro_usd: None,
            usd_credits_micro_usd: None, eth_spent_gwei: None, rail_label: rl.to_string(), note: receipt.note.clone(),
        });
        receipt
    });
    let effective_cost = if cloud.cost_micro_usd > 0 { cloud.cost_micro_usd } else { reported_cost_micro_usd };
    runtime.record_ui_activity(make_chat_activity(
        &turn_id, &now, request.route, &requested_model, status, scrub.secret_count as u32, masked_count as u32,
        scrub.secret_kinds.clone(), effective_cost, cloud.activity_summary, cloud.guarantees.join(" · "),
        cloud.near_signature.as_ref().map(|s| s.title().to_string()), truncate_preview(&scrub.scrubbed, 260),
    ));
    emit_snapshot(app, runtime);
    let sent_request_out = (cloud.failure != Some(ChatTurnFailure::NotSent)).then_some(sent_request);
    if let Some(ref sent_record) = sent_request_out {
        let turn_usage = trust_proofs::build_turn_usage(request.route, pays, cloud.venice_cost.as_ref(), cloud.failure.is_some() || cloud.stopped);
        runtime.trust_state.record_receipt(trust_proofs::receipt_entry_from_sent_with_usage(sent_record, cloud.near_signature.as_ref(), cloud.restored_count, Some(turn_usage))?);
    }
    let mut final_guarantees = cloud.guarantees;
    if degraded_privacy_reason.is_some() { final_guarantees.push("Regex-only (Smart masking unavailable)".to_string()); }
    Ok(ChatTurnResponse {
        id: turn_id, route: request.route, model: requested_model, reply: cloud.reply, failure: cloud.failure,
        stopped: cloud.stopped, secrets_detected: scrub.secret_count as u32, secret_kinds: scrub.secret_kinds,
        entities_masked: masked_count as u32, cost_micro_usd: effective_cost, tokens: cloud.tokens,
        restored_count: cloud.restored_count, near_signature: cloud.near_signature, sent_request: sent_request_out,
        guarantees: final_guarantees, timestamp: now, citations, attestation_summary: cloud.attestation_summary,
        surplus_receipt: cloud.surplus_receipt, usage_receipt, degraded_privacy_reason, ..ChatTurnResponse::default()
    })
}
#[derive(Default)]
struct CloudReply {
    reply: String, tokens: Option<Tokens>, venice_cost: Option<VeniceCost>, restored_count: u32,
    cost_micro_usd: u64, surplus_receipt: Option<cloak_core::SurplusTurnReceipt>,
    near_signature: Option<NearSignatureDto>, attestation_summary: Option<String>,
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
    fn failed(failure: ChatTurnFailure, reply: String, guarantees: Vec<String>, activity_summary: String) -> Self {
        Self { reply, guarantees, activity_summary, failure: Some(failure), ..Self::default() }
    }
    fn stopped(rail: &str, sent: bool, guarantees: Vec<String>) -> Self {
        Self {
            reply: "You stopped this message.".to_string(), guarantees,
            activity_summary: format!("Stopped before {rail} answered"),
            failure: Some(if sent { ChatTurnFailure::MayHaveSent } else { ChatTurnFailure::NotSent }),
            stopped: true, ..Self::default()
        }
    }
}
fn transport_chip(via_tor: bool) -> String { if via_tor { "Over Tor" } else { "Direct connection" }.to_string() }
fn masked_chip(n: usize) -> String { if n == 1 { "1 personal detail replaced".to_string() } else { format!("{n} personal details replaced") } }
fn citations_chip(n: usize) -> String { if n == 1 { "1 Library note".to_string() } else { format!("{n} Library notes") } }
struct LocalReply { reply: String, model: String, guarantees: Vec<String>, failure: Option<ChatTurnFailure>, stopped: bool }
impl LocalReply {
    fn stopped(model: &str) -> Self {
        Self { reply: String::new(), model: model.to_string(), guarantees: vec![STAYED_LOCAL.to_string(), "$0.00".to_string()], failure: Some(ChatTurnFailure::MayHaveSent), stopped: true }
    }
}
fn extract_assistant_text(bytes: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(bytes).ok()?.get("choices")?.as_array()?.first()?.get("message")?.get("content")?.as_str().map(str::to_string)
}
fn completion_tokens(bytes: &[u8]) -> Option<Tokens> { Tokens::from_usage(serde_json::from_slice::<Value>(bytes).ok()?.get("usage")?) }
fn protected_prompt(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(body).ok()?.get("messages")?.as_array()?.last()?.get("content")?.as_str().map(str::to_string)
}
fn protected_earlier(body: &[u8]) -> Option<Vec<ReviewMessageDto>> {
    let val = serde_json::from_slice::<Value>(body).ok()?;
    let (_, earlier) = val.get("messages")?.as_array()?.split_last()?;
    earlier.iter().filter(|m| m.get("role").and_then(Value::as_str) != Some("system"))
        .map(|m| Some(ReviewMessageDto {
            role: serde_json::from_value::<ChatRole>(m.get("role")?.clone()).ok()?,
            content: m.get("content")?.as_str()?.to_string(),
        })).collect()
}
fn masked_kinds(redaction_map: &RedactionMap) -> Vec<String> {
    let mut kinds: Vec<String> = redaction_map.aliases().keys()
        .filter_map(|a| a.strip_prefix('[')?.strip_suffix(']')?.rsplit_once('_').map(|(k, _)| k.to_string())).collect();
    kinds.sort();
    kinds.dedup();
    kinds
}
fn recent_history(history: &[ChatHistoryMessage]) -> &[ChatHistoryMessage] {
    let mut used = 0;
    let kept = history.iter().rev().take_while(|m| {
        used += m.sent().chars().count() + m.attachments.iter().map(|f| f.text.chars().count()).sum::<usize>();
        used <= MAX_CHAT_HISTORY_CHARS
    }).count();
    &history[history.len() - kept..]
}
fn chat_scan_text(prompt: &str, attachments: &[ChatAttachment], notes: Option<&str>, history: &[ChatHistoryMessage]) -> String {
    std::iter::once(prompt)
        .chain(attachments.iter().map(|f| f.text.as_str()))
        .chain(notes)
        .chain(history.iter().flat_map(|m| std::iter::once(m.sent()).chain(m.attachments.iter().map(|f| f.text.as_str()))))
        .collect::<Vec<_>>().join("\n\n")
}
fn attachments_stay_local(request: &ChatTurnRequest) -> bool {
    request.route == DoorRoute::Local || (request.attachments.is_empty() && request.history.iter().all(|m| m.attachments.is_empty()))
}
const MAX_VISION_IMAGES_PER_TURN: usize = 4;
const MAX_MULTIMODAL_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
fn sent_images(attachments: &[ChatAttachment]) -> impl Iterator<Item = (&str, &str)> {
    attachments.iter().filter(|a| a.kind == ChatAttachmentKind::Image)
        .filter_map(|a| Some((a.image_mime_type.as_deref().unwrap_or("image/png"), a.image_data_base64.as_deref()?)))
        .take(MAX_VISION_IMAGES_PER_TURN)
}
fn validate_local_image_limits(attachments: &[ChatAttachment]) -> Result<(), AppError> {
    if sent_images(attachments).fold(0usize, |t, (_, b)| t.saturating_add(b.len())) > MAX_MULTIMODAL_PAYLOAD_BYTES {
        return Err(AppError::InvalidInput("Attached images exceed the 8 MB per-message limit.".to_string()));
    }
    Ok(())
}
fn with_attachments(content: &str, attachments: &[ChatAttachment]) -> String {
    let text_files: Vec<&ChatAttachment> = attachments.iter().filter(|f| !f.text.is_empty()).collect();
    if text_files.is_empty() { return content.to_string(); }
    let files = text_files.iter().map(|f| format!("### {}{}\n{}", f.name, if f.truncated { " (truncated)" } else { "" }, f.text)).collect::<Vec<_>>().join("\n\n");
    format!("[Local Context — stays strictly on this PC; use when relevant to answer the user's request]\n## Attached Local Files\n{files}\n[/Local Context]\n\nUser message:\n{content}")
}
fn local_message_content(content: &str, attachments: &[ChatAttachment]) -> Value {
    let text = with_attachments(content, attachments);
    let images: Vec<(&str, &str)> = sent_images(attachments).collect();
    if images.is_empty() { return Value::String(text); }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    for (mime, b64) in images { parts.push(json!({ "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } })); }
    Value::Array(parts)
}
fn local_chat_messages(local_context: Option<&str>, notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str, attachments: &[ChatAttachment]) -> Vec<Value> {
    let mut out = Vec::new();
    let sys = match (local_context, notes) {
        (Some(lc), Some(n)) => Some(format!("{lc}\n\n{n}")),
        (Some(lc), None) => Some(lc.to_string()),
        (None, Some(n)) => Some(n.to_string()),
        (None, None) => None,
    };
    if let Some(s) = sys { out.push(json!({ "role": "system", "content": s })); }
    for m in history {
        let content = if m.role == ChatRole::User { local_message_content(&m.content, &m.attachments) } else { Value::String(with_attachments(&m.content, &m.attachments)) };
        out.push(json!({ "role": m.role, "content": content }));
    }
    out.push(json!({ "role": "user", "content": local_message_content(prompt, attachments) }));
    out
}
fn blocks_before_send(request: &ChatTurnRequest, block_secrets: bool, secret_count: usize) -> bool {
    request.route != DoorRoute::Local && block_secrets && secret_count > 0 && !request.allow_scrub_and_send
}
fn chat_messages(notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str) -> Vec<Value> {
    notes.map(|c| json!({ "role": "system", "content": c })).into_iter()
        .chain(history.iter().map(|m| json!({ "role": m.role, "content": with_attachments(m.sent(), &m.attachments) })))
        .chain([json!({ "role": "user", "content": prompt })]).collect()
}
fn cloud_chat_messages(notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str, scrub_secrets: bool) -> Vec<Value> {
    if !scrub_secrets { return chat_messages(notes, history, prompt); }
    let scrub = |t: &str| PrivacyShield::scrub_secrets(t).0;
    let cleaned: Vec<ChatHistoryMessage> = history.iter()
        .map(|m| ChatHistoryMessage { role: m.role, content: scrub(m.sent()), reworded: None, attachments: Vec::new() }).collect();
    chat_messages(notes.map(scrub).as_deref(), &cleaned, &scrub(prompt))
}
fn local_request_body(model: &str, messages: &[Value], effort: ResponseEffort, built_in: bool) -> Value {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if takes_response_effort(model) {
        if built_in { body["chat_template_kwargs"] = json!({ "reasoning_effort": effort }); }
        else { body["reasoning_effort"] = json!(effort); }
    }
    body
}
async fn dispatch_local_loopback(runtime: &CloakRuntime, cfg: &CloakConfig, requested_model: &str, messages: &[Value], local_secret_count: usize, on_text: impl FnMut(&str)) -> LocalReply {
    let target = match cfg.local_server_url.as_deref() {
        Some(url) => is_loopback_url(url).then(|| ("Local server".to_string(), url.to_string(), requested_model.to_string(), false)),
        None => {
            let m = runtime.managed_llama.status();
            m.base_url.filter(|_| m.running).map(|u| (format!("Built-in model ({})", m.gpu_backend.label()), u, m.model_name.unwrap_or_else(|| requested_model.to_string()), true))
        }
    };
    if let Some((kind, base_url, model, built_in)) = target && let Ok(client) = LocalLoopbackClient::new(&base_url) {
        let _lease = built_in.then(|| {
            let st = runtime.managed_llama.status();
            let mid = st.model_id.as_deref().unwrap_or(&model);
            let est_bytes = find_curated_model(mid, None)
                .map(|s| (s.memory_gib.max(1.0) * 1_073_741_824.0) as u64).unwrap_or(4_294_967_296);
            HeavyLeaseGuard::acquire(Arc::clone(&runtime.memory_governor), cloak_core::HeavyModelKind::LocalChat, mid, est_bytes)
        });
        let body = serde_json::to_vec(&local_request_body(&model, messages, cfg.response_effort, built_in)).unwrap_or_default();
        let guarantees = vec![STAYED_LOCAL.to_string(), kind.clone(), "$0.00".to_string()];
        return match client.stream_chat_completions(&body, on_text).await {
            Ok(text) => {
                let answer = Some(text).filter(|t| !t.trim().is_empty());
                LocalReply {
                    failure: answer.is_none().then_some(ChatTurnFailure::MayHaveSent),
                    reply: answer.unwrap_or_else(|| "The model on this PC sent an empty reply. Try again.".to_string()),
                    model, guarantees, stopped: false,
                }
            }
            Err(err) => {
                session_log::note("model", format!("{kind} could not answer: {err:?}"));
                LocalReply {
                    reply: "The model on this PC couldn't answer. Try again, or check it in Local Models.".to_string(),
                    model, guarantees, failure: Some(ChatTurnFailure::MayHaveSent), stopped: false,
                }
            }
        };
    }
    let secret_note = match local_secret_count {
        0 => String::new(),
        1 => " The secret Cloak found stayed on this PC.".to_string(),
        n => format!(" The {n} secrets Cloak found stayed on this PC."),
    };
    LocalReply {
        reply: format!("No model on this PC is running.{secret_note}\n\nStart one in **Local Models**, or choose one there from a server on this PC such as Ollama or LM Studio."),
        model: requested_model.to_string(),
        guarantees: vec![STAYED_LOCAL.to_string(), "No local server yet".to_string(), "$0.00".to_string()],
        failure: Some(ChatTurnFailure::NotSent), stopped: false,
    }
}
fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{collected}…") } else { collected }
}
tauri_rt_cmd!(discover_local_servers() -> Vec<DiscoveredLocalServerDto>, |rt| {
    let active_url = rt.door_state.config().local_server_url;
    Ok(discover_loopback_servers(Duration::from_millis(800)).await.into_iter().map(|s| {
        let active = active_url.as_deref() == Some(s.base_url.as_str());
        DiscoveredLocalServerDto {
            kind: s.kind, base_url: s.base_url,
            effort_models: s.models.iter().filter(|m| takes_response_effort(m)).cloned().collect(),
            models: s.models, active,
            execution_locality: match s.execution_locality {
                cloak_door::ExecutionLocality::VerifiedOnDevice => "verifiedOnDevice",
                cloak_door::ExecutionLocality::ExternalLoopbackUnverified => "externalLoopbackUnverified",
            }.to_string(),
            locality_note: s.locality_note,
            target_evidence: s.target_evidence,
        }
    }).collect())
});
tauri_emit_cmd!(set_local_server(base_url: Option<String>, model: Option<String>) -> AppStateSnapshot, |_app, rt| rt.set_local_server_internal(base_url, model));
blocking_rt_cmd!(list_rag_folders() -> Vec<RagFolderDto>, |rt| rt.list_rag_folders_internal());
blocking_rt_cmd!(add_rag_folder(path: String) -> RagFolderDto, |rt| rt.add_rag_folder_internal(&path));
blocking_rt_cmd!(remove_rag_folder(folder_id: String) -> bool, |rt| rt.remove_rag_folder_internal(&folder_id));
blocking_rt_cmd!(reindex_rag_folder(folder_id: String) -> RagFolderDto, |rt| rt.reindex_rag_folder_internal(&folder_id));
blocking_rt_cmd!(get_rag_index_size() -> RagIndexSize, |rt| rt.rag_index_size_internal());
blocking_rt_cmd!(clear_rag_index() -> RagIndexSize, |rt| rt.clear_rag_index_internal());
blocking_rt_cmd!(get_provider_credentials_status() -> ProviderCredentialsStatusDto, |rt| rt.provider_credentials_status());
blocking_rt_cmd!(search_rag(query: String, limit: Option<usize>) -> Vec<RagHitDto>, |rt| rt.search_rag_internal(&query, limit.unwrap_or(6).clamp(1, 50)));
blocking_rt_cmd!(set_near_api_key(api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
    rt.workspace_runs.invalidate();
    lock_state(&rt.credentials)?.set_near_api_key(api_key).map_err(|e| AppError::Storage(e.to_string()))?;
    rt.provider_credentials_status()
});
tauri_rt_cmd!(verify_near_tee(model: Option<String>) -> NearAttestationResultDto, |rt| {
    let cfg = rt.door_state.config();
    if let Some(refusal) = cfg.security_profile().route_refusal(DoorRoute::Near) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let target_model = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty() && m != "cloak-local")
        .or_else(|| cfg.chat_models.get(&DoorRoute::Near).map(|m| m.trim().to_string()).filter(|m| !m.is_empty()))
        .unwrap_or_else(|| DEFAULT_NEAR_MODEL.to_string());
    let failed = |summary: String| NearAttestationResultDto { ok: false, model: target_model.clone(), summary, ..Default::default() };
    let Some(via) = NearRoute::pick(cfg.firewall_snapshot.near_tor, rt.tor_manager.socks_addr()) else {
        return Ok(failed("Tor is stopped. Start Tor to check NEAR hardware through Tor, or turn off Tor for NEAR AI.".to_string()));
    };
    let client = match near_client().await {
        Ok(c) => c,
        Err(err) => { note_failure("near", &err); rt.trust_state.check_stopped(&target_model, err.code); return Ok(failed(err.message)); }
    };
    match client.check(&target_model, via, cfg.proof_freshness.seconds(), false).await {
        Ok(proof) => {
            rt.trust_state.check_passed(&target_model, &proof, cfg.firewall_snapshot.near_tor);
            let summary = proof.summary();
            Ok(NearAttestationResultDto {
                ok: true, model: target_model, model_servers: proof.model_servers, gpus: proof.gpus,
                model_key_fingerprint: Some(format!("{}…", proof.model_key.chars().take(16).collect::<String>())),
                gateway_tls_sha256: Some(format!("{}…", proof.gateway_tls_key_sha256.chars().take(16).collect::<String>())),
                tls_protocol: proof.tls_protocol, tls_key_exchange: proof.tls_key_exchange,
                hybrid_pqc: proof.hybrid_pqc, summary,
            })
        }
        Err(err) => { note_failure("near", &err); rt.trust_state.check_stopped(&target_model, err.code); Ok(failed(err.message)) }
    }
});
tauri_rt_cmd!(set_venice_api_key(api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
    let r = Arc::clone(rt);
    let status = tokio::task::spawn_blocking(move || {
        lock_state(&r.credentials)?.set_venice_api_key(api_key).map_err(|e| AppError::Storage(e.to_string()))?;
        r.provider_credentials_status()
    }).await??;
    expiry_care::sync_venice_key_expiry(rt, None).await;
    Ok(status)
});
tauri_rt_cmd!(test_venice_connection() -> VeniceConnectionCheckDto, |rt| {
    let cfg = rt.door_state.config();
    if let Some(refusal) = cfg.security_profile().route_refusal(DoorRoute::Venice) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let key = lock_state(&rt.credentials)?.venice_api_key().map(str::to_string);
    let use_tor = cfg.firewall_snapshot.token_tor;
    let not_conn = |summary: String| VeniceConnectionCheckDto { ok: false, model_count: 0, sample_models: Vec::new(), via_tor: use_tor, latency_ms: 0, summary };
    let Some(api_key) = key else {
        return Ok(not_conn("No Venice API key saved yet. Enter your Venice key above and click Save key.".to_string()));
    };
    let sender = match rt.ensure_sender_client().await { Ok(s) => s, Err(e) => return Ok(not_conn(e.to_string())) };
    match VeniceClient::new(sender, fresh_64_hex_identity(), use_tor).fetch_models(&api_key).await {
        Ok(res) => {
            let count = res.model_ids.len();
            let transport = if res.via_tor { "Tor" } else { "Direct HTTPS" };
            Ok(VeniceConnectionCheckDto {
                ok: true, model_count: count, sample_models: res.model_ids.into_iter().take(6).collect(),
                via_tor: res.via_tor, latency_ms: res.latency_ms,
                summary: format!("Connected to Venice ({transport} · {}ms · {count} models available)", res.latency_ms),
            })
        }
        Err(err) => { note_failure("venice", &err); Ok(not_conn(err.message)) }
    }
});
tauri_rt_cmd!(list_provider_models(route: DoorRoute) -> Value, |rt| {
    let cfg = rt.door_state.config();
    if let Some(refusal) = cfg.security_profile().route_refusal(route) { return Err(AppError::SecurityProfileBlocked(refusal)); }
    let fw = &cfg.firewall_snapshot;
    let listed = match route {
        DoorRoute::Local => return Err(AppError::InvalidInput("Local AI models are found on this PC, not listed by a provider.".to_string())),
        DoorRoute::Near => {
            let via = NearRoute::pick(fw.near_tor, rt.tor_manager.socks_addr())
                .ok_or_else(|| AppError::Runtime("Tor isn't running. Start Tor in Private Cloud.".to_string()))?;
            near_client().await.map_err(|e| { note_failure("near", &e); AppError::Runtime(e.message) })?.models(via, false).await
        }
        DoorRoute::Venice => {
            if fw.token_tor && rt.vm_sender().is_none() { return Err(AppError::Runtime("Start Cloak to load Venice models.".to_string())); }
            VeniceClient::new(rt.ensure_sender_client().await?, fresh_64_hex_identity(), fw.token_tor).fetch_text_models().await
        }
        DoorRoute::Tempo => {
            if lock_state(&rt.credentials)?.wallet_private_key_for_kind(WalletKind::Tempo).is_none() {
                return Err(AppError::Runtime("Boundless lists its models once a Tempo wallet is set up in Funds.".to_string()));
            }
            if fw.token_tor && rt.vm_sender().is_none() { return Err(AppError::Runtime("Start Cloak to load the Boundless models.".to_string())); }
            rt.ensure_sender_client().await?.list_boundless_models().await
        }
        DoorRoute::Surplus => {
            if fw.token_tor && rt.vm_sender().is_none() { return Err(AppError::Runtime("Start Cloak to load Surplus models over Tor.".to_string())); }
            let api_key = lock_state(&rt.credentials)?.surplus_api_key().map(str::to_string);
            let (raw, models) = cloak_door::SurplusClient::new(rt.ensure_sender_client().await?, fresh_64_hex_identity(), fw.token_tor)
                .fetch_catalog(api_key.as_deref()).await.map_err(|e| { note_failure("surplus", &e); AppError::Runtime(e.message) })?;
            rt.parity.set_surplus_catalog(models);
            Ok(raw)
        }
        DoorRoute::Zkapi => match rt.current_zkapi_client() {
            Some(c) => c.list_models().await,
            None => return Err(AppError::Runtime("zkAPI lists its models once Tor and the Sealed VM are running.".to_string())),
        },
        route @ (DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy
            | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes) => {
            let via_tor = if route == DoorRoute::PrimeInference { cfg.prime_tor } else { fw.token_tor };
            if via_tor && rt.vm_sender().is_none() { return Err(AppError::Runtime(format!("Start Cloak to load {} models over Tor.", route.display_name()))); }
            let api_key = lock_state(&rt.credentials)?.provider_api_key(route.as_str()).map(str::to_string);
            let tr = if via_tor { cloak_door::CompatTransport::via_sender(rt.ensure_sender_client().await?, fresh_64_hex_identity(), true) }
                else if let Ok(s) = rt.ensure_sender_client().await { cloak_door::CompatTransport::via_sender(s, fresh_64_hex_identity(), false) }
                else { cloak_door::CompatTransport::direct().map_err(|e| AppError::Runtime(e.message))? };
            cloak_door::compat_list_models(route, &cloak_door::CloudRouteSettings::from_config(&cfg), api_key.as_deref(), tr).await
        }
    }.map_err(|e| { note_failure("model", &e); AppError::Runtime(e.message) })?;
    serde_json::from_slice(&listed).map_err(|_| {
        session_log::note("model", "the provider's model list is not JSON");
        AppError::Runtime("Cloak couldn't read the provider's model list. Try again.".to_string())
    })
});
tauri_rt_cmd!(list_vault_wallets() -> Vec<VaultWalletDto>, |rt| Ok(lock_state(&rt.credentials)?.list_wallets()));
tauri_rt_cmd!(set_provider_api_key(provider_id: String, api_key: Option<String>) -> ProviderCredentialsStatusDto, |rt| {
    let pid = cloak_core::ProviderId::parse(&provider_id);
    lock_state(&rt.credentials)?.set_provider_api_key(pid.as_str(), api_key).map_err(|e| AppError::Vault(e.to_string()))?;
    rt.door_state.invalidate_models_cache(pid.door_route());
    rt.provider_credentials_status()
});
#[tauri::command]
fn list_provider_definitions() -> Value {
    serde_json::to_value(cloak_core::ProviderRegistry::bundled().list()).unwrap_or_else(|_| json!([]))
}
#[tauri::command]
fn start_openrouter_pkce(callback_port: u16) -> Result<Value, AppError> {
    let sess = cloak_door::OpenRouterPkceSession::start(callback_port, Utc::now()).map_err(AppError::Runtime)?;
    Ok(json!({ "authUrl": sess.auth_url, "callbackUrl": sess.callback_url, "state": sess.state, "challenge": sess.challenge, "expiresAt": sess.expires_at.to_rfc3339() }))
}
blocking_rt_cmd!(create_local_wallet(kind: String, label: String) -> VaultWalletDto, |rt| {
    if kind.eq_ignore_ascii_case("zkapi") {
        return Err(AppError::InvalidInput("zkAPI uses a sealed LUKS2 payment disk inside the Phase-3 Hyper-V microVM rather than a host .cloakvault wallet. Create a Tempo, Venice, Surplus, or Arc wallet here.".into()));
    }
    let core_kind: WalletKind = serde_json::from_value(Value::String(kind)).map_err(|_| AppError::InvalidInput("Unknown wallet kind.".into()))?;
    lock_state(&rt.credentials)?.create_wallet(core_kind, label).map_err(|e| AppError::Vault(e.to_string()))
});
blocking_rt_cmd!(export_cloakvault(passphrase: String, destination_path: String) -> VaultExportResultDto, |rt| {
    let trimmed = destination_path.trim();
    if trimmed.is_empty() { return Err(AppError::InvalidInput("Choose where to save the backup.".to_string())); }
    lock_state(&rt.credentials)?.export_cloakvault(&passphrase, Path::new(trimmed)).map_err(|e| AppError::Vault(e.to_string()))
});
tauri_async_cmd!(inspect_cloakvault(source_path: String, passphrase: String) -> Result<VaultInspectResultDto, AppError> => {
    let trimmed = source_path.trim().to_string();
    if trimmed.is_empty() { return Err(AppError::InvalidInput(NO_BACKUP_FILE.to_string())); }
    tokio::task::spawn_blocking(move || {
        EncryptedCredentialStore::inspect_cloakvault(Path::new(&trimmed), &passphrase).map_err(|e| AppError::Vault(e.to_string()))
    }).await?
});
blocking_rt_cmd!(import_cloakvault(source_path: String, passphrase: String) -> VaultImportResultDto, |rt| {
    let trimmed = source_path.trim();
    if trimmed.is_empty() { return Err(AppError::InvalidInput(NO_BACKUP_FILE.to_string())); }
    lock_state(&rt.credentials)?.import_cloakvault(Path::new(trimmed), &passphrase).map_err(|e| AppError::Vault(e.to_string()))
});
tauri_rt_cmd!(get_wallet_balances() -> ChainBalanceSummaryDto, |rt| rt.compute_wallet_balances().await);
tauri_rt_cmd!(quote_chain_bridge(request: BridgeQuoteRequestDto) -> BridgeQuoteDto, |rt| {
    funds::ensure_wallet_terms(&rt.door_state.config())?;
    rt.quote_chain_bridge_internal(request).await
});
tauri_emit_cmd!(execute_chain_bridge(request: BridgeExecuteRequestDto) -> BridgeTransferRecordDto, |_app, rt| {
    funds::ensure_wallet_terms(&rt.door_state.config())?;
    rt.execute_chain_bridge_internal(request).await
});
tauri_rt_cmd!(list_bridge_transfers() -> Vec<BridgeTransferRecordDto>, |rt| rt.list_bridge_transfers_internal());
tauri_rt_cmd!(refresh_bridge_transfer_status(request_id: String) -> BridgeTransferRecordDto, |rt| rt.refresh_bridge_transfer_status_internal(&request_id).await);
blocking_rt_cmd!(list_gguf_catalog() -> GgufCatalogSnapshotDto, |rt| rt.list_gguf_catalog_internal());
blocking_rt_cmd!(get_local_models_enhanced() -> LocalModelsEnhancedDto, |rt| rt.local_models_enhanced_internal());
tauri_rt_cmd!(check_local_model_updates() -> Vec<ModelUpdateInfo>, |rt| rt.check_local_model_updates_internal(DEFAULT_HUGGINGFACE_BASE_URL).await);
blocking_rt_cmd!(toggle_pin_local_model(model_id: String) -> Vec<String>, |rt| rt.toggle_pin_local_model_internal(&model_id));
blocking_rt_cmd!(get_user_model_overrides() -> UserModelOverridesReport, |rt| Ok(rt.user_model_overrides_internal()));
tauri_rt_cmd!(get_kv_cache_status() -> EncryptedKvCacheStatus, |rt| Ok(rt.kv_cache_status_internal()));
tauri_rt_cmd!(shred_kv_cache() -> ShredKvCacheOutcomeDto, |rt| {
    let shredded_count = rt.shred_kv_cache_internal()?;
    Ok(ShredKvCacheOutcomeDto { shredded_count, status: rt.kv_cache_status_internal() })
});
blocking_rt_cmd!(set_kv_cache_persistent(persistent: bool) -> EncryptedKvCacheStatus, |rt| rt.set_kv_cache_persistent_internal(persistent));
#[tauri::command]
async fn open_user_model_overrides(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<UserModelOverridesReport, AppError> {
    let rt = Arc::clone(&runtime);
    let path = tokio::task::spawn_blocking(move || rt.ensure_user_model_overrides_template()).await??;
    let _ = app.opener().open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .or_else(|_| app.opener().reveal_item_in_dir(&path));
    Ok(runtime.user_model_overrides_internal())
}
#[tauri::command]
async fn download_gguf_model(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<GgufModelStatusDto, AppError> {
    let spec = find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let on_disk = || GgufModelStatusDto::from(&inspect_model_on_disk(&models_dir, spec.clone())).downloaded_bytes;
    run_download(&app, &runtime, &spec.id, &spec.display_name, &spec.files, on_disk).await?;
    Ok(GgufModelStatusDto::from(&inspect_model_on_disk(&models_dir, spec)))
}
#[tauri::command]
async fn download_unfiltered_adapter(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<UnfilteredAdapterDto, AppError> {
    let spec = find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let adapter = spec.unfiltered_lora.ok_or_else(|| AppError::InvalidInput(format!("{} has no Unfiltered adapter.", spec.display_name)))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let on_disk = || inspect_adapter_on_disk(&models_dir, adapter.clone()).downloaded_bytes;
    run_download(&app, &runtime, &adapter.id, "Unfiltered adapter", std::slice::from_ref(&adapter.file), on_disk).await?;
    Ok(UnfilteredAdapterDto::from(&inspect_adapter_on_disk(&models_dir, adapter)))
}
async fn run_download(app: &AppHandle, runtime: &CloakRuntime, id: &str, name: &str, files: &[ModelFileSpec], on_disk: impl Fn() -> u64) -> Result<(), AppError> {
    let models_dir = default_models_dir(&runtime.data_dir);
    let total_bytes: u64 = files.iter().map(|f| f.size).sum();
    let initial_file = files.iter().find(|f| f.is_weights_gguf()).or_else(|| files.first()).map_or_else(|| id.to_string(), |f| f.path.clone());
    struct DownloadSlotGuard<'a> { runtime: &'a CloakRuntime, id: String }
    impl Drop for DownloadSlotGuard<'_> {
        fn drop(&mut self) { if let Ok(mut d) = self.runtime.downloads.lock() { d.remove(&self.id); } }
    }
    let (stop_tx, stop_rx) = oneshot::channel();
    {
        let mut downloads = lock_state(&runtime.downloads)?;
        if downloads.contains_key(id) { return Err(AppError::InvalidInput(format!("{name} is already downloading."))); }
        downloads.insert(id.to_string(), Some(stop_tx));
    }
    let _slot_guard = DownloadSlotGuard { runtime, id: id.to_string() };
    let emit_progress = |downloaded: u64, percent: f64, phase: &str, message: String| {
        let _ = app.emit(EVENT_MODEL_DOWNLOAD_PROGRESS, ModelDownloadProgressEvent {
            model_id: id.to_string(), file_name: initial_file.clone(), downloaded_bytes: downloaded,
            total_bytes, percent, phase: phase.to_string(), message,
        });
    };
    let already = on_disk();
    emit_progress(already, already as f64 / total_bytes.max(1) as f64 * 100.0, "downloading", format!("Starting download of {name}…"));
    let (app_p, name_p) = (app.clone(), name.to_string());
    let throttle = Arc::new(Mutex::new((Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now), -1.0_f64, usize::MAX)));
    let cancel = Arc::new(AtomicBool::new(false));
    let reuse_roots = cloak_core::local_weight_search_roots(&models_dir);
    let download = cloak_core::download_files_with_cancel(
        &models_dir, id, files, DEFAULT_HUGGINGFACE_BASE_URL, &reuse_roots,
        cloak_core::PARALLEL_DOWNLOAD_THRESHOLD_BYTES, Some(Arc::clone(&cancel)), move |prog| {
        if prog.reused { session_log::note("model", format!("used {} already on this PC", prog.file_path)); }
        let pct = ((prog.overall_bytes_downloaded as f64) / (prog.overall_total_bytes.max(1) as f64) * 100.0).clamp(0.0, 99.9);
        let should_emit = throttle.lock().is_ok_and(|mut st| {
            let now = Instant::now();
            if st.2 != prog.file_index || (pct - st.1).abs() >= 1.0 || now.duration_since(st.0) >= Duration::from_millis(180) || prog.file_bytes_downloaded >= prog.file_total_bytes {
                *st = (now, pct, prog.file_index); true
            } else { false }
        });
        if should_emit {
            let phase = if prog.file_bytes_downloaded >= prog.file_total_bytes { "verifying" } else { "downloading" };
            let message = if prog.reused { format!("Found {} on this PC ({}/{})", prog.file_path, prog.file_index + 1, prog.total_files) }
                else if phase == "verifying" { format!("Verifying SHA-256 for {} ({}/{})…", prog.file_path, prog.file_index + 1, prog.total_files) }
                else { format!("Downloading {name_p} · file {}/{} ({})", prog.file_index + 1, prog.total_files, prog.file_path) };
            let _ = app_p.emit(EVENT_MODEL_DOWNLOAD_PROGRESS, ModelDownloadProgressEvent {
                model_id: prog.model_id, file_name: prog.file_path, downloaded_bytes: prog.overall_bytes_downloaded,
                total_bytes: prog.overall_total_bytes, percent: pct, phase: phase.to_string(), message,
            });
        }
    });
    let outcome = tokio::select! { result = download => Ok(result), Ok(stop) = stop_rx => { cancel.store(true, Ordering::SeqCst); Err(stop) } };
    let result = match outcome {
        Ok(r) => r,
        Err(stop) => {
            if stop == DownloadStop::Cancel {
                let (dir, id) = (models_dir.clone(), id.to_string());
                tokio::task::spawn_blocking(move || delete_model_files(&dir, &id)).await?.map_err(logged("model", AppError::Model))?;
            }
            let (phase, msg, kept) = match stop {
                DownloadStop::Pause => ("paused", format!("Paused {name}"), on_disk()),
                DownloadStop::Cancel => ("cancelled", format!("Cancelled {name}"), 0),
            };
            emit_progress(kept, kept as f64 / total_bytes.max(1) as f64 * 100.0, phase, msg);
            return Ok(());
        }
    };
    match result {
        Ok(()) => { runtime.clear_model_stop(id); emit_progress(total_bytes, 100.0, "complete", format!("SHA-256 verified · {name} ready to run locally")); Ok(()) }
        Err(err) => { let msg = err.to_string(); emit_progress(0, 0.0, "failed", msg.clone()); Err(AppError::Model(msg)) }
    }
}
tauri_rt_cmd!(pause_gguf_download(model_id: String) -> bool, |rt| rt.stop_download(&model_id, DownloadStop::Pause));
tauri_rt_cmd!(cancel_gguf_download(model_id: String) -> bool, |rt| rt.stop_download(&model_id, DownloadStop::Cancel));
#[tauri::command]
async fn delete_gguf_model(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<bool, AppError> {
    let trimmed = model_id.trim().to_string();
    let _ = runtime.stop_download(&trimmed, DownloadStop::Cancel);
    let deadline = Instant::now() + Duration::from_secs(5);
    while runtime.is_downloading(&trimmed) && Instant::now() < deadline { tokio::time::sleep(Duration::from_millis(50)).await; }
    let rt = Arc::clone(&runtime);
    let deleted = tokio::task::spawn_blocking(move || rt.delete_gguf_model_internal(&trimmed)).await
        .map_err(|e| AppError::Model(format!("Delete model worker failed: {e}")))??;
    emit_snapshot(&app, &runtime);
    Ok(deleted)
}
#[tauri::command]
async fn show_gguf_model(model_id: String, app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    let spec = find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let dir = cloak_core::models::installed_model_dir(&default_models_dir(&runtime.data_dir), &spec);
    app.opener().reveal_item_in_dir(&dir).map_err(|e| {
        session_log::note("model", format!("could not show {}: {e:?}", spec.display_name));
        AppError::Model("Cloak couldn't open the model's folder. Try again.".to_string())
    })
}
tauri_rt_cmd!(started_commands() -> Vec<Vec<String>>, |rt| Ok([rt.tor_manager.command(), rt.managed_llama.command()].into_iter().flatten().collect()));
tauri_rt_cmd!(get_managed_llama_status() -> ManagedLlamaStatusDto, |rt| Ok(rt.managed_llama_status_dto(rt.managed_llama.status())));
fn taskmarket_err(e: cloak_core::TaskmarketError) -> AppError {
    match e {
        cloak_core::TaskmarketError::NetworkGateBlocked(m) | cloak_core::TaskmarketError::TorRequired(m) => AppError::SecurityProfileBlocked(m),
        cloak_core::TaskmarketError::InvalidState(m) => AppError::InvalidInput(m),
        other => AppError::Runtime(other.to_string()),
    }
}
fn tm_parse<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, AppError> {
    serde_json::from_value(if v.is_null() { json!({}) } else { v }).map_err(|e| AppError::InvalidInput(format!("invalid taskmarket params: {e}")))
}
fn tm_val<T: serde::Serialize>(v: T) -> Result<Value, AppError> { serde_json::to_value(v).map_err(|e| AppError::Runtime(e.to_string())) }
fn taskmarket_snapshot_json(c: &cloak_core::TaskmarketController) -> Result<Value, AppError> {
    let mut v = tm_val(c.snapshot())?;
    let platform = if cfg!(target_os = "windows") { "windows" } else if cfg!(target_os = "linux") { "linux" } else { "macos" };
    if let Some(o) = v.as_object_mut() {
        o.insert("platformIsolation".into(), json!({
            "platform": platform, "available": ["browse", "post", "review", "pureFileChecks"], "untrustedCommandChecksEnabled": false,
            "note": "Browsing, posting, review, and pure CSV/JSON/text file checks are available. Untrusted command checks are disabled unless packaged sandbox verification passes — never host shell.",
        }));
    }
    Ok(v)
}
pub(crate) async fn run_taskmarket_action(rt: &CloakRuntime, action: &str, params: Value) -> Result<Value, AppError> {
    let mut c = cloak_core::TaskmarketController::open(rt.data_dir.clone()).map_err(taskmarket_err)?;
    let cfg = rt.door_state.config();
    let profile = cfg.security_profile();
    let tor_port = rt.tor_manager.socks_addr().map(|a| a.port());
    let tor_unix = rt.tor_manager.unix_socks_path().map(|p| p.to_string_lossy().into_owned());
    let runtime_changed = c.config.security_profile != profile
        || c.config.tor_socks_port != tor_port
        || c.config.tor_socks_unix_path != tor_unix;
    c.config.security_profile = profile;
    c.config.tor_socks_port = tor_port;
    c.config.tor_socks_unix_path = tor_unix.clone();
    // Bug 30: persist runtime security_profile & Tor settings so cloak-door MCP sees live posture.
    if runtime_changed {
        let _ = c.save_config();
    }
    match action {
        "snapshot" => taskmarket_snapshot_json(&c),
        "update_config" => {
            let mut p: cloak_core::TaskmarketConfigPatch = tm_parse(params)?;
            p.security_profile = Some(profile);
            p.tor_socks_port = Some(tor_port);
            p.tor_socks_unix_path = Some(tor_unix);
            c.update_config(p).map_err(taskmarket_err)?; taskmarket_snapshot_json(&c)
        }
        "update_grant" => { c.update_grant(tm_parse(params)?).map_err(taskmarket_err)?; taskmarket_snapshot_json(&c) }
        "pin_withdrawal" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { chain_id: u64, address: String }
            let p: P = tm_parse(params)?; tm_val(c.pin_withdrawal(p.chain_id, p.address).map_err(taskmarket_err)?)
        }
        "create_wallet" => tm_val(c.create_dedicated_wallet().map_err(taskmarket_err)?),
        "import_wallet" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { private_key_hex: String }
            let p: P = tm_parse(params)?; tm_val(c.import_dedicated_wallet(p.private_key_hex).map_err(taskmarket_err)?)
        }
        "verify_withdrawal" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { chain_id: u64, server_reported: Option<String>, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?;
            let res = match p.server_reported {
                Some(a) => c.verify_withdrawal(p.chain_id, Some(a.as_str())),
                None => {
                    let adp = c.build_adapter(0).map_err(taskmarket_err)?;
                    c.verify_withdrawal_from_server(p.chain_id, adp.as_ref(), p.caller_auth.as_ref()).await
                }
            };
            Ok(match res { Ok(pinned) => json!({ "verified": true, "pinnedAddress": pinned }), Err(e) => json!({ "verified": false, "reason": e.to_string() }) })
        }
        "browse_tasks" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { #[serde(default)] filter: cloak_core::TaskFilter, caller_auth: Option<cloak_core::CallerAuth> }
            let mut p: P = tm_parse(params)?;
            if p.filter.chain_id.is_none() { p.filter.chain_id = Some(c.config.chain_id); }
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let raw = c.build_adapter(0).map_err(taskmarket_err)?.list_tasks(&p.filter, eff_auth.as_ref()).await.map_err(taskmarket_err)?;
            Ok(json!({ "raw": raw, "tasks": cloak_core::parse_rich_task_list(&raw, Utc::now()) }))
        }
        "get_task" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { task_id: String, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?;
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let raw = c.build_adapter(0).map_err(taskmarket_err)?.get_task(&p.task_id, eff_auth.as_ref()).await.map_err(taskmarket_err)?;
            tm_val(cloak_core::parse_rich_task_detail(&raw, Utc::now()))
        }
        "list_submissions" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { task_id: String, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?; c.list_submissions_and_verify(&p.task_id, p.caller_auth.as_ref()).await.map_err(taskmarket_err)
        }
        "get_submission_manifest" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { task_id: String, submission_id: String, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?; c.inspect_submission_manifest(&p.task_id, &p.submission_id, p.caller_auth.as_ref()).await.map_err(taskmarket_err)
        }
        "wallet_balance" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { chain_id: Option<u64>, wallet_address: Option<String>, rpc_url: Option<String> }
            let p: P = tm_parse(params)?;
            let addr = p.wallet_address.or_else(|| c.config.wallet.wallet_address.clone()).ok_or_else(|| AppError::InvalidInput("walletAddress is required".into()))?;
            tm_val(cloak_core::fetch_wallet_balance_with_unix(
                p.chain_id.unwrap_or(c.config.chain_id),
                &addr,
                c.config.security_profile,
                c.config.tor_socks_port,
                c.config.tor_socks_unix_path.as_deref(),
                c.config.require_tor,
                p.rpc_url.as_deref(),
            ).await.map_err(taskmarket_err)?)
        }
        "create_isolated_workspace" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { task: Option<cloak_core::RichTaskDetail>, raw_task: Option<Value>, task_id: Option<String>, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?;
            let eff_auth = c.resolve_read_auth(p.caller_auth.as_ref());
            let detail = if let Some(t) = p.task { t }
                else if let Some(r) = p.raw_task { cloak_core::parse_rich_task_detail(&r, Utc::now()) }
                else if let Some(tid) = p.task_id { cloak_core::parse_rich_task_detail(&c.build_adapter(0).map_err(taskmarket_err)?.get_task(&tid, eff_auth.as_ref()).await.map_err(taskmarket_err)?, Utc::now()) }
                else { return Err(AppError::InvalidInput("provide task, rawTask, or taskId".into())); };
            tm_val(c.create_isolated_workspace(&detail).map_err(taskmarket_err)?)
        }
        "recommend_model" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { task: Option<cloak_core::RichTaskDetail>, raw_task: Option<Value>, host_ram_gib: Option<u64>, installed_models: Option<Vec<String>> }
            let p: P = tm_parse(params)?;
            let detail = match (p.task, p.raw_task) { (Some(t), _) => t, (None, Some(r)) => cloak_core::parse_rich_task_detail(&r, Utc::now()), _ => return Err(AppError::InvalidInput("provide task or rawTask".into())) };
            let inst = p.installed_models.unwrap_or_else(|| scan_installed_models(&default_models_dir(&rt.data_dir), None).unwrap_or_default().into_iter().filter(|m| m.installed).map(|m| m.spec.id).collect());
            tm_val(cloak_core::recommend_model_for_task(&detail, p.host_ram_gib.or_else(detect_system_memory_gib).unwrap_or(16), &inst))
        }
        "record_outcome" => {
            let entry = c.record_task_outcome(tm_parse(params)?).map_err(taskmarket_err)?;
            Ok(json!({ "entry": entry, "leaderboard": c.model_leaderboard(), "playbookCount": c.playbook.len() }))
        }
        "match_playbook" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { category: String, #[serde(default)] tags: Vec<String>, limit: Option<usize> }
            let p: P = tm_parse(params)?;
            Ok(json!({ "matches": c.match_playbook_examples(&p.category, &p.tags, p.limit.unwrap_or(5)), "leaderboard": c.model_leaderboard() }))
        }
        "export_lora_jsonl" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { output_path: Option<PathBuf> }
            let p: P = tm_parse(params)?;
            let out = p.output_path.unwrap_or_else(|| rt.data_dir.join("taskmarket").join("lora-training.jsonl"));
            Ok(json!({ "outputPath": out, "exportedCount": c.export_lora_training_jsonl(&out).map_err(taskmarket_err)? }))
        }
        "prepare_op" => tm_val(c.prepare_op(tm_parse(params)?).map_err(taskmarket_err)?),
        "approve_op" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { op_id: Uuid, artifact_id: Option<String>, #[serde(default)] biometric_verified: bool }
            let p: P = tm_parse(params)?; tm_val(c.approve_op_with_biometric(p.op_id, p.artifact_id.as_deref(), p.biometric_verified).map_err(taskmarket_err)?)
        }
        "execute_op" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { op_id: Uuid, #[serde(default)] private_key_hex: Option<String>, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?;
            let signer = match p.private_key_hex.filter(|k| !k.trim().is_empty()) {
                Some(raw) => { let key = Zeroizing::new(raw); cloak_core::EvmSecp256k1Signer::from_private_key_hex(key.to_string()).map_err(taskmarket_err)? }
                None => c.load_vault_signer().map_err(taskmarket_err)?.ok_or_else(|| AppError::InvalidInput("No Taskmarket wallet configured in vault; create or import one first.".into()))?,
            };
            let ceiling = c.journal.get(p.op_id).map(|o| o.approved_max_micro_usd).unwrap_or(0);
            let adp = c.build_adapter(ceiling).map_err(taskmarket_err)?;
            tm_val(c.execute_op(p.op_id, adp.as_ref(), &signer, p.caller_auth.as_ref(), &cfg.spend_policy).await.map_err(taskmarket_err)?)
        }
        "retry_op" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { op_id: Uuid, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?;
            let ceiling = c.journal.get(p.op_id).map(|o| o.approved_max_micro_usd).unwrap_or(0);
            let adp = c.build_adapter(ceiling).map_err(taskmarket_err)?;
            let fallback_auth = if p.caller_auth.is_none() { c.load_vault_signer().ok().flatten().and_then(|s| s.caller_auth(&format!("taskmarket:resume:{}", p.op_id)).ok()) } else { None };
            tm_val(c.resume_operation(p.op_id, adp.as_ref(), p.caller_auth.as_ref().or(fallback_auth.as_ref())).await.map_err(taskmarket_err)?)
        }
        "cancel_op" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { op_id: Uuid }
            let p: P = tm_parse(params)?; tm_val(c.cancel_op(p.op_id).map_err(taskmarket_err)?)
        }
        "legal_status" => {
            let adp = c.build_adapter(0).map_err(taskmarket_err)?;
            tm_val(c.get_legal_status(adp.as_ref()).await.map_err(taskmarket_err)?)
        }
        "legal_challenge" => {
            let adp = c.build_adapter(0).map_err(taskmarket_err)?;
            tm_val(c.request_legal_challenge(adp.as_ref()).await.map_err(taskmarket_err)?)
        }
        "legal_accept" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { #[serde(default)] confirmed_by_human: bool }
            let p: P = tm_parse(params)?; let adp = c.build_adapter(0).map_err(taskmarket_err)?;
            tm_val(c.accept_legal_bundle(adp.as_ref(), p.confirmed_by_human).await.map_err(taskmarket_err)?)
        }
        "action_queue" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { limit: Option<u32>, cursor: Option<String>, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?; let adp = c.build_adapter(0).map_err(taskmarket_err)?;
            c.get_action_queue(adp.as_ref(), p.limit.unwrap_or(20), p.cursor.as_deref(), p.caller_auth.as_ref()).await.map_err(taskmarket_err)
        }
        "ack_notifications" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { #[serde(default)] ids: Vec<String> }
            let p: P = tm_parse(params)?; let cleared = c.acknowledge_notifications(&p.ids).map_err(taskmarket_err)?;
            Ok(json!({ "cleared": cleared, "snapshot": taskmarket_snapshot_json(&c)? }))
        }
        "terms_bounds" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { chain_id: Option<u64> }
            let p: P = tm_parse(params)?; let adp = c.build_adapter(0).map_err(taskmarket_err)?;
            adp.terms_bounds(p.chain_id.or(Some(c.config.chain_id))).await.map_err(taskmarket_err)
        }
        "reset_corrupt_spend_ledger" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { #[serde(default)] carry_forward_spent_today_micro_usd: u64 }
            let p: P = tm_parse(params)?;
            c.acknowledge_and_reset_corrupt_spend_ledger(p.carry_forward_spent_today_micro_usd).map_err(taskmarket_err)?;
            taskmarket_snapshot_json(&c)
        }
        "stage_and_check_artifact" => {
            #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct P { task_id: String, source_path: PathBuf, file_name: String, mime_type: String, role: Option<String>, #[serde(default)] checks: Vec<cloak_core::TaskCheckSpec> }
            let p: P = tm_parse(params)?; tm_val(c.stage_artifact(&p.task_id, &p.source_path, &p.file_name, &p.mime_type, p.role.as_deref().unwrap_or("final"), &p.checks).map_err(taskmarket_err)?)
        }
        "poll_events" => {
            #[derive(serde::Deserialize, Default)] #[serde(rename_all = "camelCase")] struct P { #[serde(default)] tracked_task_ids: Vec<String>, caller_auth: Option<cloak_core::CallerAuth> }
            let p: P = tm_parse(params)?; let adp = c.build_adapter(0).map_err(taskmarket_err)?;
            let added = c.poll_events(adp.as_ref(), &p.tracked_task_ids, p.caller_auth.as_ref()).await.map_err(taskmarket_err)?;
            Ok(json!({ "added": added, "snapshot": taskmarket_snapshot_json(&c)? }))
        }
        _ => Err(AppError::InvalidInput(format!("unsupported taskmarket action: {action}"))),
    }
}
tauri_rt_cmd!(taskmarket_action(action: String, params: Value) -> Value, |rt| run_taskmarket_action(rt, &action, params).await);
async fn start_managed_llama_internal(runtime: &Arc<CloakRuntime>, model_id: &str, load_vision_mmproj: bool) -> Result<(cloak_door::ManagedLlamaStatus, String), AppError> {
    runtime.workspace_runs.invalidate();
    runtime.set_model_stop(None);
    let trimmed_id = model_id.trim();
    let models_dir = default_models_dir(&runtime.data_dir);
    let user_ov = runtime.user_model_overrides_internal().overrides.into_iter().find(|o| o.id == trimmed_id);
    let (resolved_id, display_name, weights_path, mmproj_path, lora_path, spec_ctx, est_bytes, drafter_path, drafter_spec_type) =
        if let Ok(spec) = find_curated_model(trimmed_id, None) {
            let inspected = inspect_model_on_disk(&models_dir, spec.clone());
            let wp = match (inspected.installed, inspected.weights_path) {
                (true, Some(p)) => p,
                _ => { runtime.set_model_stop(Some(ModelStopDto::missing(&spec.id, &spec.display_name))); return Err(AppError::Model(format!("Download {} to start it.", spec.display_name))); }
            };
            let adapter = inspected.unfiltered.filter(|_| runtime.door_state.config().unfiltered_local);
            if adapter.as_ref().is_some_and(|a| !a.installed) {
                return Err(AppError::Model(format!("Download the Unfiltered adapter to start {}, or turn Unfiltered off.", spec.display_name)));
            }
            let (verify_dir, verify_spec) = (models_dir.clone(), spec.clone());
            let checked = tokio::task::spawn_blocking(move || {
                cloak_core::models::verify_installed_model(&verify_dir, &verify_spec)
                    .map(|()| adapter.map(|a| verify_adapter(&verify_dir, &a.spec)).transpose())
            }).await?;
            let lora = checked
                .inspect_err(|err| if matches!(err, ModelError::ModifiedModel(_)) { runtime.set_model_stop(Some(ModelStopDto::changed(&spec.id, &spec.display_name))); })
                .and_then(|a| a).map_err(logged("model", AppError::Model))?;
            let drafter = spec.drafters.first().and_then(|d| {
                let dp = cloak_core::models::installed_model_dir(&models_dir, &spec).join(&d.path);
                dp.is_file().then(|| (dp, d.spec_type.clone()))
            });
            let (dp, dst) = drafter.map_or((None, None), |(p, t)| (Some(p), t));
            let est = (spec.memory_gib.max(1.0) * 1_073_741_824.0) as u64;
            (spec.id, spec.display_name, wp, inspected.mmproj_path, lora, spec.context_tokens, est, dp, dst)
        } else if let Some(ov) = user_ov.as_ref() && let Some(custom_path) = ov.gguf_path.clone() {
            if !custom_path.is_file() {
                return Err(AppError::Model(format!("Custom model file not found at {}.", custom_path.display())));
            }
            let file_bytes = fs::metadata(&custom_path).map(|m| m.len()).unwrap_or(2 << 30);
            let name = ov.display_name.clone().unwrap_or_else(|| ov.id.clone());
            (ov.id.clone(), name, custom_path, None, None, ov.ctx_size.unwrap_or(8_192), file_bytes.max(1 << 30), None, None)
        } else {
            return Err(AppError::Model(format!("Unknown local model '{trimmed_id}'.")));
        };
    let worker = pins::checked(pins::WORKER, locate_llama_server()).await.map_err(|(r, d)| { session_log::note("model", d); AppError::Model(r.to_string()) })?;
    let effective_worker = maybe_wrap_llama_with_bwrap(&worker, &models_dir);
    let mut cfg = ManagedLlamaConfig::new(&resolved_id, &display_name, weights_path.clone());
    cfg.binary_override = Some(effective_worker);
    // Load vision projector (`mmproj`) strictly on-demand when a turn carries image attachments
    // rather than permanently pinning hundreds of MB in RAM/VRAM during text-only chats.
    cfg.mmproj_path = if load_vision_mmproj { mmproj_path } else { None };
    cfg.lora_path = lora_path;
    let ram_gib = detect_system_memory_gib().unwrap_or(16);
    cfg.parallel_slots = if ram_gib >= 24 { 4 } else if ram_gib >= 16 { 2 } else { 1 };
    cfg.kv_unified = true;
    cfg.fit_target_mib = Some(if ram_gib >= 24 { 2048 } else { 1024 });
    let kv_type = user_ov.as_ref().and_then(|o| o.cache_type_k.clone()).unwrap_or_else(|| "q8_0".into());
    cfg.kv_cache_type = Some(kv_type.clone());
    let budget_bytes = runtime.memory_governor.snapshot().memory_budget_bytes
        .unwrap_or_else(|| ram_gib.saturating_mul(1_073_741_824) * 7 / 10);
    let gguf_meta = parse_gguf_header_path(&weights_path).ok();
    let max_ctx = if ram_gib <= 16 { 8_192 } else { 32_768 };
    cfg.ctx_size = if let Some(ov_ctx) = user_ov.as_ref().and_then(|o| o.ctx_size) {
        ov_ctx.clamp(512, 131_072)
    } else if let Some(meta) = gguf_meta.as_ref() {
        let free_for_kv = budget_bytes.saturating_sub(est_bytes).max(512 << 20);
        autofit_context_tokens(meta, free_for_kv, &kv_type, cfg.parallel_slots).min(max_ctx)
    } else { spec_ctx.clamp(4_096, max_ctx) };
    if let Some(meta) = gguf_meta.as_ref() {
        cfg.tensor_override = moe_offload_override_arg(
            meta, budget_bytes, est_bytes, user_ov.as_ref().and_then(|o| o.moe_resident_ratio),
        );
    }
    if let Some(draft) = user_ov.as_ref().and_then(|o| o.spec_draft_model.clone()).filter(|p| p.is_file()) {
        cfg.draft_model_path = Some(draft);
        cfg.draft_max = Some(8);
    } else if let Some(dp) = drafter_path {
        cfg.draft_model_path = Some(dp);
        cfg.draft_max = Some(8);
        cfg.spec_type = drafter_spec_type;
    }
    cfg.sleep_idle = runtime.door_state.config().free_memory.after();
    let plan = runtime.memory_governor.acquire_heavy(cloak_core::HeavyModelKind::LocalChat, &resolved_id, est_bytes, Instant::now());
    let evict_rewriter = plan.evict_previous == Some(cloak_core::HeavyModelKind::Rewriter)
        || plan.evict_models.iter().any(|(k, _)| *k == cloak_core::HeavyModelKind::Rewriter);
    if evict_rewriter { runtime.rewording.stop(); }
    let has_mmproj = cfg.mmproj_path.is_some();
    if has_mmproj {
        runtime.memory_governor.acquire_auxiliary(cloak_core::AuxiliaryRuntimeKind::VisionProjector, 512 << 20, Instant::now());
    }
    let status = runtime.managed_llama.start(cfg).await.map_err(|e| {
        runtime.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat));
        if has_mmproj { runtime.memory_governor.release_auxiliary(cloak_core::AuxiliaryRuntimeKind::VisionProjector, Instant::now()); }
        session_log::note("model", format!("could not start {display_name}: {e:?}"));
        AppError::Model(e.to_string())
    })?;
    runtime.memory_governor.release_heavy(cloak_core::HeavyModelKind::LocalChat, Instant::now());
    if has_mmproj { runtime.memory_governor.release_auxiliary(cloak_core::AuxiliaryRuntimeKind::VisionProjector, Instant::now()); }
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
    runtime.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat));
    session_log::note("model", "stopped");
    runtime.point_local_upstream()?;
    Ok(runtime.managed_llama_status_dto(status))
}
blocking_rt_cmd!(get_phase3_runtime_status() -> Phase3RuntimeStatusDto, |rt| Ok(rt.phase3_runtime_status()));
tauri_async_cmd!(start_tor_daemon(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::Tor, true).await);
tauri_async_cmd!(stop_tor_daemon(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::Tor, false).await);
tauri_async_cmd!(start_zkapi_vm(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::SealedVm, true).await);
tauri_async_cmd!(stop_zkapi_vm(control: State<'_, Arc<Control>>) -> Result<Phase3RuntimeStatusDto, AppError> => control.press(Part::SealedVm, false).await);
async fn run_tor(app: &AppHandle, runtime: &Arc<CloakRuntime>, start: bool) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(runtime);
    let status = tokio::task::spawn_blocking(move || if start { rt.start_tor_daemon_internal() } else { Ok(rt.stop_tor_daemon_internal()) }).await?;
    match (&status, start) {
        (Ok(_), true) => session_log::note("tor", "started"),
        (Ok(_), false) => session_log::note("tor", "stopped"),
        (Err(e), _) => session_log::note("tor", format!("could not start: {e}")),
    }
    emit_snapshot(app, runtime);
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    status
}
async fn run_vm(app: &AppHandle, runtime: &Arc<CloakRuntime>, start: bool) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(runtime);
    let status = tokio::task::spawn_blocking(move || {
        if start { return rt.start_zkapi_vm_internal(); }
        let s = rt.stop_zkapi_vm_internal();
        if s.vm_state == "stopped" || s.vm_stop.is_some() { Ok(s) } else { Err(AppError::Runtime(s.vm_summary)) }
    }).await?;
    match (&status, start) {
        (Ok(_), true) => session_log::note("vm", "started the Sealed VM"),
        (Ok(_), false) => session_log::note("vm", "stopped the Sealed VM"),
        (Err(e), true) => session_log::note("vm", format!("could not start the Sealed VM: {e}")),
        (Err(_), false) => session_log::note("vm", "could not stop the Sealed VM"),
    }
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    status
}
fn present_tripwire_hud(app: &AppHandle, runtime: &CloakRuntime, prompt: TripwirePromptEvent) -> Result<(), AppError> {
    *lock_state(&runtime.active_tripwire)? = Some(prompt.clone());
    let (window, created) = ensure_tripwire_window(app).ok_or(AppError::Window)?;
    position_hud_window(&window, 170.0);
    configure_tripwire_non_activating(&window);
    emit_with_retry(app, Some("tripwire"), EVENT_TRIPWIRE_PROMPT, prompt.clone(), created, 300);
    window.show()?;
    #[cfg(target_os = "linux")]
    if is_wayland_session() { notify_linux_tripwire(&prompt); }
    Ok(())
}
tauri_async_cmd!(toggle_quick_bar(app: AppHandle) -> Result<(), AppError> => toggle_quickbar_window(&app));
tauri_async_cmd!(toggle_command_wheel(app: AppHandle) -> Result<(), AppError> => toggle_command_wheel_window(&app, false));
tauri_async_cmd!(open_chat_with_draft(app: AppHandle, text: String) -> Result<(), AppError> => {
    let created = show_main_window(&app);
    emit_with_retry(&app, Some("main"), EVENT_CHAT_COMPOSE, text, created, 350);
    Ok(())
});
tauri_async_cmd!(open_main_window(app: AppHandle, screen: String) -> Result<(), AppError> => match screen.as_str() {
    "chat" | "local" | "local-models" | "library" | "websites" | "voice" | "inbox" | "profile" | "projects" | "offline"
    | "cloud" | "zkapi" | "apps" | "activity" | "permissions" | "privateFunds" | "local-work" | "darkbloom" | "taskmarket"
    | "general" | "settings" | "status" | "advanced" | "feedback" | "trust-proofs" | "tour" | "updates" => { open_screen(&app, &screen); Ok(()) }
    other => Err(AppError::InvalidInput(format!("No screen named {other}."))),
});
tauri_async_cmd!(open_new_chat(app: AppHandle, route: DoorRoute) -> Result<(), AppError> => {
    show_main_window(&app);
    Ok(app.emit_to("main", EVENT_CHAT_NEW, route)?)
});
#[tauri::command]
async fn preview_tripwire_hud(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    present_tripwire_hud(&app, &runtime, TripwirePromptEvent {
        id: Uuid::new_v4().to_string(), app_name: "Claude Code".to_string(), destination: "Direct Venice".to_string(),
        secret_kinds: vec!["OpenAI API Key".to_string(), "Env Secret".to_string()],
        can_reroute_local: true, timeout_seconds: 8,
    })
}
fn take_matching_tripwire(slot: &Mutex<Option<TripwirePromptEvent>>, prompt_id: &str) -> Result<(Option<TripwirePromptEvent>, bool), AppError> {
    let mut g = lock_state(slot)?;
    if g.as_ref().is_some_and(|p| prompt_id.is_empty() || p.id == prompt_id) { Ok((g.take(), false)) } else { Ok((None, g.is_some())) }
}
tauri_emit_cmd!(resolve_tripwire_decision(prompt_id: String, decision: TripwireDecision) -> (), |app, rt| {
    let (active, has_newer) = take_matching_tripwire(&rt.active_tripwire, &prompt_id)?;
    if let Some(prompt) = active {
        let secrets = if prompt.secret_kinds.len() == 1 { "1 secret".to_string() } else { format!("{} secrets", prompt.secret_kinds.len()) };
        let (status, route, summary) = match decision {
            TripwireDecision::Block => ("blocked", DoorRoute::Venice, format!("Blocked {secrets} from {} before sending", prompt.app_name)),
            TripwireDecision::ScrubAndSend => ("scrubbed", DoorRoute::Venice, format!("Scrubbed {secrets} and forwarded {} safely", prompt.app_name)),
            TripwireDecision::RerouteLocal => ("allowed", DoorRoute::Local, format!("Rerouted {} to this PC", prompt.app_name)),
        };
        let model = if route == DoorRoute::Local { rt.door_state.config().default_model } else { "qwen3-235b-a22b".to_string() };
        rt.record_ui_activity(ActivityEntryDto {
            id: Uuid::new_v4().to_string(), timestamp: Utc::now().to_rfc3339(), app_name: prompt.app_name,
            route, model, status: status.to_string(), secrets_blocked: prompt.secret_kinds.len() as u32,
            entities_masked: 0, secret_kinds: prompt.secret_kinds, cost_micro_usd: 0, summary,
            destination_host: route.destination_host().to_string(), privacy_mode: "Secret alert".to_string(),
            signature_status: None, redacted_wire_preview: "Your choice was recorded. Secrets are never saved.".to_string(),
        });
    }
    if !has_newer && let Some(win) = app.get_webview_window("tripwire") {
        let _ = win.hide();
        schedule_window_hibernation(&app, "tripwire");
    }
    Ok(())
});
#[tauri::command]
async fn prepare_for_update(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<(), AppError> {
    app.state::<websites::ActiveImport>().cancel_all();
    if let Some(w) = app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() { w.stop_session().await; }
    runtime.invalidate_sender_client().await;
    let rt = Arc::clone(&runtime);
    let _ = tokio::task::spawn_blocking(move || rt.shutdown_subprocesses()).await;
    Ok(())
}
// Linux Desktop Helpers (Wayland/NVIDIA WebKitGTK guard, Autostart, Quick Bar IPC)
pub fn should_disable_webkit_dmabuf(has_nvidia: bool, is_wayland: bool, existing_env: Option<&str>) -> bool {
    has_nvidia && is_wayland && existing_env.is_none_or(|v| v.trim().is_empty())
}
pub fn detect_wayland_from_env(session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    session_type.is_some_and(|s| s.trim().eq_ignore_ascii_case("wayland")) || wayland_display.is_some_and(|d| !d.trim().is_empty())
}
pub fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    { detect_wayland_from_env(std::env::var("XDG_SESSION_TYPE").ok().as_deref(), std::env::var("WAYLAND_DISPLAY").ok().as_deref()) }
    #[cfg(not(target_os = "linux"))]
    { false }
}
#[cfg(target_os = "linux")]
pub fn configure_linux_graphics_env() {
    if should_disable_webkit_dmabuf(Path::new("/dev/nvidiactl").exists(), is_wayland_session(), std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok().as_deref()) {
        // SAFETY: Called once in single-threaded `main()` before GTK/WebKit or Tokio start.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1"); }
    }
}
fn shortcut_refusal_message(text: &str, saved: Option<&str>, kept_active: bool) -> String {
    if is_wayland_session() {
        return format!("Wayland didn't accept global shortcut {text}. Bind `cloak quickbar` in your desktop shortcut settings instead.");
    }
    let os = match PlatformKind::current() { PlatformKind::Windows => "Windows", PlatformKind::Macos => "macOS", PlatformKind::Linux => "Linux" };
    match (saved, kept_active) {
        (Some(kept), true) => format!("{os} didn't accept {text}. {kept} is still the shortcut."),
        (Some(kept), false) if kept != text => format!("{os} didn't accept {text} or {kept}. Choose another."),
        _ => format!("{os} didn't accept {text}. Choose another."),
    }
}
pub fn linux_autostart_desktop_path(xdg_config_home: Option<&Path>, home: &Path) -> PathBuf {
    xdg_config_home.filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config")).join("autostart").join("sh.regents.cloak.desktop")
}
pub fn render_linux_autostart_desktop_entry(exec_path: &Path) -> String {
    let escaped = exec_path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Regents Cloak\n\
         Comment=Private local and cloud AI firewall\nExec=\"{escaped}\" {bg}\n\
         Icon=sh.regents.cloak\nTerminal=false\nCategories=Development;Security;Utility;\n\
         X-GNOME-Autostart-enabled=true\nStartupNotify=false\n",
        bg = login_item::BACKGROUND_FLAG,
    )
}
pub fn set_linux_autostart_in(xdg_config_home: Option<&Path>, home: &Path, exec_path: &Path, enabled: bool) -> Result<bool, AppError> {
    let path = linux_autostart_desktop_path(xdg_config_home, home);
    if enabled {
        storage::write_owner_only_atomically(&path, render_linux_autostart_desktop_entry(exec_path).as_bytes())
            .map_err(|e| AppError::Runtime(format!("Failed writing autostart entry: {e}")))?;
        Ok(true)
    } else {
        if path.exists() { fs::remove_file(&path).map_err(|e| AppError::Runtime(format!("Failed removing autostart entry: {e}")))?; }
        Ok(false)
    }
}
#[cfg(target_os = "linux")]
fn notify_linux_tripwire(prompt: &TripwirePromptEvent) {
    let summary = format!("Cloak Secret Tripwire — {}", prompt.app_name);
    let kinds = if prompt.secret_kinds.is_empty() { "Sensitive credential".to_string() } else { prompt.secret_kinds.join(", ") };
    let body = format!("Paused outbound request to {} ({kinds}). Open Cloak to block, scrub, or reroute locally.", prompt.destination);
    if let Ok(mut child) = std::process::Command::new("notify-send")
        .args(["--app-name=Regents Cloak", "--urgency=critical", "--icon=security-high", &summary, &body])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
    {
        std::thread::spawn(move || { let _ = child.wait(); });
    }
}
#[cfg(unix)]
const QUICKBAR_MAX_LINE_BYTES: usize = 4096;
#[cfg(unix)]
const QUICKBAR_IO_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
fn verify_unix_peer_same_uid(stream: &std::os::unix::net::UnixStream) -> bool {
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "linux")]
    unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &raw mut len) == 0
            && cred.uid == libc::geteuid()
    }
    #[cfg(target_os = "macos")]
    unsafe {
        let (mut euid, mut egid): (libc::uid_t, libc::gid_t) = (0, 0);
        libc::getpeereid(fd, &raw mut euid, &raw mut egid) == 0 && euid == libc::geteuid()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    { let _ = fd; false }
}
#[cfg(unix)]
fn read_quickbar_command(stream: &mut std::os::unix::net::UnixStream) -> Option<String> {
    use std::io::{BufRead, BufReader, Read};
    if !verify_unix_peer_same_uid(stream) { return None; }
    let _ = stream.set_read_timeout(Some(QUICKBAR_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(QUICKBAR_IO_TIMEOUT));
    let mut buf = Vec::new();
    let reader = BufReader::new(stream);
    reader.take((QUICKBAR_MAX_LINE_BYTES + 1) as u64).read_until(b'\n', &mut buf).ok()?;
    if buf.len() > QUICKBAR_MAX_LINE_BYTES { return None; }
    String::from_utf8(buf).ok().map(|s| s.trim().to_string())
}
#[cfg(unix)]
fn bind_owner_only_unix_socket(sock_path: &Path) -> std::io::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::net::{UnixListener, UnixStream};
    if sock_path.exists() {
        if UnixStream::connect(sock_path).is_ok() {
            return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "quickbar socket already active"));
        }
        let _ = fs::remove_file(sock_path);
    }
    let tmp_path = sock_path.with_extension(format!("sock.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp_path);
    let listener = UnixListener::bind(&tmp_path)?;
    storage::set_owner_only_file_permissions(&tmp_path)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string()))?;
    fs::rename(&tmp_path, sock_path)?;
    Ok(listener)
}
#[cfg(unix)]
fn spawn_quickbar_unix_listener(app: AppHandle) {
    use std::io::Write;
    std::thread::spawn(move || {
        let rt_dir = storage::default_runtime_dir();
        if storage::make_owner_only_dir(&rt_dir).is_err() { return; }
        let sock_path = rt_dir.join("quickbar.sock");
        let Ok(listener) = bind_owner_only_unix_socket(&sock_path) else { return; };
        for mut stream in listener.incoming().flatten() {
            if let Some(cmd) = read_quickbar_command(&mut stream) {
                match cmd.as_str() {
                    "toggle-wheel" => { let _ = toggle_command_wheel_window(&app, false); }
                    "toggle-quickbar" | "" => { let _ = toggle_quickbar_window(&app); }
                    _ => {}
                }
                let _ = stream.write_all(b"ok\n");
                let _ = stream.flush();
            }
        }
    });
}
// Window, Tray & Platform Helpers (Lazy WebView Creation + 30s Hibernation)
#[derive(Default)]
struct WindowHibernator(Mutex<HashMap<String, u64>>);
impl WindowHibernator {
    fn bump(&self, label: &str) -> u64 {
        self.0.lock().map(|mut m| { let e = m.entry(label.to_string()).or_insert(0); *e = e.wrapping_add(1); *e }).unwrap_or(0)
    }
    fn matches(&self, label: &str, token: u64) -> bool {
        self.0.lock().ok().and_then(|m| m.get(label).copied()).is_some_and(|c| c == token)
    }
}
fn cancel_window_hibernation(app: &AppHandle, label: &str) {
    if let Some(hib) = app.try_state::<WindowHibernator>() { hib.bump(label); }
}
pub(crate) fn schedule_window_hibernation(app: &AppHandle, label: &'static str) {
    let Some(hib) = app.try_state::<WindowHibernator>() else { return; };
    let (token, app_handle) = (hib.bump(label), app.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(cloak_core::DEFAULT_WEBVIEW_HIBERNATE_DELAY).await;
        if app_handle.try_state::<WindowHibernator>().is_some_and(|h| h.matches(label, token))
            && let Some(win) = app_handle.get_webview_window(label) && !win.is_visible().unwrap_or(false)
        { let _ = win.destroy(); }
    });
}
fn ensure_main_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "main");
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_min_size(Some(tauri::LogicalSize::new(860.0, 540.0)));
        return Some((win, false));
    }
    let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Regents Cloak").inner_size(1280.0, 720.0).min_inner_size(860.0, 540.0)
        .resizable(true).center().decorations(true).visible(false).build().ok()?;
    apply_windows_mica(&win);
    Some((win, true))
}
pub(crate) fn emit_with_retry<T: serde::Serialize + Clone + Send + 'static>(
    app: &AppHandle, target: Option<&'static str>, event: &'static str, payload: T, created: bool, delay_ms: u64,
) {
    let send = move |a: &AppHandle, p: &T| match target { Some(t) => { let _ = a.emit_to(t, event, p); } None => { let _ = a.emit(event, p); } };
    send(app, &payload);
    if created {
        let a = app.clone();
        tauri::async_runtime::spawn(async move { tokio::time::sleep(Duration::from_millis(delay_ms)).await; send(&a, &payload); });
    }
}
fn ensure_utility_window(
    app: &AppHandle, label: &str, title: &str, (width, height): (f64, f64), center: bool, non_activating: bool, transparent: bool,
) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, label);
    if let Some(win) = app.get_webview_window(label) { return Some((win, false)); }
    #[allow(unused_mut)]
    let mut b = WebviewWindowBuilder::new(app, label, WebviewUrl::App(format!("index.html?window={label}").into()))
        .title(title).inner_size(width, height).resizable(false).decorations(false).always_on_top(true).visible(false).skip_taskbar(true);
    if center { b = b.center(); }
    if non_activating { b = b.focused(false); }
    if transparent {
        b = b.shadow(false);
        #[cfg(not(target_os = "macos"))]
        { b = b.transparent(true); }
    }
    let win = b.build().ok()?;
    if non_activating { configure_tripwire_non_activating(&win); }
    Some((win, true))
}
fn ensure_quickbar_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> { ensure_utility_window(app, "quickbar", "Cloak Quick Bar", (640.0, 420.0), true, false, false) }
fn ensure_traypanel_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> { ensure_utility_window(app, "traypanel", "Cloak", (360.0, 560.0), false, false, false) }
fn ensure_tripwire_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> { ensure_utility_window(app, "tripwire", "Cloak Secret Tripwire", (440.0, 170.0), false, true, false) }
pub(crate) fn ensure_permission_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> { ensure_utility_window(app, "permission", "Cloak Permission Request", (440.0, 290.0), false, true, false) }
fn ensure_commandwheel_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> { ensure_utility_window(app, "commandwheel", "Cloak Command Wheel", (464.0, 464.0), true, false, true) }
#[derive(Default)]
struct CommandWheelOpenedAt(Mutex<Option<Instant>>);
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandWheelOpenedPayload { hold_mode: bool }
fn command_wheel_shortcut() -> Option<Shortcut> { COMMAND_WHEEL_SHORTCUT.parse::<Shortcut>().ok() }
#[allow(clippy::too_many_arguments)]
fn clamped_wheel_origin(cursor_x: f64, cursor_y: f64, width: i32, height: i32, work_x: i32, work_y: i32, work_w: i32, work_h: i32, margin: i32) -> (i32, i32) {
    let (left, top) = (work_x + margin, work_y + margin);
    let (right, bottom) = ((work_x + work_w - width - margin).max(left), (work_y + work_h - height - margin).max(top));
    ((cursor_x.round() as i32 - width / 2).clamp(left, right), (cursor_y.round() as i32 - height / 2).clamp(top, bottom))
}
fn toggle_command_wheel_window(app: &AppHandle, hold_mode: bool) -> Result<(), AppError> {
    if let Some(win) = app.get_webview_window("commandwheel") && win.is_visible().unwrap_or(false) {
        win.hide()?;
        let _ = app.emit_to("commandwheel", EVENT_COMMAND_WHEEL_HIDDEN, ());
        schedule_window_hibernation(app, "commandwheel");
        return Ok(());
    }
    let (win, created) = ensure_commandwheel_window(app).ok_or(AppError::Window)?;
    let positioned = if let (Ok(cursor), Ok(size), Ok(scale)) = (app.cursor_position(), win.outer_size(), win.scale_factor())
        && let Ok(Some(monitor)) = win.monitor_from_point(cursor.x, cursor.y)
    {
        let phys = size.to_logical::<f64>(scale).to_physical::<i32>(monitor.scale_factor());
        let (work, margin) = (monitor.work_area(), (12.0 * monitor.scale_factor()).round() as i32);
        let (x, y) = clamped_wheel_origin(cursor.x, cursor.y, phys.width, phys.height, work.position.x, work.position.y, work.size.width as i32, work.size.height as i32, margin);
        win.set_position(PhysicalPosition::new(x, y)).is_ok()
    } else { false };
    if !positioned { let _ = win.center(); }
    if let Ok(mut opened) = app.state::<CommandWheelOpenedAt>().0.lock() { *opened = Some(Instant::now()); }
    win.show()?;
    let _ = win.set_focus();
    emit_with_retry(app, Some("commandwheel"), EVENT_COMMAND_WHEEL_OPENED, CommandWheelOpenedPayload { hold_mode }, created, 250);
    Ok(())
}
/// Applies an OS memory-pressure signal to the local runtime: evicts idle auxiliary/heavy
/// models via `MemoryGovernor`, reclaims idle Sealed VM RAM, and destroys hidden WebViews.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
fn apply_memory_pressure(app: Option<&AppHandle>, rt: &CloakRuntime, level: cloak_core::MemoryPressureLevel) {
    if level == cloak_core::MemoryPressureLevel::Normal { return; }
    let (evicted_heavy, _evicted_aux) = rt.memory_governor.handle_memory_pressure_all(level);
    rt.rewording.stop();
    rt.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::Rewriter));
    let _ = rt.supertonic_voice.unload_if_idle(Duration::ZERO);
    let _ = rt.neural_pii.unload_if_idle(Duration::ZERO);
    if level == cloak_core::MemoryPressureLevel::Critical || evicted_heavy.contains(&cloak_core::HeavyModelKind::LocalChat)
    { let _ = rt.managed_llama.stop(); rt.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat)); }
    if rt.hyperv_supervisor.reclaim_idle_memory().is_ok() { rt.vm_memory_reclaimed.store(true, Ordering::SeqCst); }
    #[cfg(target_os = "linux")]
    {
        let fc_sock = storage::default_runtime_dir().join("firecracker.sock");
        if fc_sock.exists() && cloak_core::send_firecracker_balloon_patch(&fc_sock, cloak_core::FIRECRACKER_IDLE_RECLAIM_MIB).is_ok() {
            rt.vm_memory_reclaimed.store(true, Ordering::SeqCst);
        }
    }
    if let Some(app) = app {
        for label in ["quickbar", "traypanel", "commandwheel", "tripwire", "permission"] {
            if let Some(win) = app.get_webview_window(label) && !win.is_visible().unwrap_or(false) { let _ = win.destroy(); }
        }
    }
    session_log::note("memory", format!("reclaimed idle runtimes on {level:?} OS memory pressure"));
}
fn spawn_os_memory_pressure_monitor(app: AppHandle, rt: Arc<CloakRuntime>) {
    #[cfg(target_os = "windows")]
    {
        std::thread::Builder::new().name("cloak-win-mem-pressure".into()).spawn(move || {
            use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
            use windows_sys::Win32::System::Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification, QueryMemoryResourceNotification};
            use windows_sys::Win32::System::Threading::WaitForSingleObject;
            // SAFETY: Standard Win32 low-memory kernel notification object closed before exit.
            let handle = unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) };
            if handle.is_null() { return; }
            let mut last_reclaim: Option<Instant> = None;
            loop {
                let signaled = unsafe { WaitForSingleObject(handle, 5_000) == WAIT_OBJECT_0 };
                let mut low: i32 = 0;
                let still_low = signaled || unsafe { QueryMemoryResourceNotification(handle, &mut low) != 0 && low != 0 };
                if still_low && last_reclaim.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)) {
                    apply_memory_pressure(Some(&app), &rt, cloak_core::MemoryPressureLevel::Critical);
                    last_reclaim = Some(Instant::now());
                }
                if signaled { std::thread::sleep(Duration::from_secs(5)); }
            }
            #[allow(unreachable_code)]
            unsafe { CloseHandle(handle); }
        }).ok();
    }
    #[cfg(target_os = "linux")]
    {
        tauri::async_runtime::spawn(async move {
            let mut prev_cgroup: Option<String> = None;
            let mut last_reclaim: Option<Instant> = None;
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let level = cloak_core::probe_linux_memory_pressure(&mut prev_cgroup);
                if level != cloak_core::MemoryPressureLevel::Normal
                    && last_reclaim.is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
                { apply_memory_pressure(Some(&app), &rt, level); last_reclaim = Some(Instant::now()); }
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    { let _ = (app, rt); }
}
fn show_main_window(app: &AppHandle) -> bool {
    if let Some((win, created)) = ensure_main_window(app) {
        let _ = win.unminimize(); let _ = win.show(); let _ = win.set_focus();
        return created;
    }
    false
}
fn open_screen(app: &AppHandle, screen: &str) {
    let created = show_main_window(app);
    emit_with_retry(app, Some("main"), EVENT_OPEN_SCREEN, screen.to_string(), created, 350);
}
fn hide_and_hibernate(app: &AppHandle, win: &WebviewWindow, label: &'static str, event: Option<&'static str>) {
    let _ = win.hide();
    if let Some(ev) = event { let _ = app.emit_to(label, ev, ()); }
    schedule_window_hibernation(app, label);
}
fn toggle_quickbar_window(app: &AppHandle) -> Result<(), AppError> {
    let (win, _) = ensure_quickbar_window(app).ok_or(AppError::Window)?;
    if win.is_visible().unwrap_or(false) { hide_and_hibernate(app, &win, "quickbar", Some(EVENT_QUICKBAR_HIDDEN)); }
    else { let _ = win.center(); win.show()?; let _ = win.set_focus(); }
    Ok(())
}
#[derive(Default)]
struct TrayPanelHidden(Mutex<Option<Instant>>);
fn toggle_tray_panel(app: &AppHandle, pointer: PhysicalPosition<f64>) {
    if app.state::<TrayPanelHidden>().0.lock().is_ok_and(|h| matches!(*h, Some(at) if at.elapsed() < TRAY_PANEL_REOPEN_DELAY)) {
        if let Some(p) = app.get_webview_window("traypanel") { hide_and_hibernate(app, &p, "traypanel", None); }
        return;
    }
    let Some((panel, _)) = ensure_traypanel_window(app) else { return; };
    if panel.is_visible().unwrap_or(false) { hide_and_hibernate(app, &panel, "traypanel", None); return; }
    if let (Ok(Some(monitor)), Ok(size), Ok(scale)) = (panel.monitor_from_point(pointer.x, pointer.y), panel.outer_size(), panel.scale_factor()) {
        let size = size.to_logical::<f64>(scale).to_physical::<i32>(monitor.scale_factor());
        let (work, margin) = (monitor.work_area(), (12.0 * monitor.scale_factor()) as i32);
        let (left, top) = (work.position.x + margin, work.position.y + margin);
        let (right, bottom) = (work.position.x + work.size.width as i32 - size.width - margin, work.position.y + work.size.height as i32 - size.height - margin);
        let _ = panel.set_position(PhysicalPosition::new((pointer.x as i32 - size.width / 2).clamp(left, right.max(left)), (pointer.y as i32 - size.height - margin).clamp(top, bottom.max(top))));
    }
    let _ = panel.show(); let _ = panel.set_focus();
}
#[cfg(target_os = "linux")]
fn toggle_tray_panel_centered(app: &AppHandle) {
    let Some((panel, _)) = ensure_traypanel_window(app) else { return; };
    if panel.is_visible().unwrap_or(false) { hide_and_hibernate(app, &panel, "traypanel", None); return; }
    let _ = panel.center(); let _ = panel.show(); let _ = panel.set_focus();
}
pub(crate) fn position_hud_window(window: &WebviewWindow, _height: f64) {
    if let Ok(Some(monitor)) = window.current_monitor() {
        let (work, scale) = (monitor.work_area(), monitor.scale_factor().max(1.0));
        let (hud_w, margin) = ((440.0 * scale).round() as i32, (16.0 * scale).round() as i32);
        let x = (work.position.x + work.size.width as i32 - hud_w - margin).max(work.position.x);
        #[cfg(target_os = "windows")]
        let y = (work.position.y + work.size.height as i32 - (_height * scale).round() as i32 - margin).max(work.position.y);
        #[cfg(not(target_os = "windows"))]
        let y = work.position.y + margin;
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
}
#[cfg(target_os = "windows")]
fn apply_windows_mica(window: &WebviewWindow) {
    use tauri::window::{Effect, EffectsBuilder};
    let _ = window.set_effects(EffectsBuilder::new().effect(Effect::Mica).build());
}
#[cfg(not(target_os = "windows"))]
fn apply_windows_mica(_window: &WebviewWindow) {}
#[cfg(target_os = "windows")]
fn configure_tripwire_non_activating(window: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST};
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: hwnd is a valid Win32 window handle owned by this Tauri WebviewWindow.
        unsafe {
            let ex = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) as isize);
        }
    }
}
#[cfg(not(target_os = "windows"))]
fn configure_tripwire_non_activating(_window: &WebviewWindow) {}
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum PinnedAppCloud {
    ChooseProvider { providers: Vec<cloak_core::DoorRoute> },
    Switch { enabled: bool, can_switch: bool, detail: String },
}
fn pinned_app_cloud(policy: &ConnectedAppPolicy, cfg: &CloakConfig, smart_plan: &[DoorRoute]) -> PinnedAppCloud {
    let (profile, primary) = (cfg.security_profile(), policy.route.unwrap_or(cfg.default_route));
    if cfg.door_paused || policy.is_paused {
        return PinnedAppCloud::Switch { enabled: false, can_switch: false, detail: "Paused".to_string() };
    }
    if !profile.allows_any_cloud() {
        return PinnedAppCloud::Switch { enabled: false, can_switch: false, detail: "Cloud blocked in Settings".to_string() };
    }
    let failover = if cfg.smart_auto_failover && primary.is_cloud() { smart_plan } else { &[] };
    let mut candidates = vec![primary];
    for &r in policy.allowed_alternatives.iter().chain(failover) { if !candidates.contains(&r) { candidates.push(r); } }
    if let Some(resolved) = candidates.into_iter().find(|r| r.is_cloud() && profile.allows_route(*r)) {
        if policy.local_only { PinnedAppCloud::Switch { enabled: false, can_switch: true, detail: "On this PC only".to_string() } }
        else if resolved == primary { PinnedAppCloud::Switch { enabled: true, can_switch: true, detail: resolved.provider_name().to_string() } }
        else { PinnedAppCloud::Switch { enabled: true, can_switch: true, detail: format!("{} instead", resolved.provider_name()) } }
    } else {
        PinnedAppCloud::ChooseProvider { providers: DoorRoute::ALL.into_iter().filter(|r| r.is_cloud() && profile.allows_route(*r)).collect() }
    }
}
#[derive(PartialEq)]
struct TrayContents {
    pinned: Vec<PinnedApp>, status: String, door_paused: bool, allows_cloud: bool,
    tor_on: bool, quick_bar_shortcut: Option<String>, update_available: bool,
}
#[derive(PartialEq, serde::Serialize)]
struct PinnedApp { id: Uuid, name: String, cloud: PinnedAppCloud }
struct TrayShown(Mutex<TrayContents>);
fn pinned_apps(runtime: &CloakRuntime) -> Vec<PinnedApp> {
    let cfg = runtime.door_state.config();
    let smart_plan = runtime.door_state.smart_private_plan(cfg.smart_private_preset, |_| true);
    runtime.door_state.list_apps().into_iter().filter(|a| a.policy.pinned_to_menu_bar)
        .map(|a| PinnedApp { cloud: pinned_app_cloud(&a.policy, &cfg, &smart_plan), id: a.id, name: a.name }).collect()
}
fn tray_contents(runtime: &CloakRuntime, snapshot: &AppStateSnapshot) -> TrayContents {
    let cfg = runtime.door_state.config();
    TrayContents {
        pinned: pinned_apps(runtime),
        status: format!("Firewall: {} · {}", snapshot.firewall_level.title(), snapshot.security_profile.short_title()),
        door_paused: snapshot.door_paused, quick_bar_shortcut: snapshot.quick_bar_shortcut.clone(),
        update_available: snapshot.update_available.is_some(), allows_cloud: cfg.security_profile().allows_any_cloud(),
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
                PinnedAppCloud::ChooseProvider { providers: routes } => {
                    let sub = Submenu::new(manager, format!("{} · Choose provider…", app.name), true)?;
                    for r in routes { sub.append(&item(&format!("app-provider:{}:{}", app.id, r.as_str()), r.provider_name())?)?; }
                    menu.append(&sub)?;
                }
                PinnedAppCloud::Switch { enabled, can_switch, detail } => menu.append(&CheckMenuItem::with_id(
                    manager, format!("app-cloud:{}", app.id), format!("{} · {detail}", app.name), *can_switch, *enabled, None::<&str>,
                )?)?,
            }
        }
        menu.append(&sep()?)?;
    }
    let pause = if c.door_paused { "Resume Connected Apps" } else { "Pause Connected Apps" };
    let qb = match &c.quick_bar_shortcut { Some(k) => format!("Quick Bar ({k})"), None => "Quick Bar".to_string() };
    #[cfg(target_os = "linux")]
    menu.append(&item("panel", "Show Cloak Panel")?)?;
    menu.append_items(&[
        &item("commandwheel", &format!("Command Wheel ({COMMAND_WHEEL_SHORTCUT})"))?,
        &item("chat", "Open Chat")?, &item("quickbar", &qb)?, &item("local", "Local")?,
        &item("apps", "Connected Apps")?, &item("toggle_pause", pause)?,
    ])?;
    menu.append(&item("private_funds", "Private Funds")?)?;
    if c.allows_cloud { menu.append(&item("funds", "Cloud & Credits")?)?; }
    menu.append(&item("settings", "Settings…")?)?;
    if c.allows_cloud {
        let tor = if c.tor_on { item("stop_tor", "Stop Tor")? } else { item("start_tor", "Start Tor")? };
        menu.append_items(&[&sep()?, &tor])?;
    }
    let updates = if c.update_available { "Update Available…" } else { "Check for Updates…" };
    menu.append_items(&[
        &sep()?, &item("improve_skill", "Improve a Skill")?, &item("tour", "Take a Tour…")?,
        &item("updates", updates)?, &item("quit", "Quit")?,
        &MenuItem::new(manager, manager.package_info().version.to_string(), false, None::<&str>)?,
    ])?;
    Ok(menu)
}
fn save_pinned_app_choice(app: &AppHandle, item_id: &str) {
    let Some(rt) = app.try_state::<Arc<CloakRuntime>>() else { return; };
    let saved = if let Some(app_id) = item_id.strip_prefix("app-cloud:") {
        Uuid::parse_str(app_id).map_err(|e| AppError::InvalidInput(e.to_string()))
            .and_then(|id| rt.update_app_policy(id, |p| p.local_only = !p.local_only))
    } else if let Some((app_id, route)) = item_id.strip_prefix("app-provider:").and_then(|c| c.split_once(':')) {
        match (Uuid::parse_str(app_id), DoorRoute::ALL.into_iter().find(|r| r.as_str() == route)) {
            (Ok(id), Some(route)) => rt.update_app_policy(id, |p| { p.route = Some(route); p.local_only = false; }),
            _ => Err(AppError::InvalidInput(item_id.to_string())),
        }
    } else { return; };
    if saved.is_err() { show_main_window(app); }
    emit_snapshot(app, &rt);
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
            #[cfg(target_os = "linux")]
            "panel" => toggle_tray_panel_centered(app),
            "commandwheel" => { let _ = toggle_command_wheel_window(app, false); }
            "chat" => open_screen(app, "chat"), "local" => open_screen(app, "local"), "library" => open_screen(app, "library"), "apps" => open_screen(app, "apps"),
            "funds" => open_screen(app, "cloud"), "private_funds" => open_screen(app, "privateFunds"), "settings" => open_screen(app, "settings"),
            "tour" => open_screen(app, "tour"), "updates" => open_screen(app, "updates"),
            id @ ("start_tor" | "stop_tor") => {
                let (app, start) = (app.clone(), id == "start_tor");
                tauri::async_runtime::spawn(async move {
                    if let Some(c) = app.try_state::<Arc<Control>>() && c.press(Part::Tor, start).await.is_err() {
                        open_screen(&app, "cloud");
                    }
                });
            }
            "quickbar" => { let _ = toggle_quickbar_window(app); }
            "toggle_pause" => if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() {
                let updated = rt.door_state.update_config(|c| c.door_paused = !c.door_paused);
                let _ = rt.save_config_and_sync(&updated);
                emit_snapshot(app, &rt);
            },
            "improve_skill" => { let _ = app.opener().open_url(SKILL_PILOT_URL, None::<&str>); }
            "quit" => {
                if let Some(w) = app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() { w.stop_session_blocking(); }
                if let Some(z) = app.try_state::<Arc<zcash_wallet::ZcashWalletManager>>() { z.stop_session_blocking(); }
                if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() { rt.shutdown_subprocesses(); }
                app.exit(0);
            }
            other => save_pinned_app_choice(app, other),
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } = event {
                toggle_tray_panel(tray.app_handle(), position);
            }
        });
    #[cfg(target_os = "linux")]
    {
        let tray_dir = runtime.data_dir.join("tray-icons");
        if storage::make_owner_only_dir(&tray_dir).is_ok() { builder = builder.temp_dir_path(tray_dir); }
    }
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
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|a| a == "--wheel") { let _ = toggle_command_wheel_window(app, false); }
            else if args.iter().any(|a| a == "--quickbar") { let _ = toggle_quickbar_window(app); }
            else { show_main_window(app); }
        }))
        .manage(runtime.clone()).manage(clipboard_guard.clone()).manage(shielded_wallet.clone()).manage(zcash_wallet.clone()).manage(net_telemetry_state.clone())
        .manage(websites::ActiveImport::default()).manage(offline_data::OfflineData::default())
        .manage(TrayPanelHidden::default()).manage(WindowHibernator::default()).manage(CommandWheelOpenedAt::default())
        .plugin(tauri_plugin_clipboard_manager::init()).plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init()).plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_global_shortcut::Builder::new().with_handler(|app, shortcut, event| {
            if command_wheel_shortcut().is_some_and(|w| w == *shortcut) {
                match event.state() {
                    ShortcutState::Pressed => { let _ = toggle_command_wheel_window(app, true); }
                    ShortcutState::Released => {
                        if app.get_webview_window("commandwheel").is_some_and(|w| w.is_visible().unwrap_or(false)) {
                            let _ = app.emit_to("commandwheel", EVENT_COMMAND_WHEEL_RELEASED, ());
                        }
                    }
                }
            } else if event.state() == ShortcutState::Pressed { let _ = toggle_quickbar_window(app); }
        }).build())
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } if matches!(window.label(), "main" | "quickbar" | "tripwire" | "traypanel" | "permission" | "commandwheel") => {
                if window.label() == "main" {
                    if let Some(w) = window.app_handle().try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() { w.stop_session_blocking(); }
                    if let Some(z) = window.app_handle().try_state::<Arc<zcash_wallet::ZcashWalletManager>>() { z.stop_session_blocking(); }
                } else if window.label() == "permission" && let Some(rt) = window.app_handle().try_state::<Arc<CloakRuntime>>() {
                    rt.parity.deny_active_prompt();
                } else if window.label() == "tripwire" && let Some(rt) = window.app_handle().try_state::<Arc<CloakRuntime>>()
                    && let Ok((Some(prompt), _)) = take_matching_tripwire(&rt.active_tripwire, "")
                {
                    let secrets = if prompt.secret_kinds.len() == 1 { "1 secret".to_string() } else { format!("{} secrets", prompt.secret_kinds.len()) };
                    rt.record_ui_activity(ActivityEntryDto {
                        id: Uuid::new_v4().to_string(), timestamp: Utc::now().to_rfc3339(), app_name: prompt.app_name.clone(),
                        route: DoorRoute::Venice, model: "qwen3-235b-a22b".to_string(), status: "blocked".to_string(),
                        secrets_blocked: prompt.secret_kinds.len() as u32, entities_masked: 0, secret_kinds: prompt.secret_kinds,
                        cost_micro_usd: 0, summary: format!("Blocked {secrets} from {} before sending", prompt.app_name),
                        destination_host: DoorRoute::Venice.destination_host().to_string(), privacy_mode: "Secret alert".to_string(),
                        signature_status: None, redacted_wire_preview: "Window closed — blocked fail-closed. Secrets are never saved.".to_string(),
                    });
                }
                api.prevent_close();
                let _ = window.hide();
                let label: &'static str = match window.label() { "main" => "main", "quickbar" => "quickbar", "tripwire" => "tripwire", "traypanel" => "traypanel", "commandwheel" => "commandwheel", _ => "permission" };
                if label == "quickbar" { let _ = window.app_handle().emit_to("quickbar", EVENT_QUICKBAR_HIDDEN, ()); }
                else if label == "commandwheel" { let _ = window.app_handle().emit_to("commandwheel", EVENT_COMMAND_WHEEL_HIDDEN, ()); }
                schedule_window_hibernation(window.app_handle(), label);
            }
            WindowEvent::Focused(false) if window.label() == "traypanel" => {
                let _ = window.hide();
                if let Ok(mut hid) = window.state::<TrayPanelHidden>().0.lock() { *hid = Some(Instant::now()); }
                schedule_window_hibernation(window.app_handle(), "traypanel");
            }
            WindowEvent::Focused(false) if window.label() == "commandwheel" => {
                let just_opened = window.state::<CommandWheelOpenedAt>().0.lock().is_ok_and(|at| matches!(*at, Some(t) if t.elapsed() < COMMAND_WHEEL_FOCUS_GUARD));
                if !just_opened {
                    let _ = window.hide();
                    let _ = window.app_handle().emit_to("commandwheel", EVENT_COMMAND_WHEEL_HIDDEN, ());
                    schedule_window_hibernation(window.app_handle(), "commandwheel");
                }
            }
            _ => {}
        })
        .setup(move |app| {
            runtime.attach_app_handle(app.handle().clone());
            shielded_wallet.attach_clipboard(app.handle().clone());
            zcash_wallet.attach_clipboard(app.handle().clone());
            if !std::env::args().any(|a| a == login_item::BACKGROUND_FLAG) { let _ = show_main_window(app.handle()); }
            let mem_rt = Arc::clone(&runtime);
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(30));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let (evicted_heavy, evicted_aux) = mem_rt.memory_governor.sweep_idle_all(Instant::now());
                    for (kind, _model_id) in evicted_heavy {
                        match kind {
                            cloak_core::HeavyModelKind::LocalChat => {
                                let rt = Arc::clone(&mem_rt);
                                let _ = tokio::task::spawn_blocking(move || rt.managed_llama.stop()).await;
                                let _ = mem_rt.point_local_upstream();
                                session_log::note("memory", "evicted idle local model via MemoryGovernor");
                            }
                            cloak_core::HeavyModelKind::Rewriter => {
                                let rt = Arc::clone(&mem_rt);
                                let _ = tokio::task::spawn_blocking(move || rt.rewording.stop()).await;
                                session_log::note("memory", "evicted idle rewriter model via MemoryGovernor");
                            }
                        }
                    }
                    let _ = mem_rt.supertonic_voice.unload_if_idle(cloak_core::DEFAULT_AUXILIARY_IDLE_TIMEOUT);
                    let _ = mem_rt.neural_pii.unload_if_idle(cloak_core::DEFAULT_AUXILIARY_IDLE_TIMEOUT);
                    for aux in evicted_aux {
                        match aux {
                            cloak_core::AuxiliaryRuntimeKind::SupertonicVoice => { let _ = mem_rt.supertonic_voice.unload_if_idle(Duration::ZERO); }
                            cloak_core::AuxiliaryRuntimeKind::NeuralPii => { let _ = mem_rt.neural_pii.unload_if_idle(Duration::ZERO); }
                            _ => {}
                        }
                    }
                }
            });
            runtime.parity.attach_app_handle(app.handle().clone());
            runtime.phone_companion.attach_app_handle(app.handle().clone());
            if runtime.phone_companion.has_persisted_pairing() {
                let r = Arc::clone(&runtime);
                tauri::async_runtime::spawn(async move { let _ = r.phone_companion.status(&r, true, true).await; });
            }
            let initial = runtime.snapshot();
            if let Err(err) = setup_tray(app, &runtime, &initial) {
                #[cfg(target_os = "linux")]
                session_log::note("tray", format!("system tray unavailable: {err}"));
                #[cfg(not(target_os = "linux"))]
                return Err(err.into());
            }
            if let Some(text) = runtime.door_state.config().quick_bar_shortcut {
                let taken = text.parse::<Shortcut>().is_ok_and(|k| app.global_shortcut().register(k).is_ok());
                if !taken && let Ok(mut r) = runtime.quick_bar_refusal.lock() { *r = Some(shortcut_refusal_message(&text, None, false)); }
            }
            if let Some(wheel_keys) = command_wheel_shortcut() && !app.global_shortcut().is_registered(wheel_keys) {
                let _ = app.global_shortcut().register(wheel_keys);
            }
            spawn_os_memory_pressure_monitor(app.handle().clone(), Arc::clone(&runtime));
            #[cfg(unix)]
            spawn_quickbar_unix_listener(app.handle().clone());
            let (daily_rt, daily_app) = (Arc::clone(&runtime), app.handle().clone());
            tauri::async_runtime::spawn(async move {
                let mut daily = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
                daily.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    daily.tick().await;
                    let cfg = daily_rt.door_state.config();
                    if cfg.check_updates_automatically && cfg.security_profile() == SecurityProfile::PrivateCloud {
                        look_for_update(daily_app.clone()).await;
                    }
                }
            });
            expiry_care::spawn_expiry_guard(Arc::clone(&runtime));
            clipboard_guard::spawn_clipboard_secret_guard(app.handle().clone(), Arc::clone(&runtime), Arc::clone(&clipboard_guard));
            cover_traffic::spawn_cover_traffic(app.handle().clone(), Arc::clone(&runtime));
            net_telemetry::spawn_network_telemetry_watcher(app.handle().clone(), Arc::clone(&runtime), Arc::clone(&shielded_wallet), Arc::clone(&net_telemetry_state));
            shielded_wallet::ShieldedWalletManager::spawn_idle_and_sleep_lock_watcher(app.handle().clone(), Arc::clone(&shielded_wallet));
            control::start(app.handle(), Arc::clone(&runtime));
            Ok(())
        }).invoke_handler(tauri::generate_handler![
            chat_history::read_chats, chat_history::create_chat, chat_history::delete_chat, chat_history::set_chat_saving, chat_history::save_chat_message,
            websites::start_website_import, websites::control_website_import, websites::list_websites, websites::save_website, websites::read_website, websites::remove_website,
            get_app_state, update_settings, set_security_profile, apply_firewall_preset, update_firewall_rule, update_spend_policy,
            set_door_port, open_door_again,
            clear_spend_receipts, reveal_ledger_backup, reset_spend_ledger, get_cloud_spend_summary, export_cloud_spend_report,
            restore_defaults, set_chat_model, set_default_route,
            detect_coding_tools, wire_coding_tool, unwire_coding_tool, test_door_connection,
            list_connected_apps, create_connected_app, remove_connected_app, set_app_pinned, set_app_paused, set_app_rules,
            list_recent_activity, scrub_preview, send_chat_turn, review_chat_turn, stop_chat_turn,
            get_neural_pii_status, download_neural_pii_model, remove_neural_pii_model,
            trust_proofs::export_chat_receipt, discover_local_servers, set_local_server,
            workspace_voice::list_voice_notes, workspace_voice::save_voice_transcript, workspace_voice::summarize_voice_note, workspace_voice::transcribe_voice_wav, workspace_voice::delete_voice_note,
            upsert_project_profile, delete_project_profile, set_active_project_profile,
            near_traces::list_near_traces, near_traces::export_near_trace, near_traces::remove_near_trace, near_traces::set_near_share_traces, near_traces::open_near_traces_folder,
            clipboard_guard::scrub_clipboard_secrets, clipboard_guard::clear_clipboard, clipboard_guard::copy_private_key,
            cover_traffic::get_cover_log, cover_traffic::clear_cover_log, session_log::read_session_log,
            login_item::get_launch_at_login, login_item::set_launch_at_login,
            offline_data::get_offline_data, offline_data::set_offline_data_level, offline_data::download_offline_data, offline_data::cancel_offline_data, offline_data::remove_offline_data, offline_data::open_offline_data_folder,
            local_memory::read_local_memory, local_memory::save_local_memory, local_memory::import_hermes_memory, local_memory::open_local_memory_folder,
            diagnostics::check_latest_crash, diagnostics::generate_diagnostic_report, diagnostics::read_license_notices,
            feedback::submit_cloak_feedback, feedback::scrub_feedback_secrets,
            funds::reveal_wallet_private_key, funds::get_zkapi_wallet_status,
            funds::quote_zkapi_deposit, funds::estimate_zkapi_withdrawal_fee, funds::quote_zkapi_withdrawal, funds::quote_zkapi_send_eth, funds::approve_zkapi_quote,
            funds::get_venice_credit_balance, funds::get_venice_onchain_holdings, funds::top_up_venice_credit,
            funds::close_boundless_channel, funds::withdraw_boundless_channel, funds::send_arc_usdc,
            funds::circle_gateway_deposit, funds::circle_gateway_estimate, funds::circle_gateway_transfer, funds::circle_gateway_status,
            funds::list_arc_bridges, funds::circle_cctp_burn, funds::check_cctp_burn, funds::circle_cctp_mint, funds::clear_cctp_burn,
            shielded_wallet::shielded_wallet_dev_status, shielded_wallet::shielded_wallet_set_dev_enabled, shielded_wallet::shielded_wallet_call,
            zcash_wallet::zcash_wallet_call,
            attachments::translate_workspace_text,
            workspace_media::choose_windows_media_pack, workspace_media::search_windows_media, workspace_media::open_windows_media,
            supertonic::synthesize_speech, supertonic::get_offline_voice_status, supertonic::download_offline_voice,
            supertonic::pause_offline_voice_download, supertonic::cancel_offline_voice_download, supertonic::remove_offline_voice,
            attachments::read_chat_attachment,
            recipes::recipe_list, recipes::recipe_save, recipes::recipe_review, recipes::recipe_send,
            agent_tasks::start_agent_task, agent_tasks::stop_agent_task, agent_tasks::ran_agent_chats,
            library::library_ask_local,
            library::library_search, library::library_renewal, library::library_open_passage, library::library_export, library::library_restore,
            list_rag_folders, add_rag_folder, remove_rag_folder, reindex_rag_folder, search_rag,
            get_provider_credentials_status, set_near_api_key, verify_near_tee, set_venice_api_key, test_venice_connection, list_provider_models,
            set_provider_api_key, list_provider_definitions, start_openrouter_pkce,
            list_vault_wallets, create_local_wallet, export_cloakvault, inspect_cloakvault, import_cloakvault,
            get_wallet_balances, quote_chain_bridge, execute_chain_bridge, list_bridge_transfers, refresh_bridge_transfer_status,
            list_gguf_catalog, get_local_models_enhanced, check_local_model_updates, toggle_pin_local_model,
            get_user_model_overrides, open_user_model_overrides, get_kv_cache_status, shred_kv_cache, set_kv_cache_persistent,
            download_gguf_model, pause_gguf_download, cancel_gguf_download, download_unfiltered_adapter,
            get_rag_index_size, clear_rag_index, delete_gguf_model, started_commands,
            get_managed_llama_status, start_managed_llama, stop_managed_llama,
            get_phase3_runtime_status, start_tor_daemon, stop_tor_daemon, start_zkapi_vm, stop_zkapi_vm,
            toggle_quick_bar, toggle_command_wheel, open_chat_with_draft, get_pinned_apps, set_pinned_app_cloud, open_main_window, open_new_chat,
            preview_tripwire_hud, resolve_tripwire_decision, prepare_for_update,
            trust_proofs::get_trust_proofs_snapshot, trust_proofs::export_trust_receipt_bundle, trust_proofs::verify_trust_receipt_file, trust_proofs::send_expiry_test_alert,
            smart_private_suggestions, memory::read_memory, net_telemetry::get_network_telemetry, show_gguf_model,
            rewording::get_rewording_model, rewording::download_rewording_model, rewording::reword_texts, rewording::cancel_reword,
            parity_070::set_surplus_api_key, parity_070::list_surplus_providers,
            parity_070::surplus_permit2_status, parity_070::surplus_permit2_approve, parity_070::probe_surplus_route,
            parity_070::list_private_inbox, parity_070::add_private_inbox_item, parity_070::add_private_inbox_file, parity_070::set_private_inbox_status, parity_070::promote_inbox_item, parity_070::delete_private_inbox_item,
            parity_070::get_ai_profile, parity_070::add_ai_profile_entry, parity_070::approve_ai_profile_entry, parity_070::delete_ai_profile_entry,
            parity_070::toggle_ai_profile_category, parity_070::import_ai_profile_file, parity_070::export_ai_profile,
            parity_070::list_knowledge_snapshots, parity_070::capture_knowledge_snapshot, parity_070::rollback_knowledge_snapshot,
            parity_070::run_secret_firewall_demo, parity_070::list_unified_activity,
            parity_070::list_permission_grants, parity_070::list_permission_audit, parity_070::grant_context_permission, parity_070::revoke_context_permission,
            parity_070::get_active_permission_prompt, parity_070::respond_permission_prompt, parity_070::preview_permission_hud,
            parity_070::export_intelligence_backup_v2, parity_070::restore_intelligence_backup_v2,
            regents_account::get_regents_account_state, regents_account::start_regents_device_link, regents_account::poll_regents_device_link,
            regents_account::cancel_regents_device_link, regents_account::open_regents_device_link_browser, regents_account::refresh_regents_account, regents_account::disconnect_regents_account,
            phone_companion::get_phone_companion_status, phone_companion::create_phone_pairing_invite, phone_companion::approve_phone_pairing,
            phone_companion::revoke_phone_pairing, phone_companion::stage_phone_guardian_vault, phone_companion::clear_phone_guardian_vault,
            phone_companion::cancel_phone_approval, phone_companion::ack_phone_transfer,
            phone_companion::list_mesh_peers, phone_companion::pair_mesh_peer, phone_companion::unpair_mesh_peer,
            taskmarket_action,
        ]).build(tauri::generate_context!()).expect("error while building Regents Cloak")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(w) = app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() { w.stop_session_blocking(); }
                if let Some(i) = app.try_state::<websites::ActiveImport>() { i.cancel_all(); }
                if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() { rt.shutdown_subprocesses(); }
            }
        });
}
#[cfg(test)]
struct TempDirGuard(PathBuf);
#[cfg(test)]
impl TempDirGuard {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cloak-win-test-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }
    fn path(&self) -> &Path { &self.0 }
}
#[cfg(test)]
impl Drop for TempDirGuard {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ChatRole, FirewallSettingsSnapshot};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    const LEAKED_SECRET: &str = "sk-proj-9999888877776666555544443333";
    fn test_rt(label: &str) -> (TempDirGuard, CloakRuntime) {
        let tmp = TempDirGuard::new(label);
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        (tmp, rt)
    }
    fn test_rt_arc(label: &str) -> (TempDirGuard, Arc<CloakRuntime>) { let (tmp, rt) = test_rt(label); (tmp, Arc::new(rt)) }
    async fn prep_cloud(rt: &Arc<CloakRuntime>, req: &ChatTurnRequest, cfg: &CloakConfig) -> CloudRequest {
        let turn = prepare_turn(req, cfg, rt).await.expect("prepare turn");
        match prepare_cloud_request(req, cfg, &turn, &rt.neural_pii).expect("prepare cloud request") {
            CloudPrepareOutcome::Ready(c) => *c,
            CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => panic!("unexpected neural block: {message}"),
        }
    }
    fn mk_msg(role: ChatRole, content: impl Into<String>, reworded: Option<&str>) -> ChatHistoryMessage {
        ChatHistoryMessage { role, content: content.into(), reworded: reworded.map(str::to_string), attachments: Vec::new() }
    }
    fn cloud_turn_with_secret_in_history(allow_scrub_and_send: bool) -> ChatTurnRequest {
        ChatTurnRequest {
            turn_id: Uuid::new_v4(), chat_id: Uuid::new_v4().to_string(), route: DoorRoute::Near,
            model: "Qwen/Qwen3.8-27B".to_string(), prompt: "Which key did I mention earlier?".to_string(),
            wording: TurnWording::AsWritten,
            history: vec![
                mk_msg(ChatRole::User, format!("Deploy the release with {LEAKED_SECRET}"), None),
                mk_msg(ChatRole::Assistant, "The release is deployed.", None),
            ],
            attachments: Vec::new(), allow_scrub_and_send, allow_degraded_neural: false,
            use_rag: false, continued: false, reviewed: None, pays: None,
        }
    }
    async fn send_raw_http(port: u16, raw_request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.expect("connect 127.0.0.1");
        stream.write_all(raw_request.as_bytes()).await.expect("write HTTP request");
        stream.flush().await.expect("flush HTTP request");
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if !buf.is_empty() && matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted) => break,
                Err(e) => panic!("read response: {e}"),
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0);
        (status, text)
    }
    #[test]
    fn firewall_presets_enforce_fail_closed_monotonicity() {
        let fresh = FirewallSettingsSnapshot::fresh_defaults();
        assert_eq!(FirewallLevel::detect(&fresh), FirewallLevel::Standard);
        let paranoid = FirewallLevel::applying(FirewallPreset::Paranoid, &fresh);
        assert_eq!((paranoid.security_profile, FirewallLevel::detect(&paranoid)), (SecurityProfile::AnonCloud, FirewallLevel::Paranoid));
        let mut local = FirewallSettingsSnapshot::fresh_defaults();
        local.security_profile = SecurityProfile::LocalOnly;
        for preset in [FirewallPreset::Standard, FirewallPreset::Strict, FirewallPreset::Paranoid] {
            assert_eq!(FirewallLevel::applying(preset, &local).security_profile, SecurityProfile::LocalOnly);
        }
        let std_from_anon = FirewallLevel::applying(FirewallPreset::Standard, &paranoid);
        assert_eq!((std_from_anon.security_profile, FirewallLevel::detect(&std_from_anon)), (SecurityProfile::AnonCloud, FirewallLevel::Standard));
    }
    #[test]
    fn scrub_preview_delegates_to_cloak_core_including_zero_width_and_windows_paths() {
        let (openai, smuggled_aws) = ("sk-proj-abc1234567890123456789012", "AKIA\u{200B}IOSFODNN7EXAMPLE");
        let res = scrub_with_cloak_core(&format!("Deploy {openai} and {smuggled_aws} for dev@acme.example at C:\\Users\\dev\\repo with CedarRelay"), true, "CedarRelay");
        assert!(res.secret_count >= 2 && !res.scrubbed.contains(openai) && !res.scrubbed.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(res.scrubbed.contains("[EMAIL_1]") && res.scrubbed.contains("[PATH_1]") && res.scrubbed.contains("[ENTITY_1]"));
        assert_eq!(res.entity_count, 3);
    }
    #[test]
    fn runtime_persists_config_and_apps_without_plaintext_keys() {
        let tmp = TempDirGuard::new("persist");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        let created_key = {
            let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
            let updated = rt.door_state.update_config(|c| { c.set_security_profile(SecurityProfile::LocalOnly); c.apply_firewall_preset(FirewallPreset::Strict); });
            rt.save_config_and_sync(&updated).expect("save config");
            let c = rt.create_connected_app_internal("Cursor Desktop".to_string()).expect("create app");
            assert!(c.one_time_api_key.starts_with("cloak-"));
            c.one_time_api_key
        };
        assert!(!fs::read_to_string(data_dir.join("connected-apps.json")).expect("written").contains(&created_key));
        let reloaded = CloakRuntime::open_in_dir(data_dir, home_dir);
        let snap = reloaded.snapshot();
        assert_eq!((snap.security_profile, snap.firewall_level), (SecurityProfile::LocalOnly, FirewallLevel::Strict));
        let apps = reloaded.list_connected_apps_dto();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Cursor Desktop");
        assert!(apps[0].key_prefix.starts_with("cloak-•••"));
    }
    #[test]
    fn runtime_wires_and_unwires_claude_code_reversibly() {
        let tmp = TempDirGuard::new("wire");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        fs::create_dir_all(home_dir.join(".claude")).unwrap();
        let settings_path = home_dir.join(".claude").join("settings.json");
        fs::write(&settings_path, r#"{"theme":"dark"}"#).unwrap();
        let rt = CloakRuntime::open_in_dir(data_dir, home_dir);
        let outcome = rt.wire_coding_tool_internal("claude-code").expect("wire");
        assert_eq!((outcome.tool_id.as_str(), outcome.mode, rt.list_connected_apps_dto().len()), ("claude-code", cloak_core::WiringMode::NativeConfig, 1));
        let wired: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(wired["theme"], "dark");
        assert_eq!(wired["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8742");
        assert_eq!(wired["env"]["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"], "1");
        assert!(wired["env"]["ANTHROPIC_API_KEY"].as_str().unwrap().starts_with("cloak-"));
        assert!(rt.unwire_coding_tool_internal("claude-code").expect("unwire"));
        assert!(rt.list_connected_apps_dto().is_empty());
        let restored: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(restored["theme"], "dark");
        assert!(restored["env"]["ANTHROPIC_BASE_URL"].is_null());
    }
    #[test]
    fn restore_defaults_keeps_spending_limits() {
        let (_tmp, rt) = test_rt("restore");
        let chosen = rt.door_state.update_config(|c| {
            c.apply_spend_policy_patch(CoreSpendPatch { enabled: Some(false), daily_limit_micro_usd: Some(1_000_000), per_call_limit_micro_usd: Some(10_000), ..Default::default() });
            c.door_paused = true; c.private_words = "Acme".to_string(); c.wallet_terms_version = 1;
            c.wallet_terms_accepted_at = Some("2026-12-05T00:00:00Z".to_string()); c.completed_coding_agent_quickstart = true;
        });
        rt.restore_settings().expect("restore");
        let r = rt.door_state.config();
        assert_eq!((&r.spend_policy, r.wallet_terms_version, &r.wallet_terms_accepted_at), (&chosen.spend_policy, chosen.wallet_terms_version, &chosen.wallet_terms_accepted_at));
        assert!(r.completed_coding_agent_quickstart && !r.firewall_snapshot.spend_guard_enabled && !r.door_paused && r.private_words.is_empty());
        assert_eq!(CloakConfig::load_or_default(&rt.config_path()), r);
    }
    #[test]
    fn a_chat_keeps_its_tor_identity_until_it_changes_provider_or_is_forgotten() {
        let (_tmp, rt) = test_rt("identity");
        let first = rt.chat_identity("a", DoorRoute::Venice).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(rt.chat_identity("a", DoorRoute::Venice).unwrap(), first);
        assert_ne!(rt.chat_identity("b", DoorRoute::Venice).unwrap(), first);
        let boundless = rt.chat_identity("a", DoorRoute::Tempo).unwrap();
        assert_ne!(boundless, first);
        assert_eq!(rt.chat_identity("a", DoorRoute::Tempo).unwrap(), boundless);
        assert_ne!(rt.chat_identity("a", DoorRoute::Venice).unwrap(), boundless);
        let kept = rt.chat_identity("a", DoorRoute::Venice).unwrap();
        rt.forget_chat_identity("a");
        assert_ne!(rt.chat_identity("a", DoorRoute::Venice).unwrap(), kept);
    }
    #[tokio::test]
    async fn live_cloak_door_server_enforces_auth_secret_shield_and_pause() {
        let (_tmp, rt) = test_rt("door");
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|f| f.local_addr()).expect("free port").port();
        rt.door_state.update_config(|c| c.door_port = port);
        assert!(rt.turn_door(true).await);
        assert_eq!(rt.door(), DoorStateDto::Open { port });
        let check = verify_door_connection(port, None).await;
        assert!(check.ok && check.status_code == 200);
        let (status, _) = send_raw_http(port, &format!("POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")).await;
        assert_eq!(status, 401);
        let created = rt.create_connected_app_internal("Test Agent".to_string()).expect("issue key");
        let payload = format!(r#"{{"model":"cloak-local","messages":[{{"role":"user","content":"use {LEAKED_SECRET}"}}]}}"#);
        let auth_req = format!("POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", created.one_time_api_key, payload.len());
        let (status, resp_body) = send_raw_http(port, &auth_req).await;
        assert_eq!(status, 400);
        assert!(!resp_body.contains(LEAKED_SECRET));
        let act = rt.merged_recent_activity();
        assert_eq!((act.len(), act[0].status.as_str()), (1, "blocked"));
        assert!(!act[0].redacted_wire_preview.contains(LEAKED_SECRET));
        rt.door_state.update_config(|c| c.door_paused = true);
        assert_eq!(send_raw_http(port, &auth_req).await.0, 503);
        assert!(rt.turn_door(false).await && rt.door() == DoorStateDto::Closed);
    }
    #[test]
    fn resetting_a_quarantined_ledger_keeps_the_backup_and_starts_empty() {
        let tmp = TempDirGuard::new("ledger-reset");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        fs::create_dir_all(&data_dir).unwrap();
        let unreadable = br#"{"receipts":[{"id":"half a ledger"#;
        fs::write(data_dir.join("spend-ledger.json"), unreadable).unwrap();
        let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
        let q = rt.snapshot().spend_snapshot;
        assert!(q.corrupt_ledger_reason.is_some());
        let backup = rt.door_state.quarantined_spend_ledger().expect("kept");
        assert_eq!(q.quarantined_file.as_deref(), backup.file_name().and_then(|n| n.to_str()));
        rt.door_state.clear_spend_receipts();
        assert!(rt.snapshot().spend_snapshot.corrupt_ledger_reason.is_some());
        rt.door_state.recover_corrupt_spend_ledger(0);
        assert_eq!(fs::read(&backup).unwrap(), unreadable);
        assert_eq!(rt.door_state.quarantined_spend_ledger(), None);
        let reset = rt.snapshot().spend_snapshot;
        assert_eq!((reset.corrupt_ledger_reason, reset.quarantined_file, reset.recent_receipts.len()), (None, None, 0));
        assert_eq!((reset.spent_today_micro_usd, reset.reserved_micro_usd, reset.spent_this_month_micro_usd, reset.reserved_this_month_micro_usd), (0, 0, 0, 0));
        drop(rt);
        let spend = CloakRuntime::open_in_dir(data_dir, home_dir).snapshot().spend_snapshot;
        assert_eq!((spend.corrupt_ledger_reason, spend.recent_receipts.len(), spend.spent_today_micro_usd), (None, 0, 0));
        assert_eq!(fs::read(&backup).unwrap(), unreadable);
    }
    #[test]
    fn attached_files_never_reach_a_cloud_provider() {
        let file = ChatAttachment { name: "deploy.env".into(), text: format!("TOKEN={LEAKED_SECRET}"), truncated: false, kind: ChatAttachmentKind::Text, detail: None, image_data_base64: None, image_mime_type: None };
        let image = ChatAttachment { name: "photo.png".into(), text: String::new(), truncated: false, kind: ChatAttachmentKind::Image, detail: Some("1×1".into()), image_data_base64: Some("iVBORw0KGgo=".into()), image_mime_type: Some("image/png".into()) };
        let mut attached_now = cloud_turn_with_secret_in_history(true);
        attached_now.history.clear(); attached_now.attachments = vec![file.clone()];
        let mut attached_earlier = cloud_turn_with_secret_in_history(true);
        attached_earlier.history[1].attachments = vec![file];
        let mut attached_image = cloud_turn_with_secret_in_history(true);
        attached_image.history.clear(); attached_image.attachments = vec![image.clone()];
        for req in [&attached_now, &attached_earlier, &attached_image] {
            assert!(!attachments_stay_local(req));
            assert!(attachments_stay_local(&ChatTurnRequest { route: DoorRoute::Local, ..req.clone() }));
        }
        assert!(attachments_stay_local(&cloud_turn_with_secret_in_history(true)));
        let local_msgs = local_chat_messages(None, None, &[], "What is this?", std::slice::from_ref(&image));
        let parts = local_msgs[0]["content"].as_array().expect("multimodal array");
        assert_eq!((local_msgs.len(), parts.len(), parts[1]["type"].as_str(), parts[1]["image_url"]["url"].as_str()), (1, 2, Some("image_url"), Some("data:image/png;base64,iVBORw0KGgo=")));
        assert!(scrub_with_cloak_core(&chat_scan_text(&attached_now.prompt, &attached_now.attachments, None, &[]), true, "").secret_count > 0);
    }
    #[tokio::test]
    async fn active_project_terms_mask_on_cloud_while_local_notes_and_memory_stay_local() {
        let (tmp, rt) = test_rt_arc("project-cloud-isolation");
        let data_dir = tmp.path().join("data");
        let mdir = local_memory::memories_dir(&data_dir);
        fs::create_dir_all(&mdir).unwrap();
        fs::write(mdir.join("USER.md"), "Private local user bio: SECRET_BIO_TOKEN").unwrap();
        fs::write(mdir.join("MEMORY.md"), "Private local memory: SECRET_MEM_TOKEN").unwrap();
        let (pid, now) = (Uuid::new_v4(), Utc::now());
        rt.door_state.update_config(|c| {
            c.local_use_memory = true; c.local_share_machine_info = true;
            c.project_profiles.push(cloak_core::ProjectProfile {
                id: pid, name: "Apollo".into(), approved_folders: Vec::new(), private_terms: "OrionCodename".into(),
                route: cloak_core::ProjectRoutePreference::KeepCurrent, door_model_override: String::new(),
                local_notes: "Strictly local project note: SECRET_NOTE_TOKEN".into(), created_at: now, updated_at: now,
                escalation_policy: cloak_core::EscalationPolicy::default(), allowed_providers: Vec::new(), allowed_hosts: Vec::new(),
                retention_requirement: cloak_core::RetentionRequirement::default(), max_task_cost_micro_usd: None, pinned_model_ids: std::collections::BTreeMap::new(),
            });
            c.active_project_id = Some(pid);
        });
        let cfg = rt.door_state.config();
        let req = ChatTurnRequest { prompt: "Summarize OrionCodename progress.".into(), history: Vec::new(), use_rag: false, ..cloud_turn_with_secret_in_history(false) };
        let wire = String::from_utf8_lossy(&prep_cloud(&rt, &req, &cfg).await.body).into_owned();
        for forbidden in ["OrionCodename", "SECRET_NOTE_TOKEN", "SECRET_BIO_TOKEN", "SECRET_MEM_TOKEN"] { assert!(!wire.contains(forbidden)); }
        let local_ctx = local_memory::build_local_context_prefix(&data_dir, &cfg).expect("local ctx");
        for expected in ["SECRET_NOTE_TOKEN", "SECRET_BIO_TOKEN", "SECRET_MEM_TOKEN"] { assert!(local_ctx.contains(expected)); }
    }
    #[test]
    fn tray_pinned_app_cloud_resolves_fallback_and_asks_for_a_provider() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::AnonCloud);
        cfg.smart_auto_failover = false;
        let mut policy = ConnectedAppPolicy { route: Some(DoorRoute::Near), local_only: false, ..Default::default() };
        assert!(matches!(pinned_app_cloud(&policy, &cfg, &[]), PinnedAppCloud::ChooseProvider { providers } if providers.contains(&DoorRoute::Zkapi) && !providers.contains(&DoorRoute::Near)));
        policy.allowed_alternatives = vec![DoorRoute::Zkapi];
        assert_eq!(pinned_app_cloud(&policy, &cfg, &[]), PinnedAppCloud::Switch { enabled: true, can_switch: true, detail: "zkAPI instead".into() });
    }
    #[test]
    fn secret_in_earlier_messages_blocks_cloud_turn_before_send() {
        let req = cloud_turn_with_secret_in_history(false);
        let hist = recent_history(&req.history);
        assert_eq!(hist.len(), 2);
        let scan = scrub_with_cloak_core(&chat_scan_text(&req.prompt, &req.attachments, None, hist), true, "");
        assert!(scan.secret_count > 0 && blocks_before_send(&req, true, scan.secret_count));
    }
    #[test]
    fn scrub_and_send_removes_secrets_from_earlier_messages() {
        let req = cloud_turn_with_secret_in_history(true);
        let hist = recent_history(&req.history);
        let scan = scrub_with_cloak_core(&chat_scan_text(&req.prompt, &req.attachments, None, hist), true, "");
        assert!(scan.secret_count > 0 && !blocks_before_send(&req, true, scan.secret_count));
        let msgs = cloud_chat_messages(None, hist, &req.prompt, req.allow_scrub_and_send && scan.secret_count > 0);
        assert_eq!(msgs.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["user", "assistant", "user"]);
        assert_eq!((msgs[1]["content"].as_str(), msgs[2]["content"].as_str()), (Some("The release is deployed."), Some(req.prompt.as_str())));
        assert!(!serde_json::to_string(&msgs).unwrap().contains(LEAKED_SECRET));
    }
    #[test]
    fn response_effort_reaches_only_models_that_read_it() {
        let msgs = [json!({ "role": "user", "content": "Hi" })];
        let bi = local_request_body("Qwen 3.5 4B (Fast + Vision)", &msgs, ResponseEffort::High, true);
        assert_eq!(bi["chat_template_kwargs"]["reasoning_effort"], "high");
        assert!(bi.get("reasoning_effort").is_none());
        let out = local_request_body("gpt-oss:20b", &msgs, ResponseEffort::Low, false);
        assert_eq!(out["reasoning_effort"], "low");
        assert!(out.get("chat_template_kwargs").is_none());
        assert_eq!(local_request_body("SmolLM2 360M Instruct", &msgs, ResponseEffort::High, true), json!({ "model": "SmolLM2 360M Instruct", "messages": msgs, "stream": true }));
    }
    #[tokio::test]
    async fn reviewed_request_goes_out_only_as_reviewed() {
        let (_tmp, rt) = test_rt_arc("review");
        let cfg = rt.door_state.config();
        let req = ChatTurnRequest { prompt: "Email dev@acme.example about the release.".into(), ..cloud_turn_with_secret_in_history(true) };
        let (review, sending) = (prep_cloud(&rt, &req, &cfg).await, prep_cloud(&rt, &req, &cfg).await);
        assert_eq!((&sending.body, &sending.fingerprint), (&review.body, &review.fingerprint));
        assert_eq!(protected_prompt(&review.body).as_ref(), Some(&review.sent.message));
        assert!(!review.sent.message.contains("dev@acme.example") && review.sent.secrets_scrubbed > 0);
        let earlier = protected_earlier(&review.body).expect("earlier");
        assert_eq!(earlier.len(), 2);
        assert!(earlier.iter().all(|m| !m.content.contains(LEAKED_SECRET)));
        let reviewed = ChatTurnRequest { reviewed: Some(review.fingerprint.clone()), ..req.clone() };
        assert!(matches_review(&reviewed, &sending) && matches_review(&req, &sending));
        let edited = ChatTurnRequest { prompt: "Email ops@acme.example instead.".into(), ..reviewed.clone() };
        assert!(!matches_review(&edited, &prep_cloud(&rt, &edited, &cfg).await));
        let mut over_tor = cfg.clone();
        over_tor.firewall_snapshot.near_tor = !cfg.firewall_snapshot.near_tor;
        assert!(!matches_review(&reviewed, &prep_cloud(&rt, &reviewed, &over_tor).await));
        let mut on_venice = ChatTurnRequest { route: DoorRoute::Venice, wording: TurnWording::Original, ..req.clone() };
        on_venice.history[1].content = "Deployed. I told dev@acme.example.".into();
        let v_rev = prep_cloud(&rt, &on_venice, &cfg).await;
        let carried = ChatTurnRequest { route: DoorRoute::Tempo, reviewed: Some(v_rev.fingerprint.clone()), ..on_venice };
        let to_b = prep_cloud(&rt, &carried, &cfg).await;
        let earlier = protected_earlier(&to_b.body).expect("earlier");
        assert_eq!(earlier.len(), 2);
        assert!(earlier.iter().all(|m| !m.content.contains(LEAKED_SECRET) && !m.content.contains("dev@acme.example")));
        assert!(!matches_review(&carried, &to_b));
        let by_key = ChatTurnRequest { route: DoorRoute::Venice, wording: TurnWording::Original, pays: Some(VenicePays::Key), ..req.clone() };
        let key_rev = prep_cloud(&rt, &by_key, &cfg).await;
        assert_eq!(key_rev.pays, VenicePays::Key);
        let by_wallet = ChatTurnRequest { pays: Some(VenicePays::Wallet), reviewed: Some(key_rev.fingerprint.clone()), ..by_key.clone() };
        let wallet_s = prep_cloud(&rt, &by_wallet, &cfg).await;
        assert_eq!((wallet_s.pays, &wallet_s.body), (VenicePays::Wallet, &key_rev.body));
        assert!(!matches_review(&by_wallet, &wallet_s));
        let unchosen = ChatTurnRequest { pays: None, ..by_key.clone() };
        assert_eq!(prep_cloud(&rt, &unchosen, &cfg).await.pays, VenicePays::Wallet);
        let mut keyed = cfg.clone(); keyed.venice_pays = VenicePays::Key;
        assert_eq!(prep_cloud(&rt, &unchosen, &keyed).await.pays, VenicePays::Key);
        let mut local_only = cfg.clone(); local_only.set_security_profile(SecurityProfile::LocalOnly);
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
            assert!(sent(&turn(route, TurnWording::AsWritten), &cfg).await.is_err());
            assert!(sent(&turn(route, TurnWording::Reworded { text: " \n".into() }), &cfg).await.is_err());
            let out = sent(&turn(route, reworded()), &cfg).await.expect("reworded");
            assert_eq!((out.message.as_str(), out.rewritten_locally), ("Summarise the launch plan.", true));
            let orig = sent(&turn(route, TurnWording::Original), &cfg).await.expect("original");
            assert!(orig.message.contains("Bluefinch") && !orig.rewritten_locally);
        }
        let mut never = cfg.clone(); never.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Off;
        assert!(sent(&turn(DoorRoute::Venice, TurnWording::AsWritten), &never).await.expect("as written").message.contains("Bluefinch"));
        assert!(sent(&turn(DoorRoute::Near, TurnWording::AsWritten), &cfg).await.is_ok());
        let mut later = turn(DoorRoute::Zkapi, reworded());
        later.history = vec![mk_msg(ChatRole::User, "Tell me about Bluefinch, my codename.", Some("Describe the project.")), mk_msg(ChatRole::Assistant, "It is a project.", None)];
        let wire = String::from_utf8_lossy(&prep_cloud(&rt, &later, &cfg).await.body).into_owned();
        assert!(wire.contains("Describe the project.") && !wire.contains("Bluefinch"));
    }
    #[tokio::test]
    async fn the_zkapi_only_lock_refuses_every_way_to_send_as_written() {
        let (_tmp, rt) = test_rt_arc("wording-lock");
        let mut locked = rt.door_state.config();
        locked.set_security_profile(SecurityProfile::AnonCloud);
        locked.firewall_snapshot.rewrite_mode = FirewallRewriteMode::Off;
        let turn = |wording| ChatTurnRequest { route: DoorRoute::Zkapi, prompt: "Summarise the Bluefinch launch plan.".into(), wording, history: Vec::new(), ..cloud_turn_with_secret_in_history(false) };
        for w in [TurnWording::AsWritten, TurnWording::Original] {
            assert!(matches!(prepare_turn(&turn(w), &locked, &rt).await, Err(AppError::SecurityProfileBlocked(_))));
        }
        assert_eq!(prepare_turn(&turn(TurnWording::Reworded { text: "Summarise the launch plan.".into() }), &locked, &rt).await.expect("reworded").prompt, "Summarise the launch plan.");
    }
    #[tokio::test]
    async fn continued_chat_sends_no_local_notes() {
        let (tmp, rt) = test_rt_arc("continued");
        let notes_dir = tmp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();
        fs::write(notes_dir.join("launch.md"), "The launch codename is Bluefinch.\n").unwrap();
        rt.add_rag_folder_internal(notes_dir.to_str().unwrap()).expect("index");
        let cfg = rt.door_state.config();
        let req = ChatTurnRequest { prompt: "What is the launch codename?".into(), history: Vec::new(), use_rag: true, ..cloud_turn_with_secret_in_history(false) };
        let with_notes = prep_cloud(&rt, &req, &cfg).await;
        assert!(with_notes.sent.note_files.is_empty() && !String::from_utf8_lossy(&with_notes.body).contains("Bluefinch"));
        let continued = prep_cloud(&rt, &ChatTurnRequest { continued: true, ..req }, &cfg).await;
        assert!(continued.sent.note_files.is_empty() && !String::from_utf8_lossy(&continued.body).contains("Bluefinch"));
    }
    #[test]
    fn phase2_local_server_rejects_non_loopback_and_persists_valid_loopback() {
        let (_tmp, rt) = test_rt("local-srv");
        assert!(rt.set_local_server_internal(Some("http://192.168.1.44:11434".into()), None).is_err());
        let snap = rt.set_local_server_internal(Some("http://127.0.0.1:11434".into()), Some("qwen3:8b".into())).expect("accept");
        assert_eq!(snap.default_model, "qwen3:8b");
        assert_eq!(rt.provider_credentials_status().unwrap().active_local_server_url.as_deref(), Some("http://127.0.0.1:11434"));
    }
    #[tokio::test]
    async fn local_ai_answers_from_the_chosen_server_or_the_built_in_model_alone() {
        let tmp = TempDirGuard::new("local-choice");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
        let snap = rt.set_local_server_internal(None, Some("Inkling 2 Mini".into())).expect("built-in");
        assert_eq!((snap.local_server_url, snap.default_model.as_str(), rt.provider_credentials_status().unwrap().active_local_server_url), (None, "Inkling 2 Mini", None));
        let cfg = rt.door_state.config();
        assert_eq!(dispatch_local_loopback(&rt, &cfg, "Inkling 2 Mini", &[], 0, |_| {}).await.failure, Some(ChatTurnFailure::NotSent));
        rt.set_local_server_internal(Some("http://127.0.0.1:11434".into()), Some("qwen3:8b".into())).expect("server");
        drop(rt);
        assert_eq!(CloakRuntime::open_in_dir(data_dir, home_dir).snapshot().local_server_url.as_deref(), Some("http://127.0.0.1:11434"));
    }
    #[tokio::test]
    async fn the_tor_switch_picks_the_sealed_vm_or_the_helper_and_never_both() {
        use cloak_door::{SENDER_FRAME_ANSWER, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame, write_wire_frame};
        use std::sync::atomic::AtomicUsize;
        let (_tmp, rt) = test_rt("sender-route");
        rt.door_state.update_config(|c| c.firewall_snapshot.token_tor = true);
        assert_eq!(rt.ensure_sender_client().await.err().expect("no sender").to_string(), START_CLOAK_WORDS);
        assert!(rt.helper.lock().await.is_none());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                write_wire_frame(&mut s, SENDER_FRAME_TURN, &[]).unwrap();
                if let Some((SENDER_FRAME_REQUEST, _)) = read_wire_frame(&mut s).unwrap() {
                    write_wire_frame(&mut s, SENDER_FRAME_ANSWER, br#"{"ok":{"models":[]}}"#).unwrap();
                }
            }
        });
        let opened = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&opened);
        let vm = Arc::new(SenderSidecarClient::with_opener(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let s = std::net::TcpStream::connect(addr).map_err(|_| cloak_door::cloak_stopped())?;
            Ok(cloak_door::PayConnection { stream: Box::new(s), hang_up: Box::new(|| {}) })
        })));
        rt.composite_upstream.set_vm_sender_client(Some(Arc::clone(&vm)));
        let sender = rt.ensure_sender_client().await.expect("vm sender");
        assert!(Arc::ptr_eq(&sender, &vm));
        sender.list_boundless_models().await.expect("listed");
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert!(rt.helper.lock().await.is_none());
        let helper = Arc::new(SenderSidecarClient::connect_tcp(addr).unwrap());
        *rt.helper.lock().await = Some(Arc::clone(&helper));
        rt.door_state.update_config(|c| c.firewall_snapshot.token_tor = false);
        let sender = rt.ensure_sender_client().await.expect("helper");
        assert!(Arc::ptr_eq(&sender, &helper));
        sender.list_boundless_models().await.expect("listed");
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        for p in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            rt.door_state.update_config(|c| c.set_security_profile(p));
            assert!(rt.helper_sender().await.is_err());
        }
        rt.door_state.update_config(|c| { c.set_security_profile(SecurityProfile::PrivateCloud); c.firewall_snapshot.token_tor = true; });
        assert!(Arc::ptr_eq(&rt.helper_sender().await.expect("helper under PrivateCloud"), &helper));
    }
    #[test]
    fn phase2_rag_indexes_obsidian_notes_searches_and_skips_secrets() {
        let (tmp, rt) = test_rt("rag");
        let notes_dir = tmp.path().join("vault");
        fs::create_dir_all(&notes_dir).unwrap();
        fs::write(notes_dir.join("privacy-architecture.md"), "---\ntitle: Privacy Gateway Design\ntags: [cloak, security]\n---\n\nSee [[Threat Model]] and #local-first.\nCloakDoor enforces fail-closed zero-width secret detection.\n").unwrap();
        fs::write(notes_dir.join(".env"), "OPENAI_API_KEY=sk-proj-secret1234567890123456").unwrap();
        let folder = rt.add_rag_folder_internal(notes_dir.to_str().unwrap()).expect("index");
        assert!(folder.file_count == 1 && folder.chunk_count >= 1 && folder.tag_count >= 2 && folder.wikilink_count >= 1);
        let hits = rt.search_rag_internal("zero-width secret detection", 5).expect("search");
        assert_eq!((hits.len(), hits[0].relative_path.as_str(), hits[0].citation.starts_with('L')), (1, "privacy-architecture.md", true));
        assert!(rt.search_rag_internal("OPENAI_API_KEY", 5).expect("env").is_empty());
        assert!(rt.remove_rag_folder_internal(&folder.id).expect("remove") && rt.list_rag_folders_internal().unwrap().is_empty());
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
            assert!(w.address.starts_with("0x") && w.address.len() == 42);
            assert_eq!(g.export_cloakvault_with_rounds("correct-horse-battery-staple!", &export_file, 100_000).unwrap().entry_count, 1);
        }
        let enc_lossy = String::from_utf8_lossy(&fs::read(data_a.join("credentials.enc")).unwrap()).into_owned();
        assert!(!enc_lossy.contains("near-secret-test-key-0001") && !enc_lossy.contains("venice-secret-test-key-0002"));
        let st = rt_a.provider_credentials_status().unwrap();
        assert!(st.has_near_key && st.has_venice_key);
        let inspected = EncryptedCredentialStore::inspect_cloakvault(&export_file, "correct-horse-battery-staple!").unwrap();
        assert_eq!(inspected.entries.len(), 1);
        let rt_b = CloakRuntime::open_in_dir(data_b, home);
        let imp = rt_b.credentials.lock().unwrap().import_cloakvault(&export_file, "correct-horse-battery-staple!").unwrap();
        assert_eq!((imp.imported_count, imp.wallets.len(), &imp.wallets[0].address), (1, 1, &inspected.entries[0].address));
    }
    #[test]
    fn contract_serializes_canonical_camel_case_json() {
        let (_tmp, rt) = test_rt("json");
        let j = serde_json::to_value(rt.snapshot()).expect("snapshot");
        assert_eq!((&j["securityProfile"], &j["firewallLevel"], &j["doorPort"], &j["defaultRoute"]), (&json!("privateCloud"), &json!("standard"), &json!(8742), &json!("local")));
        assert_eq!((&j["firewallSnapshot"]["rewriteMode"], &j["firewallSnapshot"]["tripwireHud"], &j["firewallSnapshot"]["neuralPiiFailurePolicyIsBlock"]), (&json!("review"), &json!(true), &json!(true)));
        assert_eq!(j["spendPolicy"]["dailyLimitMicroUsd"], 5_000_000);
        let sj = serde_json::to_value(rt.provider_credentials_status().unwrap()).unwrap();
        assert_eq!((&sj["hasNearKey"], &sj["hasVeniceKey"]), (&json!(false), &json!(false)));
    }
    #[tokio::test]
    async fn phase3_wallet_balances_respect_security_profile_and_attach_addresses() {
        let (_tmp, rt) = test_rt("balances");
        let (arc_a, base_a, tempo_a) = {
            let mut c = rt.credentials.lock().unwrap();
            (c.create_wallet(WalletKind::Arc, "Arc Wallet").unwrap().address,
             c.create_wallet(WalletKind::Venice, "Base Wallet").unwrap().address,
             c.create_wallet(WalletKind::Tempo, "Tempo Wallet").unwrap().address)
        };
        let pc = rt.compute_wallet_balances().await.expect("privateCloud");
        assert!(!pc.is_eth_only && pc.total_formatted_usd == "$0.00" && pc.chains.len() == 4);
        assert_eq!((pc.chains[0].id.as_str(), pc.chains[0].address.as_deref()), ("arc", Some(arc_a.as_str())));
        assert_eq!((pc.chains[1].id.as_str(), pc.chains[1].address.as_deref()), ("base", Some(base_a.as_str())));
        assert_eq!((pc.chains[2].id.as_str(), pc.chains[2].address.as_deref()), ("tempo", Some(tempo_a.as_str())));
        assert_eq!(pc.chains[3].id, "ethereum");
        let pj = serde_json::to_value(&pc).expect("serialize");
        assert_eq!((&pj["totalFormattedUsd"], &pj["isEthOnly"], &pj["isLowBalance"], &pj["exceedsBetaGuidance"], &pj["chains"][0]["assetLabel"]), (&json!("$0.00"), &json!(false), &json!(false), &json!(false), &json!("USDC")));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::AnonCloud));
        let anon = rt.compute_wallet_balances().await.expect("anon");
        assert!(anon.is_eth_only && anon.chains.len() == 1 && anon.chains[0].id == "ethereum");
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let local = rt.compute_wallet_balances().await.expect("local");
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
        let exec = BridgeExecuteRequestDto { request_id: "0x11223344556677889900aabbccddeeff".into(), origin: BridgeAsset::ArcUsdc, destination: BridgeAsset::BaseUsdc, amount_text: "5".into(), custom_recipient: None };
        assert!(matches!(rt.execute_chain_bridge_internal(exec).await, Err(AppError::Bridge(_))));
        assert!(rt.list_bridge_transfers_internal().unwrap().is_empty());
    }
    #[test]
    fn phase3_gguf_catalog_and_managed_llama_status_serialize_canonical_contract() {
        let (_tmp, rt) = test_rt("gguf");
        let cat = rt.list_gguf_catalog_internal().expect("scan");
        assert_eq!(cat.models.len(), 8);
        let ids: Vec<&str> = cat.models.iter().map(|m| m.id.as_str()).collect();
        for id in ["qwen3-4b", "inkling-2-mini-2.6", "inkling-mini-cyber-iq4", "inkling-mini-cyber-q6k"] { assert!(ids.contains(&id)); }
        assert_eq!((cat.models.iter().filter(|m| m.role != "specialist").count(), cat.models.iter().filter(|m| m.role == "specialist").count()), (6, 2));
        let cj = serde_json::to_value(&cat).expect("serialize");
        assert!(cj["gpuBackend"].is_string() && cj["modelsDir"].is_string() && cj["llamaServerAvailable"].is_boolean());
        assert_eq!((&cj["models"][0]["recommended"], &cj["models"][0]["hasVisionMmproj"], cj["models"][0]["sha256Prefix"].is_string()), (&json!(true), &json!(true), true));
        let lst = rt.managed_llama_status_dto(rt.managed_llama.status());
        let lj = serde_json::to_value(&lst).expect("serialize");
        assert!(!lst.running && lj["running"] == false && lj["gpuBackend"].is_string() && lj["summary"].is_string());
        assert!(rt.delete_gguf_model_internal("../escape").is_err());
    }
    #[test]
    fn phase3_runtime_status_and_hyperv_vm_enforce_invariants_and_fail_closed() {
        let (_tmp, rt) = test_rt("phase3");
        let st = rt.phase3_runtime_status();
        assert!(st.cover_traffic_locked_on && st.cover_target_count >= 50 && st.hyperv_preflight.nicless_guaranteed && !st.zkapi_ready);
        let sj = serde_json::to_value(&st).expect("serialize");
        assert_eq!((&sj["coverTrafficLockedOn"], &sj["zkapiReady"], &sj["hypervPreflight"]["niclessGuaranteed"], sj["hypervPreflight"]["checks"].is_array()), (&json!(true), &json!(false), &json!(true), true));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        assert!(matches!(rt.start_tor_daemon_internal(), Err(AppError::SecurityProfileBlocked(_))));
        assert!(matches!(rt.start_zkapi_vm_internal(), Err(AppError::SecurityProfileBlocked(_))));
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::PrivateCloud));
        assert!(rt.start_zkapi_vm_internal().is_err());
        let vm = rt.hyperv_supervisor.status();
        assert_eq!((vm.vm_id, vm.stop_reason), (None, Some(cloak_core::control::Reason::PartMissing)));
        assert!(!rt.phase3_runtime_status().vm_stop.expect("refusal").start_again);
    }
    #[test]
    fn stale_tripwire_timeout_cannot_dismiss_newer_live_prompt() {
        let slot = Mutex::new(Some(TripwirePromptEvent {
            id: "prompt-new".into(), app_name: "Claude Code".into(), destination: "Direct Venice".into(),
            secret_kinds: vec!["OpenAI API Key".into()], can_reroute_local: true, timeout_seconds: 8,
        }));
        let (m, newer) = take_matching_tripwire(&slot, "prompt-old").unwrap();
        assert!(m.is_none() && newer);
        let (m, newer) = take_matching_tripwire(&slot, "prompt-new").unwrap();
        assert_eq!((m.expect("match").id.as_str(), newer), ("prompt-new", false));
    }
    #[test]
    fn stop_download_reserves_slot_until_cleanup_and_catalog_reports_active_downloads() {
        let (_tmp, rt) = test_rt("dl-slot");
        let (tx, mut rx) = oneshot::channel();
        rt.downloads.lock().unwrap().insert("qwen3-4b".into(), Some(tx));
        assert_eq!(rt.list_gguf_catalog_internal().unwrap().active_downloads, vec!["qwen3-4b".to_string()]);
        assert!(rt.is_downloading("qwen3-4b"));
        assert!(rt.stop_download("qwen3-4b", DownloadStop::Cancel).unwrap());
        assert_eq!(rx.try_recv().unwrap(), DownloadStop::Cancel);
        assert!(rt.is_downloading("qwen3-4b") && !rt.stop_download("qwen3-4b", DownloadStop::Cancel).unwrap());
    }
    #[test]
    fn linux_wayland_and_nvidia_webkit_dmabuf_guard() {
        assert!(detect_wayland_from_env(Some("wayland"), None) && detect_wayland_from_env(Some("Wayland"), None) && detect_wayland_from_env(Some("x11"), Some("wayland-0")));
        assert!(!detect_wayland_from_env(Some("x11"), None) && !detect_wayland_from_env(None, Some("  ")));
        assert!(should_disable_webkit_dmabuf(true, true, None) && should_disable_webkit_dmabuf(true, true, Some("")));
        assert!(!should_disable_webkit_dmabuf(true, true, Some("0")) && !should_disable_webkit_dmabuf(false, true, None) && !should_disable_webkit_dmabuf(true, false, None));
    }
    #[test]
    fn linux_autostart_desktop_entry_enable_status_disable() {
        let dir = TempDirGuard::new("linux-autostart");
        let (xdg, home, exe) = (dir.path().join("xdg-config"), dir.path().join("home"), Path::new("/usr/bin/regents-cloak"));
        let path = linux_autostart_desktop_path(Some(&xdg), &home);
        assert_eq!(path, xdg.join("autostart/sh.regents.cloak.desktop"));
        assert!(!path.exists() && set_linux_autostart_in(Some(&xdg), &home, exe, true).unwrap() && path.is_file());
        let content = fs::read_to_string(&path).unwrap();
        for needle in ["[Desktop Entry]", "Exec=\"/usr/bin/regents-cloak\" --background", "X-GNOME-Autostart-enabled=true"] { assert!(content.contains(needle)); }
        assert!(!set_linux_autostart_in(Some(&xdg), &home, exe, false).unwrap() && !path.exists());
        assert_eq!(linux_autostart_desktop_path(None, &home), home.join(".config/autostart/sh.regents.cloak.desktop"));
    }
    #[test]
    fn command_wheel_and_os_memory_pressure_evict_idle_leases() {
        assert!(command_wheel_shortcut().is_some());
        let (x, y) = clamped_wheel_origin(1735.0, 1410.0, 464, 464, 1728, 0, 2560, 1415, 12);
        assert!(x >= 1728 + 12 && y + 464 <= 1415 - 12);
        assert_eq!(clamped_wheel_origin(1000.0, 600.0, 464, 464, 0, 0, 1920, 1080, 12), (768, 368));
        let (_tmp, rt) = test_rt("mem-pressure");
        let now = Instant::now();
        rt.memory_governor.acquire_heavy(cloak_core::HeavyModelKind::LocalChat, "qwen3-4b", 5_000_000_000, now);
        rt.memory_governor.release_heavy(cloak_core::HeavyModelKind::LocalChat, now);
        apply_memory_pressure(None, &rt, cloak_core::MemoryPressureLevel::Warning);
        let snap = rt.memory_governor.snapshot();
        assert_eq!(snap.active_heavy, None);
        assert_eq!(snap.pressure_evictions, 1);
        // HeavyLeaseGuard holds `in_flight` across active inference and releases on drop.
        {
            let _guard = HeavyLeaseGuard::acquire(Arc::clone(&rt.memory_governor), cloak_core::HeavyModelKind::Rewriter, "reword-2b", 2_000_000_000);
            let active = rt.memory_governor.snapshot();
            assert_eq!(active.active_heavy, Some(cloak_core::HeavyModelKind::Rewriter));
            // Sweep must NOT evict while in_flight > 0.
            let (evicted, _) = rt.memory_governor.sweep_idle(Instant::now() + Duration::from_secs(600));
            assert_eq!(evicted, None);
        }
        let (evicted, _) = rt.memory_governor.sweep_idle(Instant::now() + Duration::from_secs(600));
        assert_eq!(evicted, Some(cloak_core::HeavyModelKind::Rewriter));
    }
    #[test]
    fn clearnet_gate_blocks_local_only_and_anon_cloud() {
        assert!(require_clearnet_allowed(SecurityProfile::LocalOnly, "Updates").is_err());
        assert!(require_clearnet_allowed(SecurityProfile::AnonCloud, "Updates").is_err());
        assert!(require_clearnet_allowed(SecurityProfile::PrivateCloud, "Updates").is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn quickbar_unix_socket_enforces_owner_only_uid_and_line_cap() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixStream;
        let dir = tempfile::tempdir_in("/tmp").expect("short unix socket dir");
        let sock = dir.path().join("qb.sock");
        let listener = bind_owner_only_unix_socket(&sock).expect("bind owner-only socket");
        let mode = fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Valid command from same UID succeeds.
        let sock_ok = sock.clone();
        let t1 = std::thread::spawn(move || {
            let mut client = UnixStream::connect(&sock_ok).unwrap();
            client.write_all(b"toggle-wheel\n").unwrap();
        });
        let (mut server, _) = listener.accept().unwrap();
        assert_eq!(read_quickbar_command(&mut server).as_deref(), Some("toggle-wheel"));
        t1.join().unwrap();
        // Oversized (> 4 KiB) line is rejected.
        let sock_big = sock.clone();
        let t2 = std::thread::spawn(move || {
            let mut client = UnixStream::connect(&sock_big).unwrap();
            let _ = client.write_all(&vec![b'a'; QUICKBAR_MAX_LINE_BYTES + 64]);
            let _ = client.write_all(b"\n");
        });
        let (mut server, _) = listener.accept().unwrap();
        assert_eq!(read_quickbar_command(&mut server), None);
        t2.join().unwrap();
    }
    #[test]
    fn user_model_overrides_template_parses_custom_gguf_and_diagnostics() {
        let (_tmp, rt) = test_rt("overrides");
        let path = rt.ensure_user_model_overrides_template().expect("create template");
        assert!(path.is_file());
        let gguf_path = rt.data_dir.join("redcat-8b.gguf");
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &4u64.to_le_bytes(), &5u64.to_le_bytes()].concat();
        let ps = |b: &mut Vec<u8>, s: &str| { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); };
        let kv_s = |b: &mut Vec<u8>, k: &str, v: &str| { ps(b, k); b.extend_from_slice(&8u32.to_le_bytes()); ps(b, v); };
        let kv_u = |b: &mut Vec<u8>, k: &str, v: u32| { ps(b, k); b.extend_from_slice(&4u32.to_le_bytes()); b.extend_from_slice(&v.to_le_bytes()); };
        let kv_b = |b: &mut Vec<u8>, k: &str, v: bool| { ps(b, k); b.extend_from_slice(&7u32.to_le_bytes()); b.push(u8::from(v)); };
        kv_s(&mut raw, "general.architecture", "qwen3moe");
        kv_u(&mut raw, "qwen3moe.expert_count", 64);
        kv_u(&mut raw, "qwen3moe.nextn_predict_layers", 2);
        kv_b(&mut raw, "clip.has_vision_encoder", true);
        kv_b(&mut raw, "clip.has_audio_encoder", true);
        fs::write(&gguf_path, &raw).expect("write synthetic gguf");
        let toml = format!(
            "[models.redcat-8b]\ndisplay_name = \"RedCat 8B\"\ngguf_path = \"{}\"\nctx_size = 16384\npinned = true\nunknown_key = 1\n",
            gguf_path.display()
        );
        fs::write(&path, toml).expect("write overrides");
        let rep = rt.user_model_overrides_internal();
        assert_eq!(rep.overrides.len(), 1);
        assert_eq!(rep.diagnostics.len(), 1);
        assert_eq!(rep.diagnostics[0].severity, "warning");
        let enhanced = rt.local_models_enhanced_internal().expect("enhanced catalog");
        assert!(enhanced.recommended_model_ids.len() <= 5);
        assert!(enhanced.pinned_model_ids.contains(&"redcat-8b".to_string()));
        let custom = enhanced.catalog.models.iter().find(|m| m.id == "redcat-8b").expect("custom model present");
        assert!(custom.is_user_override && custom.pinned && custom.installed);
        for badge in ["vision", "audio", "speculative", "moe"] {
            assert!(custom.gguf_capabilities.iter().any(|c| c == badge), "missing badge {badge}");
        }
        let pins = rt.toggle_pin_local_model_internal("qwen3-4b").expect("pin");
        assert!(pins.contains(&"qwen3-4b".to_string()));
        let pins2 = rt.toggle_pin_local_model_internal("qwen3-4b").expect("unpin");
        assert!(!pins2.contains(&"qwen3-4b".to_string()));
    }
    #[test]
    fn encrypted_kv_cache_shreds_and_switches_persistence_mode() {
        let (_tmp, rt) = test_rt("kv-cache");
        assert_eq!(rt.kv_cache_status_internal().mode, "ephemeral");
        { let cache = rt.kv_cache.lock().unwrap(); cache.put("sha-1", b"prefix-a", b"SECRET_KV_TENSOR").expect("put"); }
        assert_eq!(rt.kv_cache_status_internal().entry_count, 1);
        let shredded = rt.shred_kv_cache_internal().expect("shred");
        assert_eq!(shredded, 1);
        assert_eq!(rt.kv_cache_status_internal().entry_count, 0);
        let sealed = rt.set_kv_cache_persistent_internal(true).expect("enable sealed");
        assert_eq!(sealed.mode, "sealed");
        let ephemeral = rt.set_kv_cache_persistent_internal(false).expect("restore ephemeral");
        assert_eq!(ephemeral.mode, "ephemeral");
    }
    #[tokio::test]
    async fn model_update_check_is_strictly_profile_gated() {
        let (_tmp, rt) = test_rt("update-gate");
        for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            rt.door_state.update_config(|c| c.set_security_profile(profile));
            let err = rt.check_local_model_updates_internal("http://127.0.0.1:1").await.unwrap_err();
            assert!(matches!(err, AppError::SecurityProfileBlocked(_)));
        }
    }
    #[test]
    fn mesh_peer_registry_validates_pinning_and_roundtrips() {
        let (_tmp, rt) = test_rt("mesh-peers");
        let mut peer = cloak_door::MeshPeerConfig {
            id: "rig-1".into(), name: "Home GPU".into(), base_url: "http://100.64.0.1:9443".into(),
            spki_sha256_pin: "a".repeat(64), ed25519_pubkey_hex: "b".repeat(64),
            hmac_secret_hex: None, tailscale_host: Some("rig-1.ts.net".into()), enabled: true,
        };
        assert!(rt.mesh_peers.pair(peer.clone()).is_err());
        peer.base_url = "https://rig-1.ts.net:9443".into();
        rt.mesh_peers.pair(peer).expect("pair valid https pinned peer");
        assert_eq!(rt.mesh_peers.list().len(), 1);
        assert!(rt.mesh_peers.unpair("rig-1").expect("unpair"));
        assert!(rt.mesh_peers.list().is_empty());
    }
    #[tokio::test]
    async fn taskmarket_action_enforces_local_only_and_roundtrips_pin_and_prepare() {
        let (_tmp, rt) = test_rt("taskmarket");
        rt.door_state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let snap = run_taskmarket_action(&rt, "update_config", json!({ "securityProfile": "privateCloud", "requireTor": false, "enabled": true })).await.expect("update_config");
        assert_eq!(snap["config"]["securityProfile"], "localOnly");
        assert_eq!(snap["networkGate"]["allowed"], false);
        assert_eq!(snap["capabilities"]["xmtpEnabled"], false);
        assert_eq!(snap["platformIsolation"]["untrustedCommandChecksEnabled"], false);
        let err = run_taskmarket_action(&rt, "browse_tasks", json!({})).await.unwrap_err();
        assert!(matches!(err, AppError::SecurityProfileBlocked(_)));
        let addr = "0x1111111111111111111111111111111111111111";
        let pin = run_taskmarket_action(&rt, "pin_withdrawal", json!({ "chainId": 84532, "address": addr })).await.expect("pin");
        assert_eq!(pin["pinnedAddress"], addr);
        let ver = run_taskmarket_action(&rt, "verify_withdrawal", json!({ "chainId": 84532, "serverReported": addr })).await.expect("verify");
        assert_eq!(ver["verified"], true);
        let op = run_taskmarket_action(&rt, "prepare_op", json!({ "kind": "acceptSubmission", "taskId": "task-42", "workerAddress": addr, "body": {}, "escrowMicroUsd": 250000, "feeCeilingMicroUsd": 10000 })).await.expect("prepare_op");
        assert_eq!(op["phase"], "prepared");
        assert_eq!(op["exactEffect"], cloak_core::ACCEPT_HONEST_EFFECT);
        let appr = run_taskmarket_action(&rt, "approve_op", json!({ "opId": op["opId"], "biometricVerified": true })).await.expect("approve_op");
        assert_eq!(appr["biometricVerified"], true);
        let raw_task = json!({ "id": "tm-99", "title": "Solidity security audit", "description": "Audit vault", "tags": ["security", "solidity"], "rewardMicroUsd": 2000000 });
        let rec = run_taskmarket_action(&rt, "recommend_model", json!({ "rawTask": raw_task, "hostRamGib": 32, "installedModels": ["inkling-mini-cyber-iq4"] })).await.expect("recommend");
        assert_eq!(rec["modelId"], "inkling-mini-cyber-iq4");
        let ws = run_taskmarket_action(&rt, "create_isolated_workspace", json!({ "rawTask": raw_task })).await.expect("workspace");
        assert!(Path::new(ws["briefPath"].as_str().unwrap()).is_file());
        let out = run_taskmarket_action(&rt, "record_outcome", json!({ "taskId": "tm-99", "category": "security", "tags": ["solidity"], "modelId": "inkling-mini-cyber-iq4", "accepted": true, "rating": 95, "netRewardMicroUsd": 2000000, "computeSecs": 600, "winningNotes": "Clean audit" })).await.expect("outcome");
        assert_eq!(out["playbookCount"], 1);
        let mp = run_taskmarket_action(&rt, "match_playbook", json!({ "category": "security", "tags": ["solidity"] })).await.expect("match");
        assert_eq!(mp["matches"].as_array().unwrap().len(), 1);
        let exp = run_taskmarket_action(&rt, "export_lora_jsonl", json!({})).await.expect("export");
        assert_eq!(exp["exportedCount"], 1);
        let w = run_taskmarket_action(&rt, "create_wallet", json!({})).await.expect("create_wallet");
        let w2 = run_taskmarket_action(&rt, "create_wallet", json!({})).await.expect("create_wallet idempotent");
        let w_addr = w["walletAddress"].as_str().expect("walletAddress");
        assert_eq!(w2["walletAddress"].as_str(), Some(w_addr));
        assert_eq!((w["configured"].as_bool(), w["keyStoredInVault"].as_bool()), (Some(true), Some(true)));
        assert!(w_addr.starts_with("0x") && w_addr.len() == 42 && w_addr[2..].chars().all(|c| c.is_ascii_hexdigit()));
        assert!(w.get("privateKey").is_none() && w.get("privateKeyHex").is_none() && !w.to_string().contains("privateKey"));
        let signer = cloak_core::TaskmarketController::open(rt.data_dir.clone()).unwrap().load_vault_signer().unwrap().expect("vault signer");
        assert_eq!(cloak_core::PaymentSigner::payer_address(&signer), w_addr);
        assert!(run_taskmarket_action(&rt, "wallet_balance", json!({ "walletAddress": addr })).await.is_err());
        let snap2 = run_taskmarket_action(&rt, "snapshot", json!({})).await.expect("snapshot");
        assert_eq!((snap2["operations"].as_array().unwrap().len(), snap2["playbookCount"].as_u64().unwrap()), (1, 1));
        assert_eq!((snap2["walletStatus"]["keyStoredInVault"].as_bool(), snap2["walletStatus"]["walletAddress"].as_str()), (Some(true), Some(w_addr)));
    }
}
