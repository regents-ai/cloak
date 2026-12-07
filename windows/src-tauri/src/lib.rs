mod agent_tasks;
mod chat_history;
mod clipboard_guard;
mod control;
mod cover_traffic;
mod diagnostics;
mod expiry_care;
mod funds;
mod guest_tor;
mod library;
mod local_memory;
mod login_item;
mod memory;
mod near_traces;
mod offline_data;
mod parity_070;
mod phone_companion;
mod pins;
mod recipes;
mod regents_account;
mod rewording;
mod session_log;
mod library_agent;
mod workspace_agent;
mod workspace_voice;
mod workspace_translation;
mod workspace_media;
mod read_aloud;
mod supertonic;
mod attachments;
pub mod contract;
mod media_transcript;
mod picture_text;
mod shielded_hw;
mod shielded_phase3;
mod shielded_wallet;
mod trust_proofs;
mod wallet_vault;
mod websites;
#[cfg(windows)]
mod win_registry;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::{
    AgentAutoWirer, ArcBridgeJournal, BAD_QUOTE_WORDS, BridgeAsset, BridgeExecutionKind,
    BridgeTransferJournal,
    BridgeTransferRecord, ChainBalanceInputs, ChainBalanceSummary, CloakConfig,
    CloudSpendSummary, ConnectedAppPolicy, ConnectedAppRecord, CoverTrafficPolicy,
    CrossRailBridgePolicy, CrossRailBridgeViolation, DEFAULT_DOOR_PORT, EncryptedCredentialStore,
    HyperVGuestConfig, HyperVGuestSupervisor, LocalFolderRagIndex, LocalToolDetector, ModelError,
    PlatformKind, PrivacyShield, PrivacyShieldError, PrivacyShieldPolicy, RagWatcher, RedactionMap,
    RelayBridgeQuote, ScrubEngine, SecretStore, SpendLedger, SpendPolicyPatch as CoreSpendPatch,
    StreamingUnscrubber, TorManager, WalletKind, default_models_dir,
    delete_model_files, detect_system_memory_gib, download_files, export_spend_receipts_csv,
    export_spend_receipts_json, find_curated_model, format_diem, format_micro_usd,
    generate_app_api_key, inspect_adapter_on_disk, inspect_model_on_disk, is_safe_model_id,
    is_valid_evm_address, is_valid_relay_request_id, scan_installed_models, storage,
    summarize_spend_receipts, verify_adapter, write_owner_only_atomically, ModelFileSpec,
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
    WebviewWindowBuilder, WindowEvent,
    ipc::Channel,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;
use thiserror::Error;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use crate::contract::{
    ActivityEntryDto, AppRulesDto, AppStateSnapshot, BridgeExecuteRequestDto, BridgeQuoteDto,
    BridgeQuoteRequestDto, BridgeTransferRecordDto, ChainBalanceSummaryDto, ChainWalletAddresses,
    ChatAttachment, ChatAttachmentKind, ChatHistoryMessage, ChatRole, ChatTurnFailure,
    ChatTurnRequest, ChatTurnResponse, ChatTurnReviewDto, CloudSpendExportResultDto,
    ConnectedAppDto, CreatedAppResponse,
    DetectedCodingTool, DiscoveredLocalServerDto, DoorConnectionCheck, DoorRefusalDto, DoorRoute,
    DoorStateDto, FirewallLevel,
    FirewallPreset, FirewallRewriteMode, FirewallRulePatch, FreeMemory, GgufCatalogSnapshotDto,
    GgufModelStatusDto, ManagedLlamaStatusDto, ModelDownloadProgressEvent, ModelStopDto,
    NearAttestationResultDto, NearSignatureDto, NeuralPiiStatusSnapshot, Phase3RuntimeStatusDto,
    ProjectProfileDto,
    ProjectProfileInputDto, ProofFreshness, ProviderCredentialsStatusDto, RagCitationDto,
    RagFolderDto, RagHitDto, RagIndexSize, ResponseEffort, ReviewMessageDto, ScrubPreviewResult,
    SecurityProfile, SentRequestDto, SmartPrivatePreset, SmartPrivateSuggestionDto, SpendPolicyDto,
    SpendPolicyPatch, SpendSnapshot, TripwireDecision, TripwirePromptEvent, TurnWording,
    UnfilteredAdapterDto, VaultExportResultDto, VaultImportResultDto, VaultInspectResultDto,
    VaultWalletDto, VaultWalletKind, VeniceConnectionCheckDto, VenicePays, WireOutcome,
    normalize_bridge_status, parse_network_id, takes_response_effort,
};
use crate::control::{Control, Part};

/// Event emitted whenever runtime state changes (e.g., from System Tray, Door startup, or HUD).
const EVENT_STATE_CHANGED: &str = "cloak://state-changed";
/// Event emitted to the non-activating Tripwire HUD window with prompt metadata.
const EVENT_TRIPWIRE_PROMPT: &str = "cloak://tripwire-prompt";
/// Event emitted during GGUF model download & SHA-256 verification.
const EVENT_MODEL_DOWNLOAD_PROGRESS: &str = "cloak://model-download-progress";
/// Event emitted with a cloud Chat turn's `SentRequestDto` just before it goes to the provider.
const EVENT_CHAT_OUTGOING: &str = "cloak://chat-outgoing";
/// Event emitted to the main window with text the Quick Bar opens in Chat (`open_chat_with_draft`).
const EVENT_CHAT_COMPOSE: &str = "cloak://chat-compose";
/// Event emitted to the main window with the provider a new chat opens on (`open_new_chat`).
const EVENT_CHAT_NEW: &str = "cloak://chat-new";
/// Event emitted to the main window with the screen a tray item opens (`open_screen`).
const EVENT_OPEN_SCREEN: &str = "cloak://open-screen";
/// Event emitted after Tor or the Sealed VM starts or stops, from Private Cloud, the tray or
/// `cloak`; Private Cloud reads both again.
const EVENT_TOR_CHANGED: &str = "cloak://tor-changed";
/// Event emitted to the Quick Bar after Alt+Space or the tray hides it; it stops and clears.
const EVENT_QUICKBAR_HIDDEN: &str = "cloak://quickbar-hidden";
/// Cap on in-app Chat / Tripwire activity entries merged with `DoorState` receipts.
const MAX_UI_ACTIVITY_ENTRIES: usize = 100;
/// Maximum RAG context characters injected into a Chat turn.
const MAX_RAG_CONTEXT_CHARS: usize = 4_000;
/// Maximum characters of earlier conversation messages sent with a Chat turn.
const MAX_CHAT_HISTORY_CHARS: usize = 24_000;
/// The notification-area icon whose menu is rebuilt when what it shows changes.
const TRAY_ID: &str = "cloak-tray";
/// Techtree's Skills service, opened by the tray's "Improve a Skill" (the Mac's `SkillPilotLink`).
const SKILL_PILOT_URL: &str = "https://regents.sh/techtree/services/skills";
/// A tray click this soon after the tray panel hid on losing focus leaves it hidden: pressing
/// the tray icon takes the focus first, so the press that closes the panel must not reopen it.
const TRAY_PANEL_REOPEN_DELAY: Duration = Duration::from_millis(300);
/// The lowest port the door may move to; the highest is 65535 (the Mac's `AppSettings.doorPorts`).
const MIN_DOOR_PORT: u16 = 1024;
/// Said when a model server off this PC is chosen for Local AI.
const LOCAL_ONLY_WORDS: &str = "Cloak only works with model servers on this PC. Pick another one.";
/// Said when "Route through Tor" is on and Cloak is not running, so nothing
/// was sent (`RemoteStop.unreachable`, `WalletView.swift:1743`).
const START_CLOAK_WORDS: &str = "Start Cloak, then try again.";

/// A refusal or failure, said to the person in its own plain words.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("Cloak needs to restart. Quit Cloak, then open it again.")]
    StateLock,
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    SecurityProfileBlocked(String),
    #[error("{0}")]
    Storage(String),
    #[error("{0}")]
    AgentWire(String),
    #[error("{0}")]
    Rag(String),
    #[error("{0}")]
    Vault(String),
    #[error("{0}")]
    Bridge(String),
    #[error("{0}")]
    Model(String),
    #[error("{0}")]
    Runtime(String),
    #[error("Cloak couldn't open that window. Try again.")]
    Window,
}

/// Work handed to another thread that panicked or was cancelled before it finished.
impl From<tokio::task::JoinError> for AppError {
    fn from(_: tokio::task::JoinError) -> Self {
        Self::Runtime("Cloak was interrupted. Try again.".to_string())
    }
}

/// A window that wouldn't show, hide or take a message.
impl From<tauri::Error> for AppError {
    fn from(_: tauri::Error) -> Self {
        Self::Window
    }
}

/// A failure's words for the screen. Its detail goes to this session's log, which stays on
/// this PC.
fn logged<E: std::fmt::Debug + std::fmt::Display>(
    part: &'static str,
    kind: fn(String) -> AppError,
) -> impl Fn(E) -> AppError {
    move |error| {
        session_log::note(part, format!("{error:?}"));
        kind(error.to_string())
    }
}

/// Writes what lies under a shared core failure to this session's log; its words stay
/// for the screen.
fn note_failure(part: &'static str, failure: &cloak_door::DoorFailure) {
    session_log::note(
        part,
        match failure.detail.as_str() {
            "" => failure.code.to_string(),
            detail => format!("{}: {detail}", failure.code),
        },
    );
}

/// cloak-near once it matches its pin, as the Mac checks it before each start
/// (`Near.swift`). A helper refused here stops as a missing or changed part.
async fn near_client() -> Result<NearSidecarClient, cloak_door::DoorFailure> {
    let (reason, detail) = match pins::checked(pins::NEAR, locate_near_sidecar()).await {
        Ok(helper) => return Ok(NearSidecarClient::new(helper)),
        Err(failure) => failure,
    };
    let code = match reason {
        cloak_core::control::Reason::PartChanged => "near_sidecar_changed",
        _ => "near_sidecar_missing",
    };
    let status = reqwest::StatusCode::SERVICE_UNAVAILABLE;
    Err(cloak_door::DoorFailure::new(status, code, reason.to_string()).with_detail(detail))
}

/// The payment helper on this PC, which goes direct, once it has started.
type Helper = Arc<tokio::sync::Mutex<Option<Arc<SenderSidecarClient>>>>;

/// The helper on this PC, started first if it is not running and only once it matches its
/// pin, as the Mac starts its own (`DirectSender.ensureRunning`, `DirectSender.swift:55`).
/// One start at a time; a helper refused or not started has sent nothing.
async fn start_helper(
    helper: Helper,
    data_dir: PathBuf,
) -> Result<Arc<SenderSidecarClient>, cloak_door::DoorFailure> {
    let mut running = helper.lock().await;
    if let Some(started) = running.as_ref() {
        return Ok(Arc::clone(started));
    }
    let unavailable = |words: String| {
        let status = reqwest::StatusCode::SERVICE_UNAVAILABLE;
        cloak_door::DoorFailure::new(status, "sender_sidecar_unavailable", words)
    };
    let started = async {
        let path = pins::checked(pins::SENDER, locate_sender_sidecar())
            .await
            .map_err(|(reason, detail)| unavailable(reason.to_string()).with_detail(detail))?;
        tokio::task::spawn_blocking(move || SenderSidecarClient::spawn(&path, &data_dir))
            .await
            .map_err(|_| unavailable("Cloak was interrupted. Try again.".to_string()))?
    }
    .await
    .inspect_err(|stop| note_failure("payment", stop))?;
    let started = Arc::new(started);
    *running = Some(Arc::clone(&started));
    Ok(started)
}

/// Fixed words for the screen in place of a failure that has none for a person. The
/// failure goes to this session's log.
fn noted<E: std::fmt::Debug>(part: &'static str, words: &'static str) -> impl Fn(E) -> String {
    move |error| {
        session_log::note(part, format!("{error:?}"));
        words.to_string()
    }
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

/// Cached validated Relay.link bridge quote bound to its exact recipient and amount until executed.
#[derive(Debug, Clone)]
struct CachedBridgeQuote {
    origin: BridgeAsset,
    destination: BridgeAsset,
    recipient: String,
    quote: RelayBridgeQuote,
    fee_usd: String,
    amount_micros: Option<u64>,
}

/// Shared desktop runtime backed directly by `cloak-core` and a live `cloak-door` server.
pub struct CloakRuntime {
    data_dir: PathBuf,
    home_dir: PathBuf,
    door_state: DoorState,
    local_upstream: Arc<LoopbackUpstreamAdapter>,
    composite_upstream: Arc<CompositeUpstreamAdapter>,
    credentials: Arc<Mutex<EncryptedCredentialStore>>,
    rag_index: Arc<Mutex<LocalFolderRagIndex>>,
    rag_watcher: Mutex<Option<RagWatcher>>,
    bridge_journal: Mutex<BridgeTransferJournal>,
    cached_bridge_quotes: Mutex<HashMap<String, CachedBridgeQuote>>,
    bridge_fee_cache: Mutex<HashMap<String, String>>,
    /// Arc bridges kept across restarts: Gateway transfers and CCTP V2 burns
    /// waiting for their mint (the Mac's `ArcBridgeJournal`).
    arc_bridge_journal: Mutex<ArcBridgeJournal>,
    /// Circle's last attestation of each kept burn, by lowercase burn hash
    /// (the Mac's `PendingCCTPBurn.attestation`, in memory only).
    cctp_attestations: Mutex<HashMap<String, CircleCctpAttestation>>,
    managed_llama: Arc<ManagedLlamaRuntime>,
    /// The rewording model's own llama-server and the rewrites under way.
    rewording: rewording::Rewording,
    tor_manager: Arc<TorManager>,
    hyperv_supervisor: Arc<HyperVGuestSupervisor>,
    /// The payment helper on this PC, which goes direct: started on the
    /// first request that needs it, from Cloak's window or a connected app.
    helper: Helper,
    zkapi_client: Mutex<Option<Arc<ZkApiClient>>>,
    /// How the door for connected apps stands, as `turn_door` last left it.
    door: Mutex<DoorStateDto>,
    door_server: tokio::sync::Mutex<Option<DoorServer>>,
    /// Wakes the door's keeper when a setting or a connected app its rule reads changes,
    /// or Try Again is pressed.
    door_nudge: tokio::sync::Notify,
    persisted_apps: Mutex<Vec<ConnectedAppRecord>>,
    tool_app_links: Mutex<HashMap<String, Uuid>>,
    ui_activity: Mutex<Vec<ActivityEntryDto>>,
    active_tripwire: Mutex<Option<TripwirePromptEvent>>,
    workspace_runs: recipes::WorkspaceRuns,
    /// The owner's agent tasks in Chat, and the guest door their model requests use.
    agent_tasks: agent_tasks::AgentTasks,
    /// The Sealed VM's Tor port, its one way out.
    guest_tor: guest_tor::GuestTor,
    /// Chat turns being answered, by turn id, each with the switch `stop_chat_turn` sets.
    chat_turns: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
    /// Each chat's Tor identity, by chat id, with the provider of Venice and
    /// Boundless it last went to (the Mac's `Chat.identities`, in memory only).
    chat_identities: Mutex<HashMap<String, (DoorRoute, String)>>,
    /// Model downloads under way, by model id, each with the way Pause or Cancel ends it.
    /// `None` means a stop was signalled and the download task is finishing cleanup.
    downloads: Mutex<HashMap<String, Option<oneshot::Sender<DownloadStop>>>>,
    /// Why the last start of a downloaded model stopped before it ran, with its fix.
    model_stop: Mutex<Option<ModelStopDto>>,
    /// Why the Quick Bar shortcut last chosen is not the one working, naming what still is
    /// (the Mac's `QuickPrompt.refusal`).
    quick_bar_refusal: Mutex<Option<String>>,
    /// The version the last automatic update check found.
    update_found: Mutex<Option<String>>,
    /// What Trust & Proofs knows in this session: the NEAR checks that passed and the
    /// redacted receipt of each cloud turn.
    trust_state: trust_proofs::TrustState,
    /// Wakes the expiry guard when the automatic withdrawal's switch or the kept deposit
    /// expiry changes.
    expiry_nudge: tokio::sync::Notify,
    /// macOS 0.7.0 parity stores & host Local Context API / MCP backend.
    parity: Arc<parity_070::Parity070State>,
    /// On-device neural PII detector (`NewmeanPII`, Apache-2.0, `docs/windows-plan.md` rows 22 & 42).
    pub(crate) neural_pii: Arc<cloak_core::NeuralPiiManager>,
    /// Offline neural read-aloud voice (`Supertone/supertonic-3` ONNX, `docs/windows-plan.md` row 36).
    pub(crate) supertonic_voice: Arc<supertonic::SupertonicVoiceManager>,
    /// Tracks the last verified Windows scheduled expiry-reminder sync for Trust & Proofs.
    expiry_schedule: expiry_care::ExpiryScheduleTracker,
    /// Optional Privy QR / PKCE Regents Account connection (All modes only, OS-sealed token).
    pub(crate) regents_account: regents_account::RegentsAccountRuntime,
    /// Regents iOS 3.0 Companion (`cloak-handoff` v2) supervisor for Windows & Linux.
    pub(crate) phone_companion: Arc<phone_companion::PhoneCompanionRuntime>,
    /// Serializes all Tempo channel/voucher/bridge/withdraw operations across Chat, Connected Apps,
    /// Funds, and Bridges so `tempo-deposit.json` and nonces never collide (`C3-Win`).
    pub(crate) tempo_gate: Arc<tokio::sync::Mutex<()>>,
    /// Serializes wallet-backed Surplus x402 turns, probes, and Permit2 approvals (`C6-Win`).
    pub(crate) surplus_gate: Arc<tokio::sync::Mutex<()>>,
    /// Prevents concurrent / double-click Venice x402 credit top-ups (`C7-Win`).
    pub(crate) venice_top_up_gate: Arc<tokio::sync::Mutex<()>>,
}

/// How a model download under way is ended before it finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadStop {
    /// Keeps what has downloaded so far; Download continues from it.
    Pause,
    /// Deletes what has downloaded so far.
    Cancel,
}

impl CloakRuntime {
    /// Opens persistent Cloak state in the platform's default owner-only app data directory.
    pub fn open_default() -> Self {
        let data_dir = storage::default_data_dir();
        let home_dir = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
        Self::open_in_dir(data_dir, home_dir)
    }

    /// Opens persistent Cloak state rooted at explicit `data_dir` and `home_dir`
    /// (also used by isolated integration tests).
    pub fn open_in_dir(data_dir: PathBuf, home_dir: PathBuf) -> Self {
        let _ = storage::make_owner_only_dir(&data_dir);
        let config_path = data_dir.join("config.json");
        let ledger_path = data_dir.join("spend-ledger.json");
        let apps_path = data_dir.join("connected-apps.json");
        let credentials_path = data_dir.join("credentials.enc");
        let rag_db_path = data_dir.join("local-rag.sqlite3");

        let mut config = CloakConfig::load_or_default(&config_path);
        enforce_core_profile_invariants(&mut config);

        let valid_local_url = config
            .local_server_url
            .clone()
            .filter(|u| is_loopback_url(u));
        let local_upstream = Arc::new(
            LoopbackUpstreamAdapter::new(valid_local_url)
                .expect("validated loopback local_server_url"),
        );

        let secret_store = SecretStore::new(&data_dir);
        let credentials_store = EncryptedCredentialStore::open(&credentials_path, secret_store)
            .unwrap_or_else(|err| {
                session_log::note("app", format!("could not open the saved keys: {err}"));
                // Keep a safe in-directory handle without overwriting an unreadable file.
                let fallback_path = data_dir.join("credentials.recovery.enc");
                EncryptedCredentialStore::open(&fallback_path, SecretStore::new(&data_dir))
                    .unwrap_or_else(|fallback_err| {
                        session_log::note(
                            "app",
                            format!("could not open recovery key store: {fallback_err}"),
                        );
                        let fresh_path =
                            data_dir.join(format!("credentials.recovery.{}.enc", Uuid::new_v4()));
                        EncryptedCredentialStore::open(&fresh_path, SecretStore::new(&data_dir))
                            .unwrap_or_else(|_| {
                                EncryptedCredentialStore::open(
                                    std::env::temp_dir()
                                        .join(format!("cloak-credentials-{}.enc", Uuid::new_v4())),
                                    SecretStore::new(&data_dir),
                                )
                                .expect("initialize fallback credential store")
                            })
                    })
            });
        let credentials = Arc::new(Mutex::new(credentials_store));

        let tempo_deposit_path = data_dir.join("wallet").join("tempo-deposit.json");
        let tempo_gate = Arc::new(tokio::sync::Mutex::new(()));
        let surplus_gate = Arc::new(tokio::sync::Mutex::new(()));
        let venice_top_up_gate = Arc::new(tokio::sync::Mutex::new(()));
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
            CompositeUpstreamAdapter::new(
                Arc::clone(&local_upstream),
                Arc::clone(&credentials),
                Arc::clone(&cloud_settings),
            )
            .with_near_client(Arc::new(|| Box::pin(near_client())))
            .with_cloak_tor(Arc::new(move || door_tor.socks_addr()))
            .with_helper_sender(Arc::new(move || {
                Box::pin(start_helper(Arc::clone(&door_helper), helper_dir.clone()))
            }))
            .with_tempo_deposit_path(Some(tempo_deposit_path))
            .with_tempo_gate(Arc::clone(&tempo_gate))
            .with_surplus_gate(Arc::clone(&surplus_gate)),
        );

        let spend_ledger = SpendLedger::open(Some(ledger_path), 200);
        let door_state = DoorState::new(config, spend_ledger, composite_upstream.clone());
        {
            let reader_door = door_state.clone();
            let writer_door = door_state.clone();
            let writer_config_path = config_path.clone();
            composite_upstream.set_surplus_guard_hooks(
                Arc::new(move || reader_door.config().surplus_uncertain_payment),
                Arc::new(move |next_guard| {
                    let updated = writer_door.update_config(|c| {
                        c.surplus_uncertain_payment = next_guard;
                    });
                    updated
                        .save(&writer_config_path)
                        .map_err(|e| e.to_string())
                }),
            );
        }

        let loaded_apps: Vec<ConnectedAppRecord> = fs::read(&apps_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        for rec in &loaded_apps {
            door_state.insert_app_record(rec.clone());
        }

        let rag_index_inner = LocalFolderRagIndex::open(&rag_db_path).unwrap_or_else(|err| {
            session_log::note("folders", format!("could not open the folder index, so it is kept in memory until Cloak closes: {err}"));
            LocalFolderRagIndex::in_memory().expect("open in-memory SQLite RAG index")
        });
        let existing_folders = rag_index_inner.list_folders().unwrap_or_default();
        let rag_index = Arc::new(Mutex::new(rag_index_inner));

        // Background channel + debounced reindex worker so OS file-watcher events never block.
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rag_for_worker = Arc::clone(&rag_index);
        std::thread::Builder::new()
            .name("cloak-rag-watcher".to_string())
            .spawn(move || {
                while let Ok(first_id) = rx.recv() {
                    let mut pending = HashSet::new();
                    pending.insert(first_id);
                    // Short debounce window coalescing bursts of editor writes.
                    while let Ok(more_id) = rx.recv_timeout(Duration::from_millis(350)) {
                        pending.insert(more_id);
                    }
                    for folder_id in pending {
                        if let Ok(mut idx) = rag_for_worker.lock() {
                            let _ = idx.reindex_folder(&folder_id);
                        }
                    }
                }
            })
            .ok();

        let rag_watcher = match RagWatcher::new(move |folder_id, _changed_path| {
            let _ = tx.send(folder_id);
        }) {
            Ok(mut watcher) => {
                for folder in existing_folders {
                    let _ = watcher.watch_folder(&folder.id, Path::new(&folder.path));
                }
                Some(watcher)
            }
            Err(err) => {
                session_log::note("folders", format!("could not watch the approved folders for changes: {err}"));
                None
            }
        };

        let bridge_journal = BridgeTransferJournal::in_data_dir(&data_dir);
        let arc_bridge_journal = ArcBridgeJournal::in_data_dir(&data_dir);
        let managed_llama = Arc::new(ManagedLlamaRuntime::new());
        let hyperv_supervisor = Arc::new(HyperVGuestSupervisor::new(&data_dir));
        let parity = Arc::new(parity_070::Parity070State::open(&data_dir));
        let neural_pii = Arc::new(cloak_core::NeuralPiiManager::new(
            data_dir.join("models").join("newmean-pii"),
        ));
        let supertonic_voice = Arc::new(supertonic::SupertonicVoiceManager::new(
            data_dir.join("models").join("supertonic-3"),
        ));
        let regents_account = regents_account::RegentsAccountRuntime::open(&data_dir);
        let phone_companion = Arc::new(phone_companion::PhoneCompanionRuntime::open(&data_dir));
        door_state.set_neural_pii(Arc::clone(&neural_pii) as Arc<dyn cloak_core::NeuralSpanDetector>);
        if door_state.config().neural_pii && neural_pii.is_installed_on_disk() {
            let loader = Arc::clone(&neural_pii);
            std::thread::Builder::new()
                .name("cloak-neural-pii-load".to_string())
                .spawn(move || {
                    let _ = loader.refresh_install_state(true);
                })
                .ok();
        }
        door_state.set_context_backend(Arc::new(parity_070::TauriContextBackend::new(
            Arc::clone(&parity),
            door_state.clone(),
            Arc::clone(&rag_index),
        )));

        Self {
            data_dir,
            home_dir,
            door_state,
            local_upstream,
            composite_upstream,
            credentials,
            rag_index,
            rag_watcher: Mutex::new(rag_watcher),
            bridge_journal: Mutex::new(bridge_journal),
            cached_bridge_quotes: Mutex::new(HashMap::new()),
            bridge_fee_cache: Mutex::new(HashMap::new()),
            arc_bridge_journal: Mutex::new(arc_bridge_journal),
            cctp_attestations: Mutex::new(HashMap::new()),
            managed_llama,
            rewording: rewording::Rewording::default(),
            tor_manager,
            hyperv_supervisor,
            helper,
            zkapi_client: Mutex::new(None),
            door: Mutex::new(DoorStateDto::Closed),
            door_server: tokio::sync::Mutex::new(None),
            door_nudge: tokio::sync::Notify::new(),
            persisted_apps: Mutex::new(loaded_apps),
            tool_app_links: Mutex::new(HashMap::new()),
            ui_activity: Mutex::new(Vec::new()),
            active_tripwire: Mutex::new(None),
            workspace_runs: recipes::WorkspaceRuns::default(),
            agent_tasks: agent_tasks::AgentTasks::default(),
            guest_tor: guest_tor::GuestTor::default(),
            chat_turns: Mutex::new(HashMap::new()),
            chat_identities: Mutex::new(HashMap::new()),
            downloads: Mutex::new(HashMap::new()),
            model_stop: Mutex::new(None),
            quick_bar_refusal: Mutex::new(None),
            update_found: Mutex::new(None),
            trust_state: trust_proofs::TrustState::default(),
            expiry_nudge: tokio::sync::Notify::new(),
            parity,
            neural_pii,
            supertonic_voice,
            expiry_schedule: expiry_care::ExpiryScheduleTracker::default(),
            regents_account,
            phone_companion,
            tempo_gate,
            surplus_gate,
            venice_top_up_gate,
        }
    }

    fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.json")
    }

    fn apps_path(&self) -> PathBuf {
        self.data_dir.join("connected-apps.json")
    }

    fn backups_dir(&self) -> PathBuf {
        self.data_dir.join("agent-backups")
    }

    fn tempo_deposit_path(&self) -> PathBuf {
        self.data_dir.join("wallet").join("tempo-deposit.json")
    }

    /// The Boundless deposit as the sender last reported it; its `null` means
    /// there is none.
    fn load_tempo_deposit(&self) -> Option<Value> {
        let bytes = fs::read(self.tempo_deposit_path()).ok()?;
        serde_json::from_slice(&bytes).ok().filter(|deposit: &Value| !deposit.is_null())
    }

    /// Forgets the Boundless deposit once the network shows it closed, only
    /// if it is still `previous`, so a deposit a chat has just opened stays
    /// (`DepositStore.forgetIfUnchanged`).
    fn forget_tempo_deposit_if_unchanged(&self, previous: &Value) {
        if self.load_tempo_deposit().as_ref() == Some(previous) {
            let _ = storage::write_owner_only_atomically(&self.tempo_deposit_path(), b"null");
        }
    }

    /// The chat's Tor identity for a turn to `route`, Venice, Boundless or
    /// zkAPI: 32 random bytes as hex, made the first time and made anew when
    /// the chat last went to another of them (`Chat.identity(of:)`,
    /// `lastTokenProvider`, `Chat.swift:2187`).
    fn chat_identity(&self, chat: &str, route: DoorRoute) -> Result<String, AppError> {
        let mut identities = self.chat_identities.lock().map_err(|_| AppError::StateLock)?;
        let kept = identities
            .entry(chat.to_string())
            .or_insert_with(|| (route, fresh_64_hex_identity()));
        if kept.0 != route {
            *kept = (route, fresh_64_hex_identity());
        }
        Ok(kept.1.clone())
    }

    /// Forgets the chat's Tor identity: the chat is gone, or a stop calls for
    /// a fresh circuit on the next send (`shouldRotateTorIdentity`).
    fn forget_chat_identity(&self, chat: &str) {
        if let Ok(mut identities) = self.chat_identities.lock() {
            identities.remove(chat);
        }
    }

    fn current_zkapi_client(&self) -> Option<Arc<ZkApiClient>> {
        self.zkapi_client.lock().ok().and_then(|g| g.clone())
    }

    fn set_zkapi_client(&self, client: Option<Arc<ZkApiClient>>) {
        self.composite_upstream.set_zkapi_client(client.clone());
        if let Ok(mut guard) = self.zkapi_client.lock() {
            *guard = client;
        }
    }

    /// The Sealed VM's sender on port 8020, there while Cloak runs.
    fn vm_sender(&self) -> Option<Arc<SenderSidecarClient>> {
        self.composite_upstream.vm_sender_client()
    }

    async fn invalidate_sender_client(&self) {
        let mut guard = self.helper.lock().await;
        *guard = None;
    }

    /// The sender for a Venice or Boundless request, as "Route through Tor"
    /// says. With it on, the Sealed VM's, and nothing is sent while Cloak is
    /// stopped (`Wallet.canConnect`, `RemoteStop.unreachable`). With it off,
    /// the helper on this PC.
    async fn ensure_sender_client(&self) -> Result<Arc<SenderSidecarClient>, AppError> {
        if self.door_state.config().firewall_snapshot.token_tor {
            return self
                .vm_sender()
                .ok_or_else(|| AppError::Runtime(START_CLOAK_WORDS.to_string()));
        }
        self.helper_sender().await
    }

    /// The helper on this PC, started on first use, which goes direct. Only permitted
    /// under `SecurityProfile::PrivateCloud` (fail-closed under `LocalOnly` and `AnonCloud`).
    async fn helper_sender(&self) -> Result<Arc<SenderSidecarClient>, AppError> {
        let profile = self.door_state.config().security_profile();
        if profile != cloak_core::SecurityProfile::PrivateCloud {
            return Err(AppError::SecurityProfileBlocked(
                "Set Allowed connections to Cloud allowed to use this wallet.".to_string(),
            ));
        }
        start_helper(Arc::clone(&self.helper), self.data_dir.clone())
            .await
            .map_err(|stop| AppError::Runtime(stop.message))
    }

    fn shutdown_subprocesses(&self) {
        let _ = self.managed_llama.stop();
        self.rewording.close();
        self.set_zkapi_client(None);
        self.composite_upstream.set_vm_sender_client(None);
        self.agent_tasks.vm_stopped();
        self.guest_tor.vm_stopped();
        let _ = self.hyperv_supervisor.stop();
        let _ = self.tor_manager.stop();
        self.phone_companion.shutdown();
        if let Ok(mut guard) = self.helper.try_lock() {
            *guard = None;
        }
        shutdown_near_helper();
    }

    /// The port chosen for the door, which it listens on while open.
    pub fn door_port(&self) -> u16 {
        self.door_state.config().door_port
    }

    /// How the door for connected apps stands now.
    pub fn door(&self) -> DoorStateDto {
        *self.door.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save_config_and_sync(&self, cfg: &CloakConfig) -> Result<(), AppError> {
        self.workspace_runs.invalidate();
        self.composite_upstream.sync_from_config(cfg);
        self.door_nudge.notify_one();
        cfg.save(&self.config_path()).map_err(|_| {
            AppError::Storage("Couldn't save your settings. Check free space, then try again.".to_string())
        })
    }

    fn save_apps_snapshot(&self, apps: &[ConnectedAppRecord]) -> Result<(), AppError> {
        const UNSAVED: &str = "Couldn't save your connected apps. Check free space, then try again.";
        let bytes = serde_json::to_vec_pretty(apps)
            .map_err(|_| AppError::Storage(UNSAVED.to_string()))?;
        storage::write_owner_only_atomically(&self.apps_path(), &bytes)
            .map_err(|_| AppError::Storage(UNSAVED.to_string()))
    }

    /// Whether the door opens while the Sealed VM is stopped: the security profile allows no
    /// cloud, or the default route or a connected app that isn't paused, by its own route or
    /// one of its alternatives, is one the profile allows and that needs no Sealed VM: Local,
    /// NEAR with its Tor switch off, or Venice with "Tor for Boundless & Venice" off
    /// (`turnDoor`, `RegentsCloakApp.swift:1297`).
    fn door_opens_without_vm(&self) -> bool {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();
        let switches = &cfg.firewall_snapshot;
        let without_vm = |route: cloak_core::DoorRoute| {
            profile.allows_route(route)
                && match route {
                    cloak_core::DoorRoute::Local => true,
                    cloak_core::DoorRoute::Near => !switches.near_tor,
                    cloak_core::DoorRoute::Venice | cloak_core::DoorRoute::Surplus => {
                        !switches.token_tor
                    }
                    cloak_core::DoorRoute::Tempo | cloak_core::DoorRoute::Zkapi => false,
                }
        };
        !profile.allows_any_cloud()
            || without_vm(cfg.default_route)
            || self.door_state.list_apps().iter().any(|app| {
                let route = match app.policy.local_only {
                    true => cloak_core::DoorRoute::Local,
                    false => app.policy.route.unwrap_or(cfg.default_route),
                };
                !app.policy.is_paused
                    && (without_vm(route) || app.policy.allowed_alternatives.iter().any(|&r| without_vm(r)))
            })
    }

    /// Opens the door on the chosen port, moves it there, or closes it, as `wanted` says, and
    /// keeps how it then stands (`Door.open`, `Door.close`). A door that closes or moves takes
    /// no new requests and finishes those under way in the background. Answers whether how
    /// the door stands changed.
    async fn turn_door(&self, wanted: bool) -> bool {
        let port = self.door_port();
        let mut server = self.door_server.lock().await;
        let open_here = server.as_ref().is_some_and(|open| open.port() == port);
        if (!wanted || !open_here)
            && let Some(previous) = server.take()
        {
            tokio::spawn(previous.shutdown());
        }
        let next = if !wanted {
            DoorStateDto::Closed
        } else if open_here {
            DoorStateDto::Open { port }
        } else {
            match DoorServer::bind(self.door_state.clone(), port).await {
                Ok(opened) => {
                    *server = Some(opened);
                    DoorStateDto::Open { port }
                }
                Err(error) => {
                    let line = format!("could not listen for connected apps on 127.0.0.1:{port}: {error}");
                    session_log::note("door", line);
                    let refusal = match error.kind() {
                        std::io::ErrorKind::AddrInUse => DoorRefusalDto::PortTaken { port },
                        _ => DoorRefusalDto::Address,
                    };
                    DoorStateDto::Refused { refusal }
                }
            }
        };
        let mut door = self.door.lock().unwrap_or_else(PoisonError::into_inner);
        if *door == next {
            return false;
        }
        match &next {
            DoorStateDto::Open { port } => {
                session_log::note("door", format!("listening for connected apps on 127.0.0.1:{port}"));
            }
            DoorStateDto::Closed => session_log::note("door", "closed to connected apps".to_string()),
            DoorStateDto::Refused { .. } => {}
        }
        *door = next;
        true
    }

    /// Makes `port` the door's port when it is from 1024 to 65535 and no other app holds it on
    /// 127.0.0.1; a refused one changes nothing. The port already chosen is taken without a
    /// check, since the door may hold it (`AppSettings.choose(port:open:)`). The door's keeper
    /// then moves the door there.
    pub fn move_door(&self, port: u16) -> Result<(), AppError> {
        if port < MIN_DOOR_PORT {
            return Err(AppError::InvalidInput(
                "Use a number from 1024 to 65535.".to_string(),
            ));
        }
        if port == self.door_port() {
            return Ok(());
        }
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .map_err(|_| AppError::InvalidInput("Another app is using this port.".to_string()))?;
        let updated_cfg = self.door_state.update_config(|cfg| cfg.door_port = port);
        self.save_config_and_sync(&updated_cfg)
    }

    pub fn snapshot(&self) -> AppStateSnapshot {
        let cfg = self.door_state.config();
        let core_spend = self.door_state.spend_snapshot();
        let level: FirewallLevel = cloak_core::FirewallLevel::detect(&cfg.firewall_snapshot).into();
        let highlights = if level == FirewallLevel::Custom {
            cloak_core::FirewallLevel::custom_highlights(&cfg.firewall_snapshot)
        } else {
            Vec::new()
        };

        let platform = match PlatformKind::current() {
            PlatformKind::Windows => "windows",
            PlatformKind::Macos => "macos",
            PlatformKind::Linux => "linux",
        };

        AppStateSnapshot {
            security_profile: cfg.security_profile().into(),
            firewall_level: level,
            firewall_snapshot: cfg.firewall_snapshot.clone().into(),
            firewall_custom_highlights: highlights,
            door_port: self.door_port(),
            door: self.door(),
            door_paused: cfg.door_paused,
            default_route: cfg.default_route.into(),
            default_model: cfg.default_model.clone(),
            local_server_url: cfg.local_server_url.clone(),
            door_model: cfg.door_model.clone(),
            smart_auto_failover: cfg.smart_auto_failover,
            chat_models: cfg
                .chat_models
                .iter()
                .map(|(&route, model)| (route.into(), model.clone()))
                .collect(),
            private_words: cfg.private_words.clone(),
            local_voice_auto_speak: cfg.local_voice_auto_speak,
            local_use_downloaded_voice: cfg.local_use_downloaded_voice,
            neural_pii: cfg.neural_pii,
            response_effort: cfg.response_effort,
            welcomed: cfg.welcomed,
            completed_coding_agent_quickstart: cfg.completed_coding_agent_quickstart,
            venice_all_tiers: cfg.venice_all_tiers,
            venice_pays: cfg.venice_pays,
            proof_freshness: cfg.proof_freshness,
            free_memory: cfg.free_memory,
            quick_bar_shortcut: cfg.quick_bar_shortcut.clone(),
            quick_bar_refusal: self.quick_bar_refusal.lock().ok().and_then(|r| r.clone()),
            check_updates_automatically: cfg.check_updates_automatically,
            update_available: self.update_found.lock().ok().and_then(|v| v.clone()),
            unfiltered_local: cfg.unfiltered_local,
            project_profiles: cfg
                .project_profiles
                .iter()
                .map(ProjectProfileDto::from)
                .collect(),
            active_project_id: cfg.active_project_id.map(|id| id.to_string()),
            near_share_traces: cfg.near_share_traces,
            local_use_memory: cfg.local_use_memory,
            local_sync_hermes_memory: cfg.local_sync_hermes_memory,
            local_share_machine_info: cfg.local_share_machine_info,
            wallet_terms_accepted: cfg.wallet_terms_accepted(),
            wallet_terms_accepted_at: cfg.wallet_terms_accepted_at.clone(),
            spend_snapshot: SpendSnapshot::from(&core_spend),
            spend_policy: SpendPolicyDto::from(&cfg.spend_policy),
            platform: platform.to_string(),
            auto_withdraw_before_expiry: cfg.auto_withdraw_before_expiry,
            surplus_privacy_level: cfg.surplus_privacy_level,
            surplus_require_zdr: cfg.surplus_require_zdr,
            surplus_trusted_only: cfg.surplus_trusted_only,
            surplus_route_objective: cfg.surplus_route_objective,
            surplus_min_discount_pct: cfg.surplus_min_discount_pct,
            surplus_provider_pin: cfg.surplus_provider_pin.clone(),
            surplus_max_turn_micro_usd: cfg.surplus_max_turn_micro_usd,
            surplus_prefer_permit2_upto: cfg.surplus_prefer_permit2_upto,
            surplus_uncertain_payment: cfg.surplus_uncertain_payment.clone(),
            venice_uncertain_top_up: cfg.venice_uncertain_top_up.clone(),
            local_use_ai_profile: cfg.local_use_ai_profile,
            tray_credit_glance: self.parity.compute_tray_glance(cfg.deposit_expires),
        }
    }

    /// Chooses Local AI's server: `base_url` is a server on this PC the person picked, and
    /// none is Cloak's built-in model, as the Mac's `selectExternalLocal`. The built-in
    /// model's own address is never saved: it changes each time the model starts.
    pub fn set_local_server_internal(
        &self,
        base_url: Option<String>,
        model: Option<String>,
    ) -> Result<AppStateSnapshot, AppError> {
        let cleaned_url = base_url
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());

        // The door refuses an address that is not on this PC, before anything is saved.
        self.local_upstream
            .set_local_server_url(cleaned_url.clone())
            .map_err(|e| {
                session_log::note("model", format!("{e:?}"));
                AppError::InvalidInput(LOCAL_ONLY_WORDS.to_string())
            })?;

        let updated_cfg = self.door_state.update_config(|cfg| {
            cfg.local_server_url = cleaned_url;
            if let Some(m) = model {
                let trimmed = m.trim();
                if !trimmed.is_empty() {
                    cfg.default_model = trimmed.to_string();
                }
            }
        });
        self.point_local_upstream()?;
        self.save_config_and_sync(&updated_cfg)?;
        Ok(self.snapshot())
    }

    /// Points the door's Local AI at the server the person chose, or else at the built-in
    /// model while it runs.
    fn point_local_upstream(&self) -> Result<(), AppError> {
        let url = self
            .door_state
            .config()
            .local_server_url
            .or_else(|| self.managed_llama.base_url());
        self.local_upstream.set_local_server_url(url).map_err(|e| {
            session_log::note("model", format!("{e:?}"));
            AppError::InvalidInput(LOCAL_ONLY_WORDS.to_string())
        })
    }

    pub fn provider_credentials_status(&self) -> Result<ProviderCredentialsStatusDto, AppError> {
        let (has_near_key, has_venice_key, has_surplus_key) = {
            let guard = self.credentials.lock().map_err(|_| AppError::StateLock)?;
            (
                guard.has_near_key(),
                guard.has_venice_key(),
                guard.has_surplus_key(),
            )
        };
        let near_path = locate_near_sidecar();
        let tor_addr = self.tor_manager.socks_addr();
        let cfg = self.door_state.config();
        // The sender "Route through Tor" picks: the Sealed VM's, which this
        // PC can boot, or the helper, which is installed.
        let sender_available = if cfg.firewall_snapshot.token_tor {
            self.hyperv_supervisor.preflight().ready_to_boot
        } else {
            locate_sender_sidecar().is_some()
        };
        let active_local = cfg
            .local_server_url
            .or_else(|| self.managed_llama.base_url());

        Ok(ProviderCredentialsStatusDto {
            has_near_key,
            has_venice_key,
            has_surplus_key,
            near_sidecar_available: near_path.is_some(),
            near_sidecar_path: near_path.map(|p| p.to_string_lossy().into_owned()),
            sender_sidecar_available: sender_available,
            tor_socks_available: tor_addr.is_some(),
            tor_socks_addr: tor_addr.map(|a| a.to_string()),
            active_local_server_url: active_local,
        })
    }

    /// The cloud providers that can answer now, as the Mac's
    /// `privateCloudAvailability` (`Chat.swift:920`): NEAR with its key saved,
    /// Venice with its key saved or its wallet held and allowed to pay, as
    /// Pay with says, Boundless once a read of its wallet shows a deposit
    /// to pay from or enough for a new one, zkAPI once a read of its payer
    /// shows a deposit ready or settling. The wallets are read only where
    /// Wallet Balances reads them.
    async fn ready_cloud_providers(&self) -> Result<Vec<cloak_core::DoorRoute>, AppError> {
        let cfg = self.door_state.config();
        let (
            has_near_key,
            has_venice_key,
            has_surplus_key,
            venice_wallet_held,
            surplus_wallet_held,
            tempo_address,
        ) = {
            let guard = self.credentials.lock().map_err(|_| AppError::StateLock)?;
            (
                guard.has_near_key(),
                guard.has_venice_key(),
                guard.has_surplus_key(),
                guard.wallet_address_for_kind(WalletKind::Venice).is_some(),
                guard.wallet_address_for_kind(WalletKind::Surplus).is_some(),
                guard
                    .wallet_address_for_kind(WalletKind::Tempo)
                    .map(str::to_string),
            )
        };
        let mut ready = Vec::new();
        if has_near_key {
            ready.push(cloak_core::DoorRoute::Near);
        }
        let venice_ready = match cfg.venice_pays {
            VenicePays::Key => has_venice_key,
            VenicePays::Wallet => {
                venice_wallet_held
                    && funds::ensure_token_wallet(&cfg, self.vm_sender().is_some()).is_ok()
            }
        };
        if venice_ready {
            ready.push(cloak_core::DoorRoute::Venice);
        }
        if cfg.security_profile().allows_route(cloak_core::DoorRoute::Surplus)
            && (has_surplus_key
                || (surplus_wallet_held
                    && funds::ensure_token_wallet(&cfg, self.vm_sender().is_some()).is_ok()))
        {
            ready.push(cloak_core::DoorRoute::Surplus);
        }
        if let Some(address) = tempo_address
            && cfg.security_profile().allows_token_inference()
            && cfg.wallet_terms_accepted()
            && let Ok(sender) = self.ensure_sender_client().await
            && let Ok(wallet) = sender
                .read_tempo_balance(&address, self.load_tempo_deposit())
                .await
            && (wallet.deposit_remaining_micro_usd > 0
                || wallet.balance_micro_usd >= wallet.least_deposit_micro_usd)
        {
            ready.push(cloak_core::DoorRoute::Tempo);
        }
        if cfg.security_profile().allows_zkapi()
            && cfg.wallet_terms_accepted()
            && let Some(zkapi) = self.current_zkapi_client()
            && let Ok(wallet) = zkapi.read_wallet().await
            && matches!(
                wallet.state(),
                cloak_door::ZkApiState::Ready | cloak_door::ZkApiState::Settling
            )
        {
            ready.push(cloak_core::DoorRoute::Zkapi);
        }
        Ok(ready)
    }

    /// Each preset's cloud provider for Chat, in the Mac's order Coding,
    /// Reasoning, Quick (`SmartPrivateRouter.resolve`, `ChatView.swift:3648`):
    /// the first of its plan, or when none can answer, zkAPI under zkAPI only,
    /// else NEAR for Reasoning and Venice for the others.
    async fn smart_private_suggestions(&self) -> Result<Vec<SmartPrivateSuggestionDto>, AppError> {
        let ready = self.ready_cloud_providers().await?;
        let profile = self.door_state.config().security_profile();
        Ok([
            SmartPrivatePreset::Coding,
            SmartPrivatePreset::Reasoning,
            SmartPrivatePreset::Fast,
        ]
        .into_iter()
        .map(|preset| {
            let first = self
                .door_state
                .smart_private_plan(preset, |route| ready.contains(&route))
                .first()
                .copied();
            let suggested = match (profile, preset) {
                (cloak_core::SecurityProfile::AnonCloud, _) => cloak_core::DoorRoute::Zkapi,
                (_, SmartPrivatePreset::Reasoning) => cloak_core::DoorRoute::Near,
                _ => cloak_core::DoorRoute::Venice,
            };
            SmartPrivateSuggestionDto {
                preset,
                route: first.unwrap_or(suggested).into(),
                ready: first.is_some(),
            }
        })
        .collect())
    }

    pub fn list_rag_folders_internal(&self) -> Result<Vec<RagFolderDto>, AppError> {
        let summaries = {
            let guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
            guard
                .list_folders()
                .map_err(logged("library", AppError::Rag))?
        };
        let watcher_guard = self.rag_watcher.lock().map_err(|_| AppError::StateLock)?;
        Ok(summaries
            .into_iter()
            .map(|s| {
                let watching = watcher_guard
                    .as_ref()
                    .is_some_and(|w| w.is_watching(&s.id));
                RagFolderDto::from_core(s, watching)
            })
            .collect())
    }

    pub fn add_rag_folder_internal(&self, path: &str) -> Result<RagFolderDto, AppError> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput("Choose a folder.".to_string()));
        }
        let summary = {
            let mut guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
            guard
                .add_and_index_folder(Path::new(trimmed))
                .map_err(logged("library", AppError::Rag))?
        };

        let watching = {
            let mut watcher_guard = self.rag_watcher.lock().map_err(|_| AppError::StateLock)?;
            if let Some(watcher) = watcher_guard.as_mut() {
                watcher
                    .watch_folder(&summary.id, Path::new(&summary.path))
                    .is_ok()
            } else {
                false
            }
        };

        Ok(RagFolderDto::from_core(summary, watching))
    }

    /// Puts every setting back to its default, as the Mac's Restore Defaults
    /// (`AppSettings.restore`, `RegentsCloak/AppSettings.swift:1553`), but the door's
    /// port, which `move_door` changes. Chat's model for each provider but NEAR stays,
    /// as the Mac keeps its Venice and V models, and so does the welcome tour's mark.
    /// How Venice chats are paid stays, as on the Mac.
    /// Saved projects stay, as on the Mac; which one is active does not. The wallet
    /// terms someone accepted stay accepted, as on the Mac.
    /// The spending limits stay too, so a reset never raises one; the Mac turns them off.
    /// The Quick Bar's shortcut stays as well: `restore_defaults` chooses the default one
    /// first, so the shortcut saved is always the one Windows holds. Each offline dataset's
    /// scale stays, as the Mac keeps them. The zkAPI deposit's expiry stays for its
    /// reminders, as on the Mac; the automatic withdrawal turns off.
    fn restore_settings(&self) -> Result<(), AppError> {
        let _ = self.managed_llama.stop();
        let updated_cfg = self.door_state.update_config(|cfg| {
            let mut chat_models = std::mem::take(&mut cfg.chat_models);
            chat_models.remove(&cloak_core::DoorRoute::Near);
            let mut restored = CloakConfig {
                door_port: cfg.door_port,
                welcomed: cfg.welcomed,
                completed_coding_agent_quickstart: cfg.completed_coding_agent_quickstart,
                chat_models,
                project_profiles: std::mem::take(&mut cfg.project_profiles),
                wallet_terms_version: cfg.wallet_terms_version,
                wallet_terms_accepted_at: cfg.wallet_terms_accepted_at.take(),
                spend_policy: cfg.spend_policy.clone(),
                quick_bar_shortcut: cfg.quick_bar_shortcut.take(),
                offline_data_levels: std::mem::take(&mut cfg.offline_data_levels),
                deposit_expires: cfg.deposit_expires,
                venice_pays: cfg.venice_pays,
                surplus_uncertain_payment: cfg.surplus_uncertain_payment.take(),
                venice_uncertain_top_up: cfg.venice_uncertain_top_up.take(),
                ..CloakConfig::default()
            };
            restored.firewall_snapshot.spend_guard_enabled = restored.spend_policy.enabled;
            *cfg = restored;
        });
        self.point_local_upstream()?;
        self.save_config_and_sync(&updated_cfg)
    }

    /// Forgets every approved folder and Cloak's index of it; the folders themselves stay.
    fn forget_rag_folders(&self) -> Result<(), AppError> {
        for folder in self.list_rag_folders_internal()? {
            self.remove_rag_folder_internal(&folder.id)?;
        }
        Ok(())
    }

    pub fn remove_rag_folder_internal(&self, folder_id: &str) -> Result<bool, AppError> {
        self.workspace_runs.invalidate();
        if let Ok(mut watcher_guard) = self.rag_watcher.lock()
            && let Some(watcher) = watcher_guard.as_mut()
        {
            watcher.unwatch_folder(folder_id);
        }
        let mut guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
        guard
            .remove_folder(folder_id)
            .map_err(logged("library", AppError::Rag))
    }

    pub fn reindex_rag_folder_internal(&self, folder_id: &str) -> Result<RagFolderDto, AppError> {
        let summary = {
            let mut guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
            guard
                .reindex_folder(folder_id)
                .map_err(logged("library", AppError::Rag))?
        };
        let watching = self
            .rag_watcher
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|w| w.is_watching(&summary.id)))
            .unwrap_or(false);
        Ok(RagFolderDto::from_core(summary, watching))
    }

    pub fn rag_index_size_internal(&self) -> Result<RagIndexSize, AppError> {
        let guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
        guard.index_size().map_err(logged("library", AppError::Rag))
    }

    pub fn clear_rag_index_internal(&self) -> Result<RagIndexSize, AppError> {
        self.workspace_runs.invalidate();
        let mut guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
        guard.clear().map_err(logged("library", AppError::Rag))?;
        guard.index_size().map_err(logged("library", AppError::Rag))
    }

    pub fn search_rag_internal(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<cloak_core::RagHit>, AppError> {
        self.search_rag_scoped(query, limit, None)
    }

    /// Searches every approved folder, or with `approved_folders` only those (none when
    /// the list is empty), as the Mac's `ProjectProfileResolver.effectiveApprovedFolders`.
    pub fn search_rag_scoped(
        &self,
        query: &str,
        limit: usize,
        approved_folders: Option<&[String]>,
    ) -> Result<Vec<cloak_core::RagHit>, AppError> {
        let guard = self.rag_index.lock().map_err(|_| AppError::StateLock)?;
        let Some(folders) = approved_folders else {
            return guard
                .search(query, limit)
                .map_err(|e| AppError::Rag(e.to_string()));
        };
        let norm = |s: &str| {
            s.trim()
                .trim_end_matches(['/', '\\'])
                .replace('\\', "/")
                .to_ascii_lowercase()
        };
        let wanted: HashSet<String> = folders.iter().map(|f| norm(f)).collect();
        let allowed_ids: HashSet<String> = guard
            .list_folders()
            .map_err(logged("library", AppError::Rag))?
            .into_iter()
            .filter(|f| wanted.contains(&norm(&f.id)) || wanted.contains(&norm(&f.path)))
            .map(|f| f.id)
            .collect();
        if allowed_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut hits = guard
            .search(query, limit.saturating_mul(4).max(16))
            .map_err(|e| AppError::Rag(e.to_string()))?;
        hits.retain(|hit| allowed_ids.contains(&hit.folder_id));
        hits.truncate(limit);
        Ok(hits)
    }

    fn key_fingerprint_for(&self, app_id: Uuid) -> String {
        if let Ok(guard) = self.persisted_apps.lock()
            && let Some(rec) = guard.iter().find(|r| r.id == app_id)
        {
            return format_key_fingerprint(&rec.key_sha256_hex);
        }
        "cloak-•••".to_string()
    }

    pub fn list_connected_apps_dto(&self) -> Vec<ConnectedAppDto> {
        let cfg = self.door_state.config();
        let spend = self.door_state.spend_snapshot();
        let profile: SecurityProfile = cfg.security_profile().into();
        let default_route: DoorRoute = cfg.default_route.into();

        self.door_state
            .list_apps()
            .iter()
            .map(|app| {
                ConnectedAppDto::from_core(
                    app,
                    self.key_fingerprint_for(app.id),
                    default_route,
                    profile,
                    spend.spend_summary_for(app.id),
                )
            })
            .collect()
    }

    pub fn create_connected_app_internal(
        &self,
        display_name: String,
    ) -> Result<CreatedAppResponse, AppError> {
        let one_time_api_key = generate_app_api_key();
        let record = ConnectedAppRecord::new(display_name, &one_time_api_key);
        let core_dto = record.to_dto();
        let fingerprint = format_key_fingerprint(&record.key_sha256_hex);

        self.door_state.insert_app_record(record.clone());
        self.door_nudge.notify_one();

        let snapshot_records = {
            let mut guard = self.persisted_apps.lock().map_err(|_| AppError::StateLock)?;
            guard.push(record);
            guard.clone()
        };
        self.save_apps_snapshot(&snapshot_records)?;

        let cfg = self.door_state.config();
        let dto = ConnectedAppDto::from_core(
            &core_dto,
            fingerprint,
            cfg.default_route.into(),
            cfg.security_profile().into(),
            cloak_core::AppSpendSummary::default(),
        );

        Ok(CreatedAppResponse {
            app: dto,
            one_time_api_key,
        })
    }

    pub fn remove_connected_app_internal(&self, app_id: Uuid) -> Result<bool, AppError> {
        let removed_door = self.door_state.remove_app(app_id);
        self.door_nudge.notify_one();
        let (removed_store, snapshot_records) = {
            let mut guard = self.persisted_apps.lock().map_err(|_| AppError::StateLock)?;
            let before = guard.len();
            guard.retain(|r| r.id != app_id);
            (guard.len() < before, guard.clone())
        };
        if let Ok(mut links) = self.tool_app_links.lock() {
            links.retain(|_, v| *v != app_id);
        }
        if removed_door || removed_store {
            self.save_apps_snapshot(&snapshot_records)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Changes one connected app's rules, saving them before the door uses them.
    fn update_app_policy(
        &self,
        app_id: Uuid,
        change: impl FnOnce(&mut ConnectedAppPolicy),
    ) -> Result<(), AppError> {
        let mut guard = self.persisted_apps.lock().map_err(|_| AppError::StateLock)?;
        let mut records = guard.clone();
        let record = records
            .iter_mut()
            .find(|r| r.id == app_id)
            .ok_or_else(|| AppError::NotFound("That app isn't connected anymore.".to_string()))?;
        change(&mut record.policy);
        let policy = record.policy.clone();
        self.save_apps_snapshot(&records)?;
        *guard = records;
        self.door_state.set_app_policy(app_id, policy);
        self.door_nudge.notify_one();
        Ok(())
    }

    fn remove_apps_matching_tool(&self, tool_id: &str, tool_name: &str) -> Result<bool, AppError> {
        let linked_id = self
            .tool_app_links
            .lock()
            .ok()
            .and_then(|mut map| map.remove(tool_id));

        let wsl_label = format!("{tool_name} (WSL2)");
        let mut ids_to_remove: Vec<Uuid> = self
            .door_state
            .list_apps()
            .into_iter()
            .filter(|a| a.name == tool_name || a.name == wsl_label)
            .map(|a| a.id)
            .collect();
        if let Some(id) = linked_id
            && !ids_to_remove.contains(&id)
        {
            ids_to_remove.push(id);
        }

        let mut removed_any = false;
        for id in ids_to_remove {
            removed_any |= self.remove_connected_app_internal(id)?;
        }
        Ok(removed_any)
    }

    fn record_ui_activity(&self, entry: ActivityEntryDto) {
        if let Ok(mut guard) = self.ui_activity.lock() {
            guard.insert(0, entry);
            if guard.len() > MAX_UI_ACTIVITY_ENTRIES {
                guard.truncate(MAX_UI_ACTIVITY_ENTRIES);
            }
        }
    }

    pub fn merged_recent_activity(&self) -> Vec<ActivityEntryDto> {
        let mut combined: Vec<ActivityEntryDto> = self
            .door_state
            .list_recent_activity()
            .into_iter()
            .map(ActivityEntryDto::from)
            .collect();

        if let Ok(guard) = self.ui_activity.lock() {
            combined.extend(guard.iter().cloned());
        }

        // RFC3339 UTC timestamps sort lexicographically newest-first.
        combined.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        combined.truncate(cloak_door::MAX_ACTIVITY_ENTRIES);
        combined
    }

    pub fn scrub_text(&self, text: &str, mask_entities: bool) -> ScrubPreviewResult {
        let cfg = self.door_state.config();
        let private_words = cfg.effective_private_words(None);
        scrub_with_cloak_core(text, mask_entities, &private_words)
    }

    pub fn wire_coding_tool_internal(&self, tool_id: &str) -> Result<WireOutcome, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id)
            .ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".to_string()))?;

        let port = self.door_port();
        let base_url = format!("http://127.0.0.1:{port}");
        let openai_base_url = format!("{base_url}/v1");

        let detected = LocalToolDetector::detect_installed(
            &self.home_dir,
            &base_url,
            &openai_base_url,
            None,
            true,
        )
        .into_iter()
        .find(|t| t.id == spec.id)
        .unwrap_or_else(|| cloak_core::DetectedCodingTool {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            path: spec.binaries.first().copied().unwrap_or(spec.id).to_string(),
            wired: false,
            wsl: false,
        });

        let _ = self.remove_apps_matching_tool(spec.id, spec.name)?;
        let created = self.create_connected_app_internal(spec.name.to_string())?;
        if let Ok(app_uuid) = Uuid::parse_str(&created.app.id)
            && let Ok(mut links) = self.tool_app_links.lock()
        {
            links.insert(spec.id.to_string(), app_uuid);
        }

        let backups = self.backups_dir();
        let outcome = AgentAutoWirer::wire(
            &detected,
            &base_url,
            &openai_base_url,
            &created.one_time_api_key,
            &self.home_dir,
            Some(&backups),
        )
        .map_err(logged("apps", AppError::AgentWire))?;

        Ok(WireOutcome::from(outcome))
    }

    pub fn unwire_coding_tool_internal(&self, tool_id: &str) -> Result<bool, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id)
            .ok_or_else(|| AppError::NotFound("Cloak doesn't know that coding tool.".to_string()))?;

        let backups = self.backups_dir();
        let config_restored = AgentAutoWirer::unwire(spec.id, &self.home_dir, Some(&backups))
            .map_err(logged("apps", AppError::AgentWire))?;
        let app_removed = self.remove_apps_matching_tool(spec.id, spec.name)?;
        Ok(config_restored || app_removed)
    }

    // -----------------------------------------------------------------------
    // Phase-2 Completion & Phase-3 Runtime Methods
    // -----------------------------------------------------------------------

    pub async fn compute_wallet_balances(&self) -> Result<ChainBalanceSummaryDto, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();

        let (mut addresses, has_near_key, has_venice_key) = {
            let guard = self.credentials.lock().map_err(|_| AppError::StateLock)?;
            (
                ChainWalletAddresses {
                    arc: guard
                        .wallet_address_for_kind(WalletKind::Arc)
                        .map(str::to_string),
                    base: guard
                        .wallet_address_for_kind(WalletKind::Venice)
                        .map(str::to_string),
                    tempo: guard
                        .wallet_address_for_kind(WalletKind::Tempo)
                        .map(str::to_string),
                    ethereum: None,
                },
                guard.has_near_key(),
                guard.has_venice_key(),
            )
        };

        let mut inputs = ChainBalanceInputs {
            profile,
            venice_key_saved: has_venice_key,
            venice_uses_key: cfg.venice_pays == VenicePays::Key,
            near_key_saved: has_near_key,
            ..Default::default()
        };

        // Fail-closed SecurityProfile & Wallet Terms gate: never issue cloud wallet RPCs
        // under LocalOnly or before the local Wallet Terms of Service are signed.
        if profile == cloak_core::SecurityProfile::LocalOnly || !cfg.wallet_terms_accepted() {
            let summary = ChainBalanceSummary::compute(&inputs);
            return Ok(ChainBalanceSummaryDto::from_core(summary, &addresses));
        }

        // Tempo and Base through the sender "Route through Tor" picks; Arc from
        // the helper on this PC, direct, as on the Mac.
        if profile.allows_token_inference()
            && (addresses.base.is_some() || addresses.tempo.is_some())
            && let Ok(sender) = self.ensure_sender_client().await
        {
            if let Some(ref tempo_addr) = addresses.tempo {
                let deposit = self.load_tempo_deposit();
                if let Ok(snap) = sender.read_tempo_balance(tempo_addr, deposit.clone()).await {
                    inputs.boundless_wallet_micro_usd = snap.balance_micro_usd;
                    inputs.boundless_deposit_micro_usd = snap.deposit_remaining_micro_usd;
                    if snap.deposit_gone
                        && let Some(previous) = &deposit
                    {
                        self.forget_tempo_deposit_if_unchanged(previous);
                    }
                }
            }
            if let Some(ref base_addr) = addresses.base
                && let Ok(base_micros) = sender.read_venice_base_balance(base_addr).await
            {
                inputs.venice_wallet_micro_usd = base_micros;
            }
        }
        if profile.allows_token_inference()
            && let Some(ref arc_addr) = addresses.arc
            && let Ok(sender) = self.ensure_sender_client().await
            && let Ok(arc_snap) = sender.read_arc_balance(arc_addr).await
        {
            inputs.arc_bridge_micro_usd = arc_snap.erc20_micro_usd;
        }

        // The zkAPI deposit and its funding address, read from the payer while
        // the Sealed VM runs (`Payer.refresh`).
        if profile.allows_zkapi()
            && let Some(zkapi) = self.current_zkapi_client()
            && let Ok(wallet) = zkapi.read_wallet().await
            && let Ok(funding_wei) = wallet.funding.eth_balance.parse::<u128>()
        {
            inputs.zkapi_private_gwei = wallet.withdrawal.private_balance;
            inputs.zkapi_funding_wei = funding_wei;
            if is_valid_evm_address(&wallet.funding.address) {
                addresses.ethereum = Some(wallet.funding.address);
            }
        }

        let summary = ChainBalanceSummary::compute(&inputs);
        Ok(ChainBalanceSummaryDto::from_core(summary, &addresses))
    }

    pub async fn quote_chain_bridge_internal(
        &self,
        request: BridgeQuoteRequestDto,
    ) -> Result<BridgeQuoteDto, AppError> {
        let cfg = self.door_state.config();
        let profile = cfg.security_profile();

        if profile != cloak_core::SecurityProfile::PrivateCloud {
            return Err(AppError::SecurityProfileBlocked(
                CrossRailBridgeViolation::ProfileBlocked(profile).to_string(),
            ));
        }
        if request.origin == request.destination {
            return Err(AppError::InvalidInput(
                CrossRailBridgeViolation::SameChain(request.origin).to_string(),
            ));
        }
        if cfg.spend_policy.enabled {
            if !cfg
                .spend_policy
                .allowed_networks
                .contains(&request.origin.network_id())
            {
                return Err(AppError::SecurityProfileBlocked(
                    CrossRailBridgeViolation::NetworkBlocked(request.origin.network_id())
                        .to_string(),
                ));
            }
            if !cfg
                .spend_policy
                .allowed_networks
                .contains(&request.destination.network_id())
            {
                return Err(AppError::SecurityProfileBlocked(
                    CrossRailBridgeViolation::NetworkBlocked(request.destination.network_id())
                        .to_string(),
                ));
            }
        }

        let amount_atomic = request
            .origin
            .parse_atomic_amount(&request.amount_text)
            .ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "Enter a valid positive {} amount.",
                    request.origin.symbol()
                ))
            })?;

        let custom_recipient = request
            .custom_recipient
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref custom) = custom_recipient
            && !is_valid_evm_address(custom)
        {
            return Err(AppError::InvalidInput(
                CrossRailBridgeViolation::InvalidRecipient.to_string(),
            ));
        }

        let (origin_addr_opt, dest_wallet_addr_opt) = {
            let guard = self.credentials.lock().map_err(|_| AppError::StateLock)?;
            let origin_addr = wallet_kind_for_asset(request.origin)
                .and_then(|k| guard.wallet_address_for_kind(k))
                .map(str::to_string);
            let dest_addr = wallet_kind_for_asset(request.destination)
                .and_then(|k| guard.wallet_address_for_kind(k))
                .map(str::to_string);
            (origin_addr, dest_addr)
        };

        let zkapi_eth_addr = if request.origin == BridgeAsset::EthereumEth
            || (request.destination == BridgeAsset::EthereumEth && custom_recipient.is_none())
        {
            if let Some(zkapi) = self.current_zkapi_client() {
                zkapi
                    .read_wallet()
                    .await
                    .ok()
                    .map(|w| w.funding.address)
                    .filter(|a| is_valid_evm_address(a))
            } else {
                None
            }
        } else {
            None
        };

        let origin_addr = match request.origin {
            BridgeAsset::EthereumEth => zkapi_eth_addr.clone().ok_or_else(|| {
                AppError::Bridge(
                    "Bridging from ETH uses your zkAPI funding wallet. Start the Sealed VM in Private Cloud first."
                        .to_string(),
                )
            })?,
            _ => origin_addr_opt.ok_or_else(|| missing_bridge_wallet(request.origin))?,
        };

        let recipient = if let Some(custom) = custom_recipient {
            custom
        } else if request.destination == BridgeAsset::EthereumEth {
            zkapi_eth_addr.ok_or_else(|| {
                AppError::Bridge(
                    "Start the Sealed VM in Private Cloud, or enter a custom Ethereum address."
                        .to_string(),
                )
            })?
        } else {
            dest_wallet_addr_opt.ok_or_else(|| {
                AppError::Bridge(format!(
                    "Create or open your {} wallet in Private Cloud first, or enter a custom address.",
                    request.destination.short_label()
                ))
            })?
        };

        let sender = self.ensure_sender_client().await?;
        let quote = sender
            .relay_quote(
                request.origin,
                request.destination,
                &origin_addr,
                &recipient,
                &amount_atomic,
            )
            .await
            .map_err(|e| {
                note_failure("bridge", &e);
                AppError::Bridge(e.message)
            })?;

        CrossRailBridgePolicy::validate(
            profile,
            &cfg.spend_policy,
            request.origin,
            request.destination,
            &recipient,
            &quote,
        )
        .map_err(|v| AppError::Bridge(v.to_string()))?;

        let dto = BridgeQuoteDto::from_core(request.origin, request.destination, &quote);
        let cached = CachedBridgeQuote {
            origin: request.origin,
            destination: request.destination,
            recipient,
            quote,
            fee_usd: dto.fee_usd.clone(),
            amount_micros: request.origin.parse_stablecoin_micros(&request.amount_text),
        };

        {
            let mut cache = self
                .cached_bridge_quotes
                .lock()
                .map_err(|_| AppError::StateLock)?;
            if cache.len() >= 32 {
                cache.clear();
            }
            cache.insert(dto.request_id.clone(), cached);
        }

        Ok(dto)
    }

    pub async fn execute_chain_bridge_internal(
        &self,
        request: BridgeExecuteRequestDto,
    ) -> Result<BridgeTransferRecordDto, AppError> {
        let trimmed_id = request.request_id.trim();
        if !is_valid_relay_request_id(trimmed_id) {
            return Err(AppError::InvalidInput(BAD_QUOTE_WORDS.to_string()));
        }

        let cached = {
            let cache = self
                .cached_bridge_quotes
                .lock()
                .map_err(|_| AppError::StateLock)?;
            cache.get(trimmed_id).cloned().ok_or_else(|| {
                AppError::Bridge("This quote expired. Get a new quote.".to_string())
            })?
        };

        if cached.origin != request.origin || cached.destination != request.destination {
            return Err(AppError::Bridge(
                "The networks changed after this quote. Get a new quote.".to_string(),
            ));
        }
        if let Some(custom) = request
            .custom_recipient
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !custom.eq_ignore_ascii_case(&cached.recipient)
        {
            return Err(AppError::Bridge(
                "The recipient changed after this quote. Get a new quote.".to_string(),
            ));
        }

        let cfg = self.door_state.config();
        let profile = cfg.security_profile();

        // Defense-in-depth: re-validate full CrossRailBridgePolicy BEFORE reading any private key.
        CrossRailBridgePolicy::validate(
            profile,
            &cfg.spend_policy,
            cached.origin,
            cached.destination,
            &cached.recipient,
            &cached.quote,
        )
        .map_err(|v| AppError::SecurityProfileBlocked(v.to_string()))?;

        let origin_wallet_kind = wallet_kind_for_asset(cached.origin).ok_or_else(|| {
            AppError::Bridge(
                "Bridging from ETH isn't available on Windows yet. Choose another network to send from."
                    .to_string(),
            )
        })?;

        let amount_micros = cached
            .amount_micros
            .or_else(|| cached.origin.parse_stablecoin_micros(&request.amount_text))
            .ok_or_else(|| {
                AppError::InvalidInput("Bridge amount must be a positive stablecoin value.".to_string())
            })?;

        {
            let journal = self.bridge_journal.lock().map_err(|_| AppError::StateLock)?;
            if let Some(err) = journal.corruption_error() {
                return Err(AppError::Storage(err.to_string()));
            }
        }

        let _tempo_lock = if cached.origin == BridgeAsset::TempoUsdce {
            Some(self.tempo_gate.lock().await)
        } else {
            None
        };

        let mut private_key_hex = {
            let guard = self.credentials.lock().map_err(|_| AppError::StateLock)?;
            guard
                .wallet_private_key_for_kind(origin_wallet_kind)
                .map(str::to_string)
                .ok_or_else(|| missing_bridge_wallet(cached.origin))?
        };

        let sender = match self.ensure_sender_client().await {
            Ok(s) => s,
            Err(err) => {
                wipe_secret_string(&mut private_key_hex);
                return Err(err);
            }
        };

        let exec_result = sender
            .execute_validated_bridge(
                profile,
                &cfg.spend_policy,
                cached.origin,
                cached.destination,
                &cached.recipient,
                &cached.quote,
                &private_key_hex,
                amount_micros,
            )
            .await;
        // Wipe private key bytes from heap immediately regardless of outcome.
        wipe_secret_string(&mut private_key_hex);

        let execution = exec_result.map_err(|e| {
            note_failure("bridge", &e);
            AppError::Bridge(e.message)
        })?;

        // Single-use quote consumption after confirmed submission.
        if let Ok(mut cache) = self.cached_bridge_quotes.lock() {
            cache.remove(trimmed_id);
        }

        let now = Utc::now();
        let (origin_tx_hash, initial_status) = match execution {
            ValidatedBridgeExecution::Deposit(receipt) => (Some(receipt.tx_hash), "pending".to_string()),
            ValidatedBridgeExecution::Permit(receipt) => (None, normalize_bridge_status(&receipt.status)),
        };

        let record = BridgeTransferRecord {
            request_id: cached.quote.request_id.clone(),
            origin: cached.origin,
            destination: cached.destination,
            amount_in_formatted: cached.quote.amount_in_formatted.clone(),
            amount_in_symbol: cached.quote.amount_in_symbol.clone(),
            amount_out_formatted: cached.quote.amount_out_formatted.clone(),
            amount_out_symbol: cached.quote.amount_out_symbol.clone(),
            recipient: cached.recipient.clone(),
            deposit_address: cached.quote.deposit_address.clone(),
            origin_tx_hash,
            destination_tx_hash: None,
            status: initial_status,
            created_at: now,
            updated_at: now,
            gasless_permit: matches!(
                cached.quote.execution_kind,
                BridgeExecutionKind::BaseEip3009Permit
            ),
        };

        {
            let mut journal = self.bridge_journal.lock().map_err(|_| AppError::StateLock)?;
            journal
                .record(record.clone())
                .map_err(|_| {
                    AppError::Storage(
                        "The bridge was sent, but Cloak couldn't save it in your history. Check free space."
                            .to_string(),
                    )
                })?;
        }
        if let Ok(mut fees) = self.bridge_fee_cache.lock() {
            fees.insert(record.request_id.clone(), cached.fee_usd.clone());
        }

        let dto = BridgeTransferRecordDto::from_core(&record, Some(cached.fee_usd));
        self.record_ui_activity(ActivityEntryDto {
            id: Uuid::new_v4().to_string(),
            timestamp: now.to_rfc3339(),
            app_name: "Cross-Rail Bridge".to_string(),
            route: DoorRoute::Tempo,
            model: "Relay.link".to_string(),
            status: "allowed".to_string(),
            secrets_blocked: 0,
            entities_masked: 0,
            secret_kinds: Vec::new(),
            cost_micro_usd: 0,
            summary: dto.summary.clone(),
            destination_host: "api.relay.link".to_string(),
            privacy_mode: if record.gasless_permit {
                "Gasless EIP-3009 permit".to_string()
            } else {
                "Validated Relay deposit".to_string()
            },
            signature_status: None,
            redacted_wire_preview: format!(
                "Bridge intent {} submitted (signing key remained strictly local).",
                record.request_id
            ),
        });

        Ok(dto)
    }

    pub fn list_bridge_transfers_internal(&self) -> Result<Vec<BridgeTransferRecordDto>, AppError> {
        let journal = self.bridge_journal.lock().map_err(|_| AppError::StateLock)?;
        let fees = self.bridge_fee_cache.lock().map_err(|_| AppError::StateLock)?;
        Ok(journal
            .records()
            .iter()
            .map(|rec| {
                BridgeTransferRecordDto::from_core(rec, fees.get(&rec.request_id).cloned())
            })
            .collect())
    }

    pub async fn refresh_bridge_transfer_status_internal(
        &self,
        request_id: &str,
    ) -> Result<BridgeTransferRecordDto, AppError> {
        const MISSING: &str = "Couldn't find this bridge transfer.";
        let cfg = self.door_state.config();
        funds::ensure_token_wallet(&cfg, self.vm_sender().is_some())?;
        let trimmed = request_id.trim();
        if !is_valid_relay_request_id(trimmed) {
            return Err(AppError::InvalidInput(MISSING.to_string()));
        }
        {
            let journal = self.bridge_journal.lock().map_err(|_| AppError::StateLock)?;
            if let Some(err) = journal.corruption_error() {
                return Err(AppError::Storage(err.to_string()));
            }
            if journal.get(trimmed).is_none() {
                return Err(AppError::NotFound(MISSING.to_string()));
            }
        }

        let sender = self.ensure_sender_client().await?;
        let status = sender.relay_status(trimmed).await.map_err(|e| {
            note_failure("bridge", &e);
            AppError::Bridge(e.message)
        })?;

        let normalized = normalize_bridge_status(&status.status);
        let updated = {
            let mut journal = self.bridge_journal.lock().map_err(|_| AppError::StateLock)?;
            journal
                .update_status(
                    trimmed,
                    &normalized,
                    status.in_tx_hashes.first().cloned(),
                    status.tx_hashes.first().cloned(),
                )
                .map_err(|_| {
                    AppError::Storage(
                        "Couldn't save this transfer's status. Check free space, then try again."
                            .to_string(),
                    )
                })?
                .ok_or_else(|| AppError::NotFound(MISSING.to_string()))?
        };

        let cached_fee = self
            .bridge_fee_cache
            .lock()
            .ok()
            .and_then(|m| m.get(trimmed).cloned());
        Ok(BridgeTransferRecordDto::from_core(&updated, cached_fee))
    }

    pub fn list_gguf_catalog_internal(&self) -> Result<GgufCatalogSnapshotDto, AppError> {
        let models_dir = default_models_dir(&self.data_dir);
        let installed =
            scan_installed_models(&models_dir, None).map_err(logged("model", AppError::Model))?;
        let llama_status = self.managed_llama.status();
        let llama_path = locate_llama_server();
        let mut active_downloads: Vec<String> = self
            .downloads
            .lock()
            .ok()
            .map(|guard| guard.keys().cloned().collect())
            .unwrap_or_default();
        active_downloads.sort();

        Ok(GgufCatalogSnapshotDto {
            gpu_backend: if llama_status.running { llama_status.gpu_backend.label() } else { "Automatic (CPU / Vulkan)" }.to_string(),
            models_dir: models_dir.to_string_lossy().into_owned(),
            llama_server_available: llama_path.is_some(),
            llama_server_path: llama_path.map(|p| p.to_string_lossy().into_owned()),
            memory_gb: detect_system_memory_gib(),
            models: installed.iter().map(GgufModelStatusDto::from).collect(),
            active_downloads,
        })
    }

    pub fn delete_gguf_model_internal(&self, model_id: &str) -> Result<bool, AppError> {
        let trimmed = model_id.trim();
        if !is_safe_model_id(trimmed) {
            return Err(AppError::Model(ModelError::UnsafePath(trimmed.to_string()).to_string()));
        }

        // Stop managed llama-server first if it is currently serving this model.
        let running_st = self.managed_llama.status();
        if running_st.running && running_st.model_id.as_deref() == Some(trimmed) {
            let _ = self.managed_llama.stop();
            self.point_local_upstream()?;
        }

        let models_dir = default_models_dir(&self.data_dir);
        let deleted =
            delete_model_files(&models_dir, trimmed).map_err(logged("model", AppError::Model))?;
        self.clear_model_stop(trimmed);
        Ok(deleted)
    }

    /// Records why the last start of a downloaded model stopped, or that the last one did not
    /// stop for its files.
    fn set_model_stop(&self, stop: Option<ModelStopDto>) {
        *self.model_stop.lock().unwrap_or_else(|e| e.into_inner()) = stop;
    }

    /// Forgets the stop of `model_id`, once its files are downloaded again or deleted.
    fn clear_model_stop(&self, model_id: &str) {
        let mut stop = self.model_stop.lock().unwrap_or_else(|e| e.into_inner());
        if stop.as_ref().is_some_and(|s| s.model_id == model_id) {
            *stop = None;
        }
    }

    /// Ends the download of `model_id` under way with `stop`; false when none is under way.
    /// Keeps the `model_id` slot reserved until `run_download` finishes cleanup.
    fn stop_download(&self, model_id: &str, stop: DownloadStop) -> Result<bool, AppError> {
        let sender = self
            .downloads
            .lock()
            .map_err(|_| AppError::StateLock)?
            .get_mut(model_id.trim())
            .and_then(Option::take);
        Ok(sender.is_some_and(|tx| tx.send(stop).is_ok()))
    }

    fn is_downloading(&self, model_id: &str) -> bool {
        self.downloads
            .lock()
            .ok()
            .is_some_and(|guard| guard.contains_key(model_id.trim()))
    }

    /// `status` with why the last start of a downloaded model stopped.
    pub fn managed_llama_status_dto(
        &self,
        status: cloak_door::ManagedLlamaStatus,
    ) -> ManagedLlamaStatusDto {
        let stop = self.model_stop.lock().unwrap_or_else(|e| e.into_inner()).clone();
        ManagedLlamaStatusDto::new(status, stop)
    }

    pub fn phase3_runtime_status(&self) -> Phase3RuntimeStatusDto {
        self.phase3_status_for_vm(self.hyperv_supervisor.status())
    }

    fn phase3_status_for_vm(&self, vm: cloak_core::VmStatus) -> Phase3RuntimeStatusDto {
        let tor = self.tor_manager.status();
        let cover = CoverTrafficPolicy::embedded();
        let preflight = self.hyperv_supervisor.preflight();
        Phase3RuntimeStatusDto::from_core(
            tor,
            cover.locked_on_for_zkapi(),
            cover.target_count(),
            preflight,
            vm,
        )
    }

    pub fn start_tor_daemon_internal(&self) -> Result<Phase3RuntimeStatusDto, AppError> {
        let profile = self.door_state.config().security_profile();
        if profile == cloak_core::SecurityProfile::LocalOnly {
            return Err(AppError::SecurityProfileBlocked(
                "Tor is off under Local PC only. Switch Allowed connections to zkAPI only or Cloud allowed in General."
                    .to_string(),
            ));
        }
        let check = |binary: &Path| pins::check(pins::PINS, pins::TOR, Some(binary));
        self.tor_manager.start(check).map_err(|e| {
            session_log::note("tor", format!("the detail: {e:?}"));
            AppError::Runtime(e.to_string())
        })?;
        Ok(self.phase3_runtime_status())
    }

    pub fn stop_tor_daemon_internal(&self) -> Phase3RuntimeStatusDto {
        let _ = self.tor_manager.stop();
        self.phase3_runtime_status()
    }

    pub fn start_zkapi_vm_internal(&self) -> Result<Phase3RuntimeStatusDto, AppError> {
        let profile = self.door_state.config().security_profile();
        if !profile.allows_zkapi() {
            return Err(AppError::SecurityProfileBlocked(
                "The Sealed VM is off under Local PC only. Switch Allowed connections to zkAPI only or Cloud allowed in General."
                    .to_string(),
            ));
        }

        let check = |guest: &HyperVGuestConfig| {
            pins::check(pins::PINS, pins::KERNEL, Some(&guest.kernel_path))?;
            pins::check(pins::PINS, pins::INITRD, Some(&guest.initrd_path))
        };
        let vm = self.hyperv_supervisor.start(check).map_err(|e| {
            session_log::note("vm", format!("the detail: {e:?}"));
            AppError::Runtime(e.to_string())
        })?;
        if let Some(id) = vm.vm_id.as_deref() {
            self.agent_tasks.vm_started(self, id);
            self.guest_tor.vm_started(self, id);
        }

        // Connected apps' Boundless, and with "Tor for Boundless & Venice" on
        // Chat's Boundless, every Venice request and the wallets, go through
        // the sender on port 8020, out through Cloak's Tor.
        #[cfg(windows)]
        if vm.vm_id.is_some() {
            let supervisor = Arc::clone(&self.hyperv_supervisor);
            let opener: cloak_door::SenderStreamOpener = Arc::new(move || {
                let vsock_error = |detail: String| {
                    session_log::note(
                        "vm",
                        format!("could not reach the sender in the Sealed VM: {detail}"),
                    );
                    cloak_door::cloak_stopped()
                };
                let stream = supervisor
                    .connect_vsock_port(cloak_core::VSOCK_PORT_SENDER)
                    .map_err(|e| vsock_error(format!("{e:?}")))?;
                let _ = stream.set_read_timeout(Some(cloak_door::SENDER_IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(cloak_door::SENDER_IO_TIMEOUT));
                let peer = stream
                    .try_clone()
                    .map_err(|e| vsock_error(format!("{e:?}")))?;
                Ok(cloak_door::PayConnection {
                    stream: Box::new(stream),
                    hang_up: Box::new(move || {
                        let _ = peer.shutdown(std::net::Shutdown::Both);
                    }),
                })
            });
            self.composite_upstream
                .set_vm_sender_client(Some(Arc::new(SenderSidecarClient::with_opener(opener))));
        }

        #[cfg(windows)]
        if vm.zkapi_ready {
            let supervisor = Arc::clone(&self.hyperv_supervisor);
            let opener: cloak_door::PayStreamOpener = Arc::new(move || {
                let vsock_error = |detail: String| {
                    session_log::note(
                        "vm",
                        format!("could not reach zkAPI in the Sealed VM: {detail}"),
                    );
                    cloak_door::DoorFailure::new(
                        cloak_door::DoorFailure::connected_apps_paused().status,
                        "zkapi_unreachable",
                        "Cloak couldn't reach the Sealed VM. Start it again in Private Cloud.",
                    )
                };
                let stream = supervisor
                    .connect_vsock_port(cloak_core::VSOCK_PORT_PAY)
                    .map_err(|e| vsock_error(format!("{e:?}")))?;
                let peer = stream
                    .try_clone()
                    .map_err(|e| vsock_error(format!("{e:?}")))?;
                Ok(cloak_door::PayConnection {
                    stream: Box::new(stream),
                    hang_up: Box::new(move || {
                        let _ = peer.shutdown(std::net::Shutdown::Both);
                    }),
                })
            });
            self.set_zkapi_client(Some(Arc::new(ZkApiClient::with_opener(opener))));
        } else {
            self.set_zkapi_client(None);
        }

        Ok(self.phase3_status_for_vm(vm))
    }

    pub fn stop_zkapi_vm_internal(&self) -> Phase3RuntimeStatusDto {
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

/// Said when the wallet a bridge sends from isn't on this PC.
fn missing_bridge_wallet(asset: BridgeAsset) -> AppError {
    AppError::Bridge(format!(
        "Create or open your {} wallet in Private Cloud first.",
        asset.short_label()
    ))
}

/// Explicitly overwrites a temporary heap secret buffer before freeing it.
fn wipe_secret_string(secret: &mut String) {
    // SAFETY: Writing zero bytes over an existing valid UTF-8 `Vec<u8>` buffer
    // before `clear()` preserves length/capacity invariants and prevents dead-store elimination.
    unsafe {
        let bytes = secret.as_bytes_mut();
        for b in bytes.iter_mut() {
            std::ptr::write_volatile(b, 0);
        }
    }
    secret.clear();
}

/// Deterministic privacy-safe key fingerprint derived exclusively from the stored SHA-256 hash.
fn format_key_fingerprint(sha256_hex: &str) -> String {
    let prefix: String = sha256_hex.chars().take(6).collect();
    format!("cloak-•••{prefix}")
}

/// Enforces Cloak `v0.6.3` fail-closed SecurityProfile invariants on `CloakConfig`.
fn enforce_core_profile_invariants(cfg: &mut CloakConfig) {
    let profile = cfg.security_profile();
    if profile.enforces_tor_and_cover() {
        cfg.firewall_snapshot.token_tor = true;
        cfg.firewall_snapshot.cover = true;
        cfg.firewall_snapshot.boundless_attribution = false;
    }
    if profile.enforces_prompt_rewriting()
        && cfg.firewall_snapshot.rewrite_mode == cloak_core::FirewallRewriteMode::Off
    {
        cfg.firewall_snapshot.rewrite_mode = cloak_core::FirewallRewriteMode::Automatic;
    }
    if !profile.allows_boundless_attribution() {
        cfg.firewall_snapshot.boundless_attribution = false;
    }
    if !profile.allows_route(cfg.default_route) {
        cfg.default_route = cloak_core::DoorRoute::Local;
    }
}

/// Deterministic local Privacy Shield preview backed 100% by `cloak_core`.
pub fn scrub_with_cloak_core(
    text: &str,
    mask_entities: bool,
    private_words_csv: &str,
) -> ScrubPreviewResult {
    let findings = PrivacyShield::detect_secrets(text);
    let mut secret_kinds = Vec::new();
    for f in findings {
        if !secret_kinds.iter().any(|k| k == &f.kind) {
            secret_kinds.push(f.kind);
        }
    }
    let private_terms = PrivacyShieldPolicy::parse_private_terms(private_words_csv);
    let result = ScrubEngine::scrub_text(text, mask_entities, &private_terms);
    let secret_count = result.secret_count.max(secret_kinds.len()) as u32;
    ScrubPreviewResult {
        scrubbed: result.scrubbed,
        secret_count,
        secret_kinds,
        entity_count: result.entity_count as u32,
    }
}

fn sync_tray_and_emit(app: &AppHandle, snapshot: &AppStateSnapshot) {
    if let (Some(tray), Some(runtime), Some(shown)) = (
        app.tray_by_id(TRAY_ID),
        app.try_state::<Arc<CloakRuntime>>(),
        app.try_state::<TrayShown>(),
    ) {
        // An unchanged menu is left alone, so one that is open is not replaced under the pointer.
        let contents = tray_contents(&runtime, snapshot);
        if let Ok(mut shown) = shown.0.lock()
            && *shown != contents
            && let Ok(menu) = tray_menu(app, &contents)
        {
            let _ = tray.set_menu(Some(menu));
            *shown = contents;
        }
    }
    let _ = app.emit(EVENT_STATE_CHANGED, snapshot);
}

// ---------------------------------------------------------------------------
// Phase-1 Tauri v2 IPC Commands (1–18 + Tripwire HUD)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_app_state(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    Ok(runtime.snapshot())
}

#[tauri::command]
async fn set_security_profile(
    profile: SecurityProfile,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    shielded_wallet: State<'_, Arc<shielded_wallet::ShieldedWalletManager>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev_token_tor = runtime.door_state.config().firewall_snapshot.token_tor;
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.set_security_profile(profile.into());
        enforce_core_profile_invariants(cfg);
    });
    if !updated_cfg.security_profile().allows_near() {
        runtime.trust_state.clear_checks();
    }
    runtime.save_config_and_sync(&updated_cfg)?;
    let mut tor_changed = false;
    if !updated_cfg.security_profile().allows_any_cloud() {
        let rt = Arc::clone(&runtime);
        let _ = tokio::task::spawn_blocking(move || {
            let _ = rt.stop_tor_daemon_internal();
            let _ = rt.stop_zkapi_vm_internal();
        })
        .await;
        runtime.invalidate_sender_client().await;
        tor_changed = true;
    } else if updated_cfg.firewall_snapshot.token_tor != prev_token_tor {
        runtime.invalidate_sender_client().await;
    }

    // End any live cloak-wallet engine + tunnel immediately so the new SecurityProfile applies at once.
    shielded_wallet.stop_session().await;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    if tor_changed {
        let _ = app.emit(EVENT_TOR_CHANGED, ());
    }
    Ok(snapshot)
}

#[tauri::command]
async fn apply_firewall_preset(
    preset: FirewallPreset,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    shielded_wallet: State<'_, Arc<shielded_wallet::ShieldedWalletManager>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev_cfg = runtime.door_state.config();
    let prev_profile = prev_cfg.security_profile();
    let prev_token_tor = prev_cfg.firewall_snapshot.token_tor;
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.apply_firewall_preset(preset.into());
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let tor_changed = updated_cfg.firewall_snapshot.token_tor != prev_token_tor;
    if tor_changed {
        runtime.invalidate_sender_client().await;
    }
    if updated_cfg.security_profile() != prev_profile
        || tor_changed
        || matches!(preset, FirewallPreset::Strict | FirewallPreset::Paranoid)
    {
        shielded_wallet.stop_session().await;
        runtime.trust_state.clear_checks();
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    if tor_changed {
        let _ = app.emit(EVENT_TOR_CHANGED, ());
    }
    Ok(snapshot)
}

#[tauri::command]
async fn update_firewall_rule(
    patch: FirewallRulePatch,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    shielded_wallet: State<'_, Arc<shielded_wallet::ShieldedWalletManager>>,
) -> Result<AppStateSnapshot, AppError> {
    let prev_cfg = runtime.door_state.config();
    let prev_token_tor = prev_cfg.firewall_snapshot.token_tor;
    let tor_patch_sent = patch.token_tor.is_some();
    let profile = prev_cfg.security_profile();
    if let Some(mode) = patch.rewrite_mode
        && profile.enforces_prompt_rewriting()
        && mode == FirewallRewriteMode::Off
    {
        return Err(AppError::SecurityProfileBlocked(
            "Rewrite wording stays on under zkAPI only.".to_string(),
        ));
    }
    if patch.token_tor == Some(false) && profile.enforces_tor_and_cover() {
        return Err(AppError::SecurityProfileBlocked(
            "Tor for Boundless & Venice stays on under zkAPI only.".to_string(),
        ));
    }
    if patch.cover == Some(false) && profile.enforces_tor_and_cover() {
        return Err(AppError::SecurityProfileBlocked(
            "Cover traffic stays on under zkAPI only.".to_string(),
        ));
    }
    if patch.boundless_attribution == Some(true) && !profile.allows_boundless_attribution() {
        return Err(AppError::SecurityProfileBlocked(
            "Boundless attribution is off unless Allowed connections is Cloud allowed.".to_string(),
        ));
    }

    let neural_pii_patch = patch.neural_pii;
    let core_patch: cloak_core::FirewallRulePatch = patch.into();
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.apply_firewall_patch(core_patch);
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    if let Some(enabled) = neural_pii_patch {
        if enabled {
            if runtime.neural_pii.is_installed_on_disk() {
                let mgr = Arc::clone(&runtime.neural_pii);
                let _ = tokio::task::spawn_blocking(move || mgr.refresh_install_state(true)).await;
            }
        } else {
            runtime.neural_pii.unload_model();
        }
    }
    if updated_cfg.firewall_snapshot.token_tor != prev_token_tor {
        runtime.invalidate_sender_client().await;
    }
    if tor_patch_sent || updated_cfg.firewall_snapshot.token_tor != prev_token_tor {
        shielded_wallet.stop_session().await;
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Returns the current install/load status of the on-device Smart masking (`NewmeanPII`) model.
#[tauri::command]
async fn get_neural_pii_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NeuralPiiStatusSnapshot, AppError> {
    Ok(runtime.neural_pii.snapshot())
}

/// Explicitly downloads (~12.1 MB, SHA-256 verified) and loads the on-device Smart masking
/// (`NewmeanPII`) model, enabling Smart masking in Cloak Firewall (`docs/windows-plan.md` row 42).
#[tauri::command]
async fn download_neural_pii_model(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NeuralPiiStatusSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.neural_pii = true;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let app_snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &app_snapshot);

    let status = runtime
        .neural_pii
        .download_and_load()
        .await
        .map_err(AppError::Model)?;
    let app_snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &app_snapshot);
    Ok(status)
}

/// Unloads and deletes the on-device Smart masking (`NewmeanPII`) model weights from disk,
/// and turns Smart masking off.
#[tauri::command]
async fn remove_neural_pii_model(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NeuralPiiStatusSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.neural_pii = false;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let _ = runtime.neural_pii.remove_model();
    let app_snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &app_snapshot);
    Ok(runtime.neural_pii.snapshot())
}

#[tauri::command]
async fn update_spend_policy(
    patch: SpendPolicyPatch,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let monthly_override = if patch.clear_monthly_limit == Some(true) {
        Some(None)
    } else {
        patch.monthly_limit_micro_usd.map(Some)
    };
    let parsed_networks = patch
        .allowed_networks
        .map(|list| list.iter().filter_map(|s| parse_network_id(s)).collect());

    let core_patch = CoreSpendPatch {
        enabled: patch.enabled,
        daily_limit_micro_usd: patch.daily_limit_micro_usd,
        monthly_limit_micro_usd: monthly_override,
        per_call_limit_micro_usd: patch.per_call_limit_micro_usd,
        allowed_networks: parsed_networks,
        allowed_providers: None,
        allowed_recipients: None,
    };

    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.apply_spend_policy_patch(core_patch);
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn set_door_paused(
    paused: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.door_paused = paused;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn set_local_voice_auto_speak(
    enabled: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.local_voice_auto_speak = enabled;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn set_local_use_downloaded_voice(
    enabled: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.local_use_downloaded_voice = enabled;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Saves the response effort local models that read one are asked for.
#[tauri::command]
async fn set_response_effort(
    effort: ResponseEffort,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.response_effort = effort;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Saves how long the built-in model may go unused before it leaves memory; it applies
/// from the model's next start.
#[tauri::command]
async fn set_free_memory(
    free_memory: FreeMemory,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.free_memory = free_memory;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Saves whether a built-in model that has an Unfiltered adapter starts with it; it applies
/// from the model's next start.
#[tauri::command]
async fn set_unfiltered_local(
    on: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.unfiltered_local = on;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Makes `shortcut` ("Ctrl+Shift+K") the Quick Bar's shortcut, or clears it with `None`.
/// Windows takes the new one before the old one goes, so one it refuses leaves the old one
/// working, with words in `quickBarRefusal` that say so (the Mac's `QuickPrompt.choose`).
fn choose_quick_bar_shortcut(
    app: &AppHandle,
    runtime: &CloakRuntime,
    shortcut: Option<String>,
) -> Result<(), AppError> {
    let keys = app.global_shortcut();
    let saved = runtime.door_state.config().quick_bar_shortcut;
    let held = saved
        .as_deref()
        .and_then(|text| text.parse::<Shortcut>().ok())
        .filter(|old| keys.is_registered(*old));
    let (refusal, chosen) = match shortcut {
        None => (None, Some(None)),
        Some(text) => {
            let new: Shortcut = text
                .parse()
                .map_err(|_| AppError::InvalidInput(format!("{text} isn't a shortcut.")))?;
            if held == Some(new) {
                (None, None)
            } else if keys.register(new).is_err() {
                let words = shortcut_refusal_message(&text, saved.as_deref(), held.is_some());
                (Some(words), None)
            } else {
                (None, Some(Some(text)))
            }
        }
    };
    if let Some(value) = chosen {
        if let Some(old) = held {
            let _ = keys.unregister(old);
        }
        let updated_cfg = runtime.door_state.update_config(|cfg| {
            cfg.quick_bar_shortcut = value;
        });
        runtime.save_config_and_sync(&updated_cfg)?;
    }
    *runtime
        .quick_bar_refusal
        .lock()
        .map_err(|_| AppError::StateLock)? = refusal;
    Ok(())
}

#[tauri::command]
async fn set_quick_bar_shortcut(
    shortcut: Option<String>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    choose_quick_bar_shortcut(&app, &runtime, shortcut)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Turns the daily update check on or off. Turned on, it looks at once, as Sparkle does when
/// its own setting is turned on (the Mac's `Updates.checksAutomatically`).
#[tauri::command]
async fn set_check_updates_automatically(
    on: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.check_updates_automatically = on;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    if on {
        tauri::async_runtime::spawn(look_for_update(app.clone()));
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Asks the update server whether a newer Windows build is out, as Check for updates does, and
/// keeps the version it names for General and the tray to offer. It installs nothing.
async fn look_for_update(app: AppHandle) {
    let found = match app.updater_builder().timeout(Duration::from_secs(15)).build() {
        Ok(updater) => updater.check().await,
        Err(err) => Err(err),
    };
    let Ok(update) = found else {
        session_log::note("update", "the automatic update check failed");
        return;
    };
    match &update {
        Some(update) => session_log::note("update", format!("version {} is available", update.version)),
        None => session_log::note("update", "this is the newest version"),
    }
    let runtime = app.state::<Arc<CloakRuntime>>();
    if let Ok(mut slot) = runtime.update_found.lock() {
        *slot = update.map(|update| update.version);
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
}

/// Moves the door for connected apps to another port on 127.0.0.1.
#[tauri::command]
async fn set_door_port(
    port: u16,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    runtime.move_door(port)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Try Again beside a door that couldn't open: it is turned again (`openDoor`,
/// `AgentsView.swift:205`).
#[tauri::command]
fn open_door_again(runtime: State<'_, Arc<CloakRuntime>>) {
    runtime.door_nudge.notify_one();
}

/// Clears finished receipts from the list; spending totals and limits stay.
#[tauri::command]
async fn clear_spend_receipts(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    runtime.door_state.clear_spend_receipts();
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Multi-rail Cloud Spend & Activity summary strictly separating DIEM daily credits,
/// USD account credits, on-chain stablecoins, zkAPI ETH, and unresolved holds.
#[tauri::command]
async fn get_cloud_spend_summary(
    timeframe: String,
    provider: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CloudSpendSummary, AppError> {
    let now = Utc::now();
    let receipts = runtime.door_state.all_spend_receipts();
    Ok(summarize_spend_receipts(&receipts, &timeframe, &provider, now))
}

/// Exports privacy-safe Cloud Spend & Activity receipts as CSV (RFC 4180, formula-hardened)
/// or JSON (`0600` owner-only permissions). Zero prompt, reply, title, or API key content.
#[tauri::command]
async fn export_cloud_spend_report(
    format: String,
    timeframe: String,
    provider: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Option<CloudSpendExportResultDto>, AppError> {
    let fmt_clean = format.trim().to_ascii_lowercase();
    let is_json = match fmt_clean.as_str() {
        "csv" => false,
        "json" => true,
        _ => {
            return Err(AppError::InvalidInput(
                "Export format must be 'csv' or 'json'.".to_string(),
            ));
        }
    };
    let now = Utc::now();
    let receipts = runtime.door_state.all_spend_receipts();
    let summary = summarize_spend_receipts(&receipts, &timeframe, &provider, now);
    let entry_count = summary.receipts.len();
    let bytes = if is_json {
        export_spend_receipts_json(&summary)
            .map_err(|e| AppError::Storage(format!("Failed to encode JSON report: {e}")))?
    } else {
        export_spend_receipts_csv(&summary).into_bytes()
    };
    let ext = if is_json { "json" } else { "csv" };
    let filter_name = if is_json { "JSON Report" } else { "CSV Spreadsheet" };
    let file_name = format!(
        "cloak-cloud-activity-{}.{ext}",
        now.format("%Y-%m-%dT%H-%M-%SZ")
    );
    let saved_path = tokio::task::spawn_blocking(move || -> Result<Option<String>, AppError> {
        let Some(picked) = app
            .dialog()
            .file()
            .set_title("Export Cloud Activity")
            .set_file_name(&file_name)
            .add_filter(filter_name, &[ext])
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|_| {
            AppError::Storage("Cloak can't save files to that location.".to_string())
        })?;
        write_owner_only_atomically(&path, &bytes).map_err(|_| {
            AppError::Storage("Couldn't write the activity export. Check free space and permissions.".to_string())
        })?;
        let display_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(file_name);
        Ok(Some(display_name))
    })
    .await
    .map_err(|_| AppError::Runtime("Export dialog ended unexpectedly.".to_string()))??;

    Ok(saved_path.map(|saved_name| CloudSpendExportResultDto {
        file_name: saved_name,
        entry_count,
        format: ext.to_string(),
    }))
}

/// Shows the kept copy of an unreadable spending ledger in File Explorer.
#[tauri::command]
async fn reveal_ledger_backup(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let backup = runtime
        .door_state
        .quarantined_spend_ledger()
        .ok_or_else(|| AppError::NotFound("No spending ledger backup.".to_string()))?;
    app.opener()
        .reveal_item_in_dir(&backup)
        .map_err(|_| {
            AppError::Runtime("Couldn't show the backup in File Explorer. Try again.".to_string())
        })
}

/// Starts a new, empty spending ledger after a quarantine; the backup stays on disk.
#[tauri::command]
async fn reset_spend_ledger(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    runtime.door_state.recover_corrupt_spend_ledger(0);
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Creates or updates a saved Project Profile (`ProjectProfile.swift`, plan row 25).
const PROJECT_GONE: &str = "That project is no longer saved.";
const APP_GONE: &str = "That app is no longer connected.";

/// The id of a project saved on this PC.
fn saved_project_id(cfg: &CloakConfig, raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw.trim())
        .ok()
        .filter(|id| cfg.project_by_id(*id).is_some())
        .ok_or_else(|| AppError::InvalidInput(PROJECT_GONE.to_string()))
}

#[tauri::command]
async fn upsert_project_profile(
    input: ProjectProfileInputDto,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let trimmed_name = input.name.trim();
    if trimmed_name.is_empty() {
        return Err(AppError::InvalidInput(
            "Project name cannot be empty.".to_string(),
        ));
    }
    if trimmed_name.chars().count() > 80 {
        return Err(AppError::InvalidInput(
            "Project name must be 80 characters or fewer.".to_string(),
        ));
    }
    let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Uuid::parse_str(raw)
            .map_err(|_| AppError::InvalidInput(PROJECT_GONE.to_string()))?,
        None => Uuid::new_v4(),
    };
    let now = Utc::now();
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        let created_at = cfg
            .project_profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.created_at)
            .unwrap_or(now);
        let profile = cloak_core::ProjectProfile {
            id,
            name: trimmed_name.to_string(),
            approved_folders: input.approved_folders.clone(),
            private_terms: input.private_terms.clone(),
            route: input.route.into(),
            door_model_override: input.door_model_override.clone(),
            local_notes: input.local_notes.clone(),
            created_at,
            updated_at: now,
        }
        .normalized();
        if let Some(existing) = cfg.project_profiles.iter_mut().find(|p| p.id == id) {
            *existing = profile;
        } else {
            cfg.project_profiles.push(profile);
        }
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Deletes a saved Project Profile and clears any active or per-app link to it.
#[tauri::command]
async fn delete_project_profile(
    project_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let id = Uuid::parse_str(project_id.trim())
        .map_err(|_| AppError::InvalidInput(PROJECT_GONE.to_string()))?;
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.project_profiles.retain(|p| p.id != id);
        if cfg.active_project_id == Some(id) {
            cfg.active_project_id = None;
        }
    });
    runtime.save_config_and_sync(&updated_cfg)?;

    let linked_apps: Vec<Uuid> = runtime
        .door_state
        .list_apps()
        .into_iter()
        .filter(|a| a.policy.project_id == Some(id))
        .map(|a| a.id)
        .collect();
    for app_id in linked_apps {
        let _ = runtime.update_app_policy(app_id, |policy| {
            if policy.project_id == Some(id) {
                policy.project_id = None;
            }
        });
    }

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Sets or clears the active Project Profile (`None` = Default global profile).
#[tauri::command]
async fn set_active_project_profile(
    project_id: Option<String>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let parsed = match project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(saved_project_id(&runtime.door_state.config(), raw)?),
        None => None,
    };
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.active_project_id = parsed;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Saves the model every connected app is given when its own rules name none.
#[tauri::command]
async fn set_door_model(
    model: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.door_model = model.trim().to_string();
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Lists Venice's Anonymous models beside its Private and TEE ones, in Chat and for
/// connected apps, or stops listing them (the Mac's `veniceAllTiers`).
#[tauri::command]
async fn set_venice_all_tiers(
    on: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.venice_all_tiers = on;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Sets how new Venice chats are paid: the Venice wallet or the saved key. A chat
/// already begun keeps its own choice (the Mac's `venicePays`).
#[tauri::command]
async fn set_venice_pays(
    pays: VenicePays,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.venice_pays = pays;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Sets how long a passed NEAR hardware check is used again before NEAR is
/// checked anew, for Chat, Verify, briefs and connected apps (the Mac's
/// `proofFreshness`).
#[tauri::command]
async fn set_proof_freshness(
    freshness: ProofFreshness,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.proof_freshness = freshness;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Puts every setting back to its default, forgets the approved folders and turns
/// Launch at login off, as the Mac's Restore Defaults; wallets, keys, chats, connected
/// apps, downloaded models and spending stay. The door moves to its default port last, so a port another app holds
/// is refused once everything else is back. The Quick Bar goes back to its default
/// shortcut first; when Windows refuses that one, the shortcut in use keeps working.
#[tauri::command]
async fn restore_defaults(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    choose_quick_bar_shortcut(&app, &runtime, CloakConfig::default().quick_bar_shortcut)?;
    runtime.restore_settings()?;
    runtime.invalidate_sender_client().await;
    let rt = Arc::clone(&runtime);
    let forgotten = tokio::task::spawn_blocking(move || rt.forget_rag_folders())
        .await
        .map_err(AppError::from)
        .and_then(std::convert::identity);
    let moved = runtime.move_door(DEFAULT_DOOR_PORT);
    let login = login_item::turn(false).map(|_| ());
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    forgotten.and(moved).and(login).map(|()| snapshot)
}

/// Records that the welcome tour has been shown, so it opens by itself only once.
#[tauri::command]
async fn mark_welcomed(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.welcomed = true;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Records that the 3-step Coding-Agent Protection Quickstart has been completed,
/// settling the Chat-bar shield icon into its quiet completed state.
#[tauri::command]
async fn mark_coding_agent_quickstart_completed(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.completed_coding_agent_quickstart = true;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Each Smart Private Cloud preset's cloud provider for Chat, in the Mac's
/// order Coding, Reasoning, Quick.
#[tauri::command]
async fn smart_private_suggestions(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<SmartPrivateSuggestionDto>, AppError> {
    runtime.smart_private_suggestions().await
}

/// Saves the Smart Private Cloud preset picked in Chat, whose order connected
/// apps fail over in (the Mac's `applySmartPrivate`). The tray's pinned apps name the
/// provider that order gives them.
#[tauri::command]
async fn set_smart_private_preset(
    preset: SmartPrivatePreset,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let updated_cfg = runtime
        .door_state
        .update_config(|cfg| cfg.smart_private_preset = preset);
    runtime.save_config_and_sync(&updated_cfg)?;
    sync_tray_and_emit(&app, &runtime.snapshot());
    Ok(())
}

/// Saves the model picked in Chat for one cloud provider, so new chats start on it.
#[tauri::command]
async fn set_chat_model(
    route: DoorRoute,
    model: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let core_route: cloak_core::DoorRoute = route.into();
    let model = model.trim().to_string();
    if !core_route.is_cloud() || model.is_empty() {
        return Err(AppError::InvalidInput(
            "Pick a model for a cloud provider.".to_string(),
        ));
    }
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.chat_models.insert(core_route, model);
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn set_default_route(
    route: DoorRoute,
    smart_auto_failover: Option<bool>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let core_route: cloak_core::DoorRoute = route.into();
    let profile = runtime.door_state.config().security_profile();
    if let Some(refusal) = profile.route_refusal(core_route) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }

    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.default_route = core_route;
        if let Some(failover) = smart_auto_failover {
            cfg.smart_auto_failover = failover;
        }
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn detect_coding_tools(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<DetectedCodingTool>, AppError> {
    let home = runtime.home_dir.clone();
    let port = runtime.door_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let openai_base_url = format!("{base_url}/v1");

    let tools = tokio::task::spawn_blocking(move || {
        let mut combined =
            LocalToolDetector::detect_installed(&home, &base_url, &openai_base_url, None, true);
        let mut seen: HashSet<(String, bool)> =
            combined.iter().map(|t| (t.id.clone(), t.wsl)).collect();
        for wsl_tool in LocalToolDetector::detect_wsl_tools() {
            if seen.insert((wsl_tool.id.clone(), wsl_tool.wsl)) {
                combined.push(wsl_tool);
            }
        }
        combined
            .into_iter()
            .map(DetectedCodingTool::from)
            .collect::<Vec<_>>()
    })
    .await?;

    Ok(tools)
}

#[tauri::command]
async fn wire_coding_tool(
    tool_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<WireOutcome, AppError> {
    let rt = Arc::clone(&runtime);
    let outcome = tokio::task::spawn_blocking(move || rt.wire_coding_tool_internal(&tool_id))
        .await??;

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(outcome)
}

#[tauri::command]
async fn unwire_coding_tool(
    tool_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    let rt = Arc::clone(&runtime);
    let removed = tokio::task::spawn_blocking(move || rt.unwire_coding_tool_internal(&tool_id))
        .await??;

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(removed)
}

#[tauri::command]
async fn test_door_connection(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<DoorConnectionCheck, AppError> {
    let cfg = runtime.door_state.config();
    let port = runtime.door_port();
    let live = verify_door_connection(port, None).await;

    if !live.ok {
        return Ok(DoorConnectionCheck::from(live));
    }

    if cfg.door_paused {
        return Ok(DoorConnectionCheck {
            ok: false,
            status_code: 503,
            latency_ms: live.latency_ms,
            summary: format!(
                "503 Paused · 127.0.0.1:{port} reachable ({}ms), but Connected Apps are paused.",
                live.latency_ms
            ),
        });
    }

    let fw = &cfg.firewall_snapshot;
    let shield = if fw.block_secrets && fw.mask_entities {
        "Privacy Shield ON"
    } else if fw.block_secrets {
        "Secrets blocked · Masking OFF"
    } else {
        "Custom Firewall"
    };

    Ok(DoorConnectionCheck {
        ok: true,
        status_code: live.status_code,
        latency_ms: live.latency_ms,
        summary: format!(
            "200 OK · {}ms · 127.0.0.1:{port} · {shield}",
            live.latency_ms
        ),
    })
}

#[tauri::command]
async fn list_connected_apps(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<ConnectedAppDto>, AppError> {
    Ok(runtime.list_connected_apps_dto())
}

#[tauri::command]
async fn create_connected_app(
    name: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CreatedAppResponse, AppError> {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "App name cannot be empty.".to_string(),
        ));
    }
    if trimmed.len() > 80 {
        return Err(AppError::InvalidInput(
            "App name must be 80 characters or fewer.".to_string(),
        ));
    }

    let created = runtime.create_connected_app_internal(trimmed)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(created)
}

#[tauri::command]
async fn remove_connected_app(
    app_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    let uuid = Uuid::parse_str(app_id.trim())
        .map_err(|_| AppError::InvalidInput(APP_GONE.to_string()))?;
    let removed = runtime.remove_connected_app_internal(uuid)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(removed)
}

#[tauri::command]
async fn set_app_pinned(
    app_id: String,
    pinned: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let uuid = Uuid::parse_str(app_id.trim())
        .map_err(|_| AppError::InvalidInput(APP_GONE.to_string()))?;
    runtime.update_app_policy(uuid, |policy| policy.pinned_to_menu_bar = pinned)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(())
}

/// Pauses or resumes one connected app without touching other apps or Chat
/// (`Door.setAppPaused` on the Mac).
#[tauri::command]
async fn set_app_paused(
    app_id: String,
    paused: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let uuid = Uuid::parse_str(app_id.trim())
        .map_err(|_| AppError::InvalidInput(APP_GONE.to_string()))?;
    runtime.update_app_policy(uuid, |policy| policy.is_paused = paused)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(())
}

/// Saves one connected app's rules from its rules dialog, keeping its tray pin
/// (`AppPolicySheet` and `Door.updateAppPolicy` on the Mac).
#[tauri::command]
async fn set_app_rules(
    app_id: String,
    rules: AppRulesDto,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let uuid = Uuid::parse_str(app_id.trim())
        .map_err(|_| AppError::InvalidInput(APP_GONE.to_string()))?;
    let project_id = match rules
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(saved_project_id(&runtime.door_state.config(), raw)?),
        None => None,
    };
    runtime.update_app_policy(uuid, |policy| {
        if let Some(local_only) = rules.local_only {
            policy.local_only = local_only;
        }
        policy.route = rules.route.map(Into::into);
        let model = rules.model_override.trim();
        policy.model_override = (!model.is_empty()).then(|| model.to_string());
        policy.allowed_alternatives.clear();
        for alternative in rules.allowed_alternatives.into_iter().map(Into::into) {
            if policy.route != Some(alternative)
                && !policy.allowed_alternatives.contains(&alternative)
            {
                policy.allowed_alternatives.push(alternative);
            }
        }
        policy.daily_limit_micro_usd = rules.daily_limit_micro_usd;
        policy.monthly_limit_micro_usd = rules.monthly_limit_micro_usd;
        policy.per_request_limit_micro_usd = rules.per_request_limit_micro_usd;
        policy.project_id = project_id;
        policy.is_paused = rules.paused;
    })?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(())
}

#[tauri::command]
async fn list_recent_activity(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<ActivityEntryDto>, AppError> {
    Ok(runtime.merged_recent_activity())
}

#[tauri::command]
async fn scrub_preview(
    text: String,
    mask_entities: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ScrubPreviewResult, AppError> {
    Ok(runtime.scrub_text(&text, mask_entities))
}

/// Answers one Chat turn. Reply text that arrives in pieces goes to `on_reply`
/// as it comes; the response is the turn's whole result. Until it returns,
/// `stop_chat_turn` with the same turn id ends the request.
#[tauri::command]
async fn send_chat_turn(
    request: ChatTurnRequest,
    on_reply: Channel<String>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ChatTurnResponse, AppError> {
    let turn = request.turn_id;
    let (stop, stopped) = watch::channel(false);
    runtime
        .chat_turns
        .lock()
        .map_err(|_| AppError::StateLock)?
        .insert(turn, stop);
    let response = answer_chat_turn(request, &on_reply, stopped, &app, &runtime).await;
    runtime
        .chat_turns
        .lock()
        .map_err(|_| AppError::StateLock)?
        .remove(&turn);
    response
}

/// Stops a Chat turn while it is being answered: its request is dropped, which
/// closes the connection to the provider (or ends the NEAR helper, or hangs up
/// on `cloak-pay`). A turn that has already ended, or a Boundless Tempo turn
/// whose payment exchange is under way, is left as it is.
#[tauri::command]
async fn stop_chat_turn(
    turn_id: Uuid,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    if let Some(stop) = runtime
        .chat_turns
        .lock()
        .map_err(|_| AppError::StateLock)?
        .get(&turn_id)
    {
        stop.send_replace(true);
    }
    Ok(())
}

/// Resolves once the person stops the turn.
async fn stop_pressed(mut stopped: watch::Receiver<bool>) {
    let _ = stopped.wait_for(|stopped| *stopped).await;
}

/// `work`'s result, or `None` when the person stops the turn first. A stop
/// that has already come leaves `work` unstarted; a later one drops it.
async fn unless_stopped<T>(
    stopped: &watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = stop_pressed(stopped.clone()) => None,
        done = work => Some(done),
    }
}

/// The exact request a cloud Chat turn would send, worked out on this PC by
/// the same steps as `send_chat_turn`. Nothing is sent and nothing is recorded.
#[tauri::command]
async fn review_chat_turn(
    request: ChatTurnRequest,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ChatTurnReviewDto, AppError> {
    if request.route == DoorRoute::Local {
        return Err(AppError::InvalidInput(
            "Local AI requests stay on this PC.".to_string(),
        ));
    }
    let cfg = runtime.door_state.config();
    let turn = prepare_turn(&request, &cfg, &runtime).await?;
    if blocks_before_send(
        &request,
        cfg.firewall_snapshot.block_secrets,
        turn.scrub.secret_count,
    ) {
        return Ok(ChatTurnReviewDto::Blocked {
            reason: secret_block_reason(&turn.scrub),
            neural_pii_blocked: false,
        });
    }
    let cloud = match prepare_cloud_request(&request, &cfg, &turn, &runtime.neural_pii)? {
        CloudPrepareOutcome::Ready(cloud) => cloud,
        CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => {
            return Ok(ChatTurnReviewDto::Blocked {
                reason: message,
                neural_pii_blocked: true,
            });
        }
    };
    let earlier = protected_earlier(&cloud.body).ok_or_else(unreadable_message)?;
    // Zero-network pre-send cost estimate (strictly excluded from `cloud.fingerprint`).
    let mut est_messages: Vec<String> = earlier.iter().map(|m| m.content.clone()).collect();
    est_messages.push(cloud.sent.message.clone());
    let (has_venice_key, has_surplus_key) = runtime
        .credentials
        .lock()
        .map(|g| (g.has_venice_key(), g.has_surplus_key()))
        .unwrap_or((false, false));
    let cost_estimate = Some(Box::new(runtime.parity.estimate_turn_cost_internal(
        request.route,
        &request.model,
        &est_messages,
        &cfg,
        has_venice_key,
        has_surplus_key,
    )));
    Ok(ChatTurnReviewDto::Ready {
        earlier,
        request: Box::new(cloud.sent),
        fingerprint: cloud.fingerprint,
        cost_estimate,
        degraded_privacy_reason: cloud.degraded_privacy_reason,
    })
}

/// Said when a reviewed request changed before it was sent (`Chat.swift:1984`).
const REVIEW_CHANGED: &str =
    "The text, route, or context changed after preview. Review the updated request before sending.";

/// What a Chat turn carries before anything leaves this PC: its earlier
/// messages, the local notes found for it, and the secret scan of all of it.
struct PreparedTurn<'r> {
    prompt: &'r str,
    history: &'r [ChatHistoryMessage],
    rag_hits: Vec<cloak_core::RagHit>,
    rag_context: Option<String>,
    scrub: ScrubPreviewResult,
}

/// Checks a Chat turn against the security profile, the attached-files rule
/// and the spend ledger, then finds its local notes and scans everything it
/// would send. Nothing leaves this PC and nothing is recorded.
async fn prepare_turn<'r>(
    request: &'r ChatTurnRequest,
    cfg: &CloakConfig,
    runtime: &Arc<CloakRuntime>,
) -> Result<PreparedTurn<'r>, AppError> {
    let trimmed = request.prompt.trim();
    let has_local_images = request.route == DoorRoute::Local
        && request
            .attachments
            .iter()
            .any(|a| a.kind == ChatAttachmentKind::Image && a.image_data_base64.is_some());
    let written: &'r str = if trimmed.is_empty() {
        if has_local_images {
            "Describe what you see in the attached image."
        } else {
            return Err(AppError::InvalidInput("Prompt cannot be empty.".to_string()));
        }
    } else {
        trimmed
    };
    let core_route: cloak_core::DoorRoute = request.route.into();

    // 1. Fail-closed SecurityProfile check BEFORE any rewrite, RAG, or upstream dispatch.
    if let Some(refusal) = cfg.security_profile().route_refusal(core_route) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    // The wording that leaves: everything below reads, scans and sends this text only.
    let prompt = sent_text(
        request.route,
        written,
        &request.wording,
        cfg.firewall_snapshot.rewrite_mode,
        cfg.security_profile(),
    )?;
    // Attached files & images stay on this PC: only Local AI reads them, as on the Mac.
    if !attachments_stay_local(request) {
        return Err(AppError::InvalidInput(
            "Attached files stay on this PC. Use them in a Local AI chat.".to_string(),
        ));
    }
    if request.route == DoorRoute::Local {
        validate_local_image_limits(&request.attachments)?;
    }

    // 2. Fail-closed SpendLedger corruption gate on paid cloud rails.
    let spend_snap = runtime.door_state.spend_snapshot();
    if core_route.uses_spend_ledger() && spend_snap.corruption.is_some() {
        return Err(AppError::SecurityProfileBlocked(
            "Paid cloud requests stay blocked until you reset the ledger in Apps & Firewall."
                .to_string(),
        ));
    }

    // 3. Optional local SQLite FTS5 RAG retrieval (strictly on-device). A chat
    //    continued from a local chat never carries local notes. An active project
    //    searches only its own approved folders, and none when it has none.
    let rag_hits = if !request.continued && request.use_rag {
        let rt_rag = Arc::clone(runtime);
        let q = prompt.to_string();
        let approved = cfg.active_project().map(|p| p.approved_folders.clone());
        tokio::task::spawn_blocking(move || rt_rag.search_rag_scoped(&q, 4, approved.as_deref()))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let rag_context = (!rag_hits.is_empty())
        .then(|| LocalFolderRagIndex::format_context_block(&rag_hits, MAX_RAG_CONTEXT_CHARS));

    let history = recent_history(&request.history);
    let scan = chat_scan_text(prompt, &request.attachments, rag_context.as_deref(), history);
    let effective_private_words = cfg.effective_private_words(None);
    let scrub = scrub_with_cloak_core(
        &scan,
        cfg.firewall_snapshot.mask_entities,
        &effective_private_words,
    );
    Ok(PreparedTurn {
        prompt,
        history,
        rag_hits,
        rag_context,
        scrub,
    })
}

/// The new message's text that leaves this PC (`Chat.Turn.sent`): the reworded
/// text, or the message as written. To a route that rewords it goes as written
/// only after Send Original Text for this turn, or with Never reword on, and
/// never under a security profile that locks rewording on
/// (`Chat.originalBlock`). Anything else is refused before a byte leaves.
fn sent_text<'r>(
    route: DoorRoute,
    written: &'r str,
    wording: &'r TurnWording,
    rewrite_mode: cloak_core::FirewallRewriteMode,
    profile: cloak_core::SecurityProfile,
) -> Result<&'r str, AppError> {
    let locked = || {
        AppError::SecurityProfileBlocked(format!(
            "Prompt rewriting is locked ON with the '{}' security profile.",
            profile.title()
        ))
    };
    match wording {
        TurnWording::Reworded { text } if text.trim().is_empty() => {
            Err(AppError::InvalidInput("Reword it to send.".to_string()))
        }
        TurnWording::Reworded { text } => Ok(text.trim()),
        TurnWording::Original if profile.enforces_prompt_rewriting() => Err(locked()),
        TurnWording::Original => Ok(written),
        TurnWording::AsWritten if !route.rewords() => Ok(written),
        TurnWording::AsWritten if profile.enforces_prompt_rewriting() => Err(locked()),
        TurnWording::AsWritten if rewrite_mode == cloak_core::FirewallRewriteMode::Off => {
            Ok(written)
        }
        TurnWording::AsWritten => Err(AppError::InvalidInput(
            "Rewording is on, so this message goes only once it is reworded on this PC."
                .to_string(),
        )),
    }
}

/// The exact request a cloud rail sends for a turn, and what the person is
/// shown of it. `review_chat_turn` and `send_chat_turn` both build it here.
struct CloudRequest {
    /// The protected body; every rail sends these bytes as they are.
    body: Vec<u8>,
    masked_count: usize,
    redaction_map: RedactionMap,
    /// Placeholders in the reply are put back on this PC.
    restores: bool,
    sent: SentRequestDto,
    fingerprint: String,
    /// How a Venice turn is paid: the chat's own choice, else the setting.
    pays: VenicePays,
    /// Non-empty when Smart masking was unavailable and this turn proceeded regex-only.
    degraded_privacy_reason: Option<String>,
}

enum CloudPrepareOutcome {
    Ready(Box<CloudRequest>),
    NeuralPiiBlocked { reason: String, message: String },
}

/// Builds the cloud request for a prepared turn: its messages, then the body
/// Privacy Shield protects, then what the person is shown of it.
fn prepare_cloud_request(
    request: &ChatTurnRequest,
    cfg: &CloakConfig,
    turn: &PreparedTurn,
    neural_pii: &cloak_core::NeuralPiiManager,
) -> Result<CloudPrepareOutcome, AppError> {
    let scrub_secrets = request.allow_scrub_and_send && turn.scrub.secret_count > 0;
    let messages = cloud_chat_messages(
        turn.rag_context.as_deref(),
        turn.history,
        turn.prompt,
        scrub_secrets,
    );

    // Venice's reply streams in as it is written. NEAR's helper and the zkAPI
    // VM answer whole, and so does Boundless Tempo's payment exchange.
    let mut asked = json!({
        "model": request.model,
        "messages": messages,
        "stream": request.route == DoorRoute::Venice
    });
    // The Mac's Venice chat body (`Venice.body`, `Venice.swift:533`): Venice
    // adds no instruction of its own, keeps any thinking out of the answer
    // and searches nothing.
    if request.route == DoorRoute::Venice {
        asked["venice_parameters"] = json!({
            "include_venice_system_prompt": false,
            "strip_thinking_response": true,
            "enable_web_search": "off"
        });
    }
    let raw_openai_body = serde_json::to_vec(&asked)
        .map_err(|_| AppError::InvalidInput("Couldn't send this message. Try again.".to_string()))?;

    let mut shield_policy = cfg.privacy_shield_policy();
    if request.allow_scrub_and_send {
        // User explicitly confirmed Scrub & Send; secrets were already scrubbed above.
        shield_policy.block_secrets = false;
    }
    if request.allow_degraded_neural {
        // User explicitly confirmed Send Regex-Only for this turn.
        shield_policy.neural_pii_failure_policy =
            cloak_core::NeuralPIIFailurePolicy::AllowDegradedRegexOnly;
    }
    let mut redaction_map = RedactionMap::new();
    let protected = match PrivacyShield::protect_request_json_with_neural(
        &raw_openai_body,
        &mut redaction_map,
        &shield_policy,
        Some(neural_pii),
    ) {
        Ok(protected) => protected,
        Err(PrivacyShieldError::NeuralPiiUnavailable { reason, message }) => {
            return Ok(CloudPrepareOutcome::NeuralPiiBlocked { reason, message });
        }
        Err(PrivacyShieldError::SecretBlocked { message, .. }) => {
            return Err(AppError::SecurityProfileBlocked(message));
        }
        Err(other) => return Err(AppError::InvalidInput(other.to_string())),
    };

    let pays = request.pays.unwrap_or(cfg.venice_pays);
    let (spending_method, spending_detail) = request.route.spending(pays);
    let mut note_files: Vec<String> = Vec::new();
    for hit in &turn.rag_hits {
        if !note_files.contains(&hit.relative_path) {
            note_files.push(hit.relative_path.clone());
        }
    }
    let fw = &cfg.firewall_snapshot;
    let sent = SentRequestDto {
        turn_id: request.turn_id.to_string(),
        sent_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        route: request.route,
        model: request.model.clone(),
        destination: request.route.destination_host().to_string(),
        via_tor: match request.route {
            DoorRoute::Near => fw.near_tor,
            DoorRoute::Zkapi => true,
            _ => fw.token_tor,
        },
        message: protected_prompt(&protected.data).ok_or_else(unreadable_message)?,
        rewritten_locally: matches!(request.wording, TurnWording::Reworded { .. }),
        masked_count: protected.masked_count as u32,
        masked_kinds: masked_kinds(&redaction_map),
        secrets_scrubbed: if scrub_secrets { turn.scrub.secret_count } else { 0 },
        secret_kinds: if scrub_secrets {
            turn.scrub.secret_kinds.clone()
        } else {
            Vec::new()
        },
        earlier_messages: turn.history.len() as u32,
        note_files,
        spending_method: spending_method.to_string(),
        spending_detail: spending_detail.to_string(),
    };
    let fingerprint = request_fingerprint(&sent, &protected.data);
    Ok(CloudPrepareOutcome::Ready(Box::new(CloudRequest {
        body: protected.data,
        masked_count: protected.masked_count,
        redaction_map,
        restores: shield_policy.mask_entities,
        sent,
        fingerprint,
        pays,
        degraded_privacy_reason: protected.degraded_privacy_reason,
    })))
}

/// What a reviewed request is held to at sending: its route, whether it goes
/// over Tor, what pays for it, and every byte of the body the provider receives.
fn request_fingerprint(sent: &SentRequestDto, body: &[u8]) -> String {
    let mut bytes =
        format!("{:?} {} {}\n", sent.route, sent.via_tor, sent.spending_method).into_bytes();
    bytes.extend_from_slice(body);
    sha256_hex(&bytes)
}

/// Whether a turn goes out as the person reviewed it. A turn sent without a
/// review has nothing to match.
fn matches_review(request: &ChatTurnRequest, cloud: &CloudRequest) -> bool {
    request
        .reviewed
        .as_ref()
        .is_none_or(|reviewed| *reviewed == cloud.fingerprint)
}

/// Why the secret scan stopped a cloud turn.
fn secret_block_reason(scrub: &ScrubPreviewResult) -> String {
    let secrets = if scrub.secret_count == 1 {
        "1 secret".to_string()
    } else {
        format!("{} secrets", scrub.secret_count)
    };
    format!(
        "Blocked before leaving this PC: detected {secrets} ({}). Scrub secrets or switch to Local AI.",
        scrub.secret_kinds.join(", ")
    )
}

fn unreadable_message() -> AppError {
    AppError::InvalidInput("Could not read the outgoing message.".to_string())
}

async fn answer_chat_turn(
    request: ChatTurnRequest,
    on_reply: &Channel<String>,
    stopped: watch::Receiver<bool>,
    app: &AppHandle,
    runtime: &Arc<CloakRuntime>,
) -> Result<ChatTurnResponse, AppError> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let turn = prepare_turn(&request, &cfg, runtime).await?;
    let citations: Option<Vec<RagCitationDto>> = (!turn.rag_hits.is_empty())
        .then(|| turn.rag_hits.iter().map(RagCitationDto::from).collect());

    let fw = &cfg.firewall_snapshot;
    let now = Utc::now().to_rfc3339();
    let turn_id = request.turn_id.to_string();

    // 4. Fail-closed Secret Tripwire for cloud routes when Block secrets is ON.
    if blocks_before_send(&request, fw.block_secrets, turn.scrub.secret_count) {
        let scrub = turn.scrub;
        let kinds_joined = scrub.secret_kinds.join(", ");
        let reason = secret_block_reason(&scrub);

        runtime.record_ui_activity(ActivityEntryDto {
            id: turn_id.clone(),
            timestamp: now.clone(),
            app_name: "Cloak Chat".to_string(),
            route: request.route,
            model: request.model.clone(),
            status: "blocked".to_string(),
            secrets_blocked: scrub.secret_count,
            entities_masked: scrub.entity_count,
            secret_kinds: scrub.secret_kinds.clone(),
            cost_micro_usd: 0,
            summary: match scrub.secret_count {
                1 => format!("Blocked 1 secret before {}", request.route.display_name()),
                n => format!(
                    "Blocked {n} secrets before {}",
                    request.route.display_name()
                ),
            },
            destination_host: request.route.destination_host().to_string(),
            privacy_mode: "Blocked before sending".to_string(),
            signature_status: None,
            redacted_wire_preview: format!("Found {kinds_joined}. Nothing was sent."),
        });

        if fw.tripwire_hud {
            let prompt_event = TripwirePromptEvent {
                id: turn_id.clone(),
                app_name: "Cloak Chat".to_string(),
                destination: request.route.display_name().to_string(),
                secret_kinds: scrub.secret_kinds.clone(),
                can_reroute_local: true,
                timeout_seconds: 8,
            };
            let _ = present_tripwire_hud(app, runtime, prompt_event);
        }

        let snapshot = runtime.snapshot();
        sync_tray_and_emit(app, &snapshot);

        return Ok(ChatTurnResponse {
            id: turn_id,
            route: request.route,
            model: request.model,
            reply: reason.clone(),
            blocked: true,
            block_reason: Some(reason),
            failure: None,
            stopped: false,
            secrets_detected: scrub.secret_count,
            secret_kinds: scrub.secret_kinds,
            entities_masked: scrub.entity_count,
            cost_micro_usd: 0,
            tokens: None,
            restored_count: 0,
            near_signature: None,
            sent_request: None,
            guarantees: vec!["Nothing sent".to_string(), "Secret never saved".to_string()],
            timestamp: now,
            citations,
            attestation_summary: None,
            surplus_receipt: None,
            usage_receipt: None,
            neural_pii_blocked: false,
            degraded_privacy_reason: None,
        });
    }

    // 5. Local AI: real loopback inference on 127.0.0.1 (Ollama / LM Studio / llama-server).
    // Local project notes, USER.md/MEMORY.md, basic PC info, and images are strictly Local AI only.
    if request.route == DoorRoute::Local {
        let scrub = turn.scrub;
        let local_context = local_memory::build_local_context_prefix(&runtime.data_dir, &cfg);
        let messages = local_chat_messages(
            local_context.as_deref(),
            turn.rag_context.as_deref(),
            turn.history,
            turn.prompt,
            &request.attachments,
        );
        let answering = dispatch_local_loopback(
            runtime,
            &cfg,
            &request.model,
            &messages,
            scrub.secret_count,
            |piece| {
                let _ = on_reply.send(piece.to_string());
            },
        );
        let LocalReply {
            reply,
            model: used_model,
            mut guarantees,
            failure,
            stopped: local_stopped,
        } = unless_stopped(&stopped, answering)
            .await
            .unwrap_or_else(|| LocalReply::stopped(&request.model));
        if let Some(ref cites) = citations {
            guarantees.push(citations_chip(cites.len()));
        }

        runtime.record_ui_activity(ActivityEntryDto {
            id: turn_id.clone(),
            timestamp: now.clone(),
            app_name: "Cloak Chat".to_string(),
            route: DoorRoute::Local,
            model: used_model.clone(),
            status: "allowed".to_string(),
            secrets_blocked: 0,
            entities_masked: 0,
            secret_kinds: Vec::new(),
            cost_micro_usd: 0,
            summary: match (local_stopped, failure) {
                (true, _) => "Stopped before Local AI finished",
                (false, None) => "Answered locally on this PC · $0.00",
                (false, Some(_)) => "Local AI did not answer",
            }
            .to_string(),
            destination_host: DoorRoute::Local.destination_host().to_string(),
            privacy_mode: guarantees.join(" · "),
            signature_status: None,
            redacted_wire_preview: "Answered on this PC. Nothing left this PC.".to_string(),
        });

        let snapshot = runtime.snapshot();
        sync_tray_and_emit(app, &snapshot);

        return Ok(ChatTurnResponse {
            id: turn_id,
            route: DoorRoute::Local,
            model: used_model,
            reply,
            blocked: false,
            block_reason: None,
            failure,
            stopped: local_stopped,
            secrets_detected: scrub.secret_count,
            secret_kinds: scrub.secret_kinds,
            entities_masked: 0,
            cost_micro_usd: 0,
            tokens: None,
            restored_count: 0,
            near_signature: None,
            sent_request: None,
            guarantees,
            timestamp: now,
            citations,
            attestation_summary: None,
            surplus_receipt: None,
            usage_receipt: None,
            neural_pii_blocked: false,
            degraded_privacy_reason: None,
        });
    }

    // 6. The scrubbed, alias-protected request, built by the same steps as a
    // review. A reviewed request goes out only as the person saw it.
    let prepared = match prepare_cloud_request(&request, &cfg, &turn, &runtime.neural_pii)? {
        CloudPrepareOutcome::Ready(prepared) => prepared,
        CloudPrepareOutcome::NeuralPiiBlocked { reason, message } => {
            runtime.record_ui_activity(ActivityEntryDto {
                id: turn_id.clone(),
                timestamp: now.clone(),
                app_name: "Cloak Chat".to_string(),
                route: request.route,
                model: request.model.clone(),
                status: "blocked".to_string(),
                secrets_blocked: 0,
                entities_masked: 0,
                secret_kinds: Vec::new(),
                cost_micro_usd: 0,
                summary: format!(
                    "Blocked before {} (Smart masking unavailable)",
                    request.route.display_name()
                ),
                destination_host: request.route.destination_host().to_string(),
                privacy_mode: "Smart masking unavailable · Blocked".to_string(),
                signature_status: None,
                redacted_wire_preview: format!("{reason} Nothing was sent."),
            });
            let snapshot = runtime.snapshot();
            sync_tray_and_emit(app, &snapshot);
            return Ok(ChatTurnResponse {
                id: turn_id,
                route: request.route,
                model: request.model.clone(),
                reply: message.clone(),
                blocked: true,
                block_reason: Some(message),
                failure: Some(ChatTurnFailure::NotSent),
                stopped: false,
                secrets_detected: turn.scrub.secret_count,
                secret_kinds: turn.scrub.secret_kinds,
                entities_masked: 0,
                cost_micro_usd: 0,
                tokens: None,
                restored_count: 0,
                near_signature: None,
                sent_request: None,
                guarantees: vec![
                    "Nothing sent".to_string(),
                    "Smart masking unavailable".to_string(),
                ],
                timestamp: now,
                citations,
                attestation_summary: None,
                surplus_receipt: None,
                usage_receipt: None,
                neural_pii_blocked: true,
                degraded_privacy_reason: Some(reason),
            });
        }
    };
    if !matches_review(&request, &prepared) {
        return Err(AppError::InvalidInput(REVIEW_CHANGED.to_string()));
    }
    let scrub = turn.scrub;
    // What the provider receives, shown to the person while the turn waits. It is
    // emitted just before each rail's request leaves this PC, and never for a turn
    // that stops before then.
    let CloudRequest {
        body,
        masked_count,
        redaction_map,
        restores,
        sent: sent_request,
        pays,
        degraded_privacy_reason,
        ..
    } = *prepared;
    let requested_model = request.model.clone();
    let sent = AtomicBool::new(false);
    let announce_sending = || {
        sent.store(true, Ordering::SeqCst);
        let _ = app.emit(EVENT_CHAT_OUTGOING, &sent_request);
    };
    let stopped_reply =
        |rail: &str, guarantees| CloudReply::stopped(rail, sent.load(Ordering::SeqCst), guarantees);

    // 7. Live cloud rail dispatch (NEAR TEE, Direct Venice, Boundless Tempo MPP, zkAPI MicroVM).
    let managed_tor_socks = runtime.tor_manager.socks_addr();
    let cloud = match request.route {
        DoorRoute::Near => {
            let near_key = runtime
                .credentials
                .lock()
                .map_err(|_| AppError::StateLock)?
                .near_api_key()
                .map(str::to_string);

            let mut g = vec!["Encrypted end to end".to_string(), transport_chip(fw.near_tor)];
            if masked_count > 0 {
                g.push(masked_chip(masked_count));
            }
            if let Some(ref cites) = citations {
                g.push(citations_chip(cites.len()));
            }

            match (
                near_key,
                NearRoute::pick(fw.near_tor, managed_tor_socks),
                near_client().await,
            ) {
                (None, _, _) => CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    NEAR_KEY_WORDS.to_string(),
                    g,
                    "No NEAR key".to_string(),
                ),
                (Some(_), None, _) => CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    NEAR_TOR_WORDS.to_string(),
                    g,
                    "Tor isn't running".to_string(),
                ),
                (Some(key), Some(via), Ok(client)) => {
                    let asked = unless_stopped(&stopped, async {
                        announce_sending();
                        client
                            .ask(
                                &requested_model,
                                &key,
                                &body,
                                via,
                                cfg.proof_freshness.seconds(),
                                false,
                                fw.near_require_signature,
                            )
                            .await
                    });
                    match asked.await {
                        None => stopped_reply("NEAR TEE", g),
                        Some(Ok(res)) => {
                            runtime.trust_state.check_passed(
                                &requested_model,
                                &res.proof,
                                fw.near_tor,
                            );
                            let tokens = completion_tokens(&res.reply_bytes);
                            let (restored_bytes, restored_count) = if restores {
                                PrivacyShield::restore_completion_json(
                                    &res.reply_bytes,
                                    &redaction_map,
                                )
                            } else {
                                (res.reply_bytes, 0)
                            };
                            let answer = extract_assistant_text(&restored_bytes);
                            let att = res.proof.summary();
                            g.push(att.clone());
                            CloudReply {
                                tokens,
                                restored_count: restored_count as u32,
                                ..CloudReply::completed(
                                    "NEAR TEE",
                                    &requested_model,
                                    answer,
                                    Some(NearSignatureDto::from(res.signature)),
                                    Some(att),
                                    g,
                                )
                            }
                        }
                        Some(Err(stop)) => {
                            note_failure("near", &stop.failure);
                            if trust_proofs::stop_drops_check(stop.failure.code) {
                                runtime
                                    .trust_state
                                    .check_stopped(&requested_model, stop.failure.code);
                            }
                            let failure = if stop.sent {
                                ChatTurnFailure::MayHaveSent
                            } else {
                                ChatTurnFailure::NotSent
                            };
                            match stop.signature_block {
                                Some(block) => CloudReply {
                                    near_signature: Some(NearSignatureDto::from(block)),
                                    ..CloudReply::failed(
                                        failure,
                                        "Cloak blocked this NEAR reply before showing it."
                                            .to_string(),
                                        g,
                                        "NEAR reply blocked by its signature check".to_string(),
                                    )
                                },
                                None => CloudReply::failed(
                                    failure,
                                    format!(
                                        "NEAR stopped before it answered. {}",
                                        stop.failure.message
                                    ),
                                    g,
                                    "NEAR didn't answer".to_string(),
                                ),
                            }
                        }
                    }
                }
                (Some(_), Some(_), Err(err)) => {
                    note_failure("near", &err);
                    runtime.trust_state.check_stopped(&requested_model, err.code);
                    CloudReply::failed(
                        ChatTurnFailure::NotSent,
                        format!("Nothing was sent. {}", err.message),
                        g,
                        "NEAR helper missing".to_string(),
                    )
                }
            }
        }
        DoorRoute::Venice => {
            let mut g = vec![transport_chip(fw.token_tor), "Zero retention".to_string()];
            if pays == VenicePays::Wallet {
                g.push("Pays per prompt in USDC on Base".to_string());
            }
            if masked_count > 0 {
                g.push(masked_chip(masked_count));
            }
            if let Some(ref cites) = citations {
                g.push(citations_chip(cites.len()));
            }

            let identity = runtime.chat_identity(&request.chat_id, DoorRoute::Venice)?;
            let not_started = |g| {
                CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    "Venice couldn't start on this PC. Restart Cloak, then try again.".to_string(),
                    g,
                    "Venice couldn't start".to_string(),
                )
            };
            // Pieces are shown restored; one that ends inside a masked
            // name waits until the name is whole.
            let mut shown = StreamingUnscrubber::new(redaction_map.clone());
            let mut show = |piece: &str| {
                let safe = if restores {
                    shown.push(piece)
                } else {
                    piece.to_string()
                };
                if !safe.is_empty() {
                    let _ = on_reply.send(safe);
                }
            };
            let answered = |raw: StreamedReply, g: Vec<String>| {
                let (answer, restored_count) = if restores {
                    redaction_map.restore_counting(&raw.text)
                } else {
                    (raw.text, 0)
                };
                CloudReply {
                    tokens: raw.tokens,
                    venice_cost: raw.cost,
                    restored_count: restored_count as u32,
                    ..CloudReply::completed(
                        "Direct Venice",
                        &requested_model,
                        Some(answer).filter(|text| !text.trim().is_empty()),
                        None,
                        None,
                        g,
                    )
                }
            };

            match pays {
                VenicePays::Key => {
                    let venice_key = runtime
                        .credentials
                        .lock()
                        .map_err(|_| AppError::StateLock)?
                        .venice_api_key()
                        .map(str::to_string);
                    match venice_key {
                        // Over Tor, Venice goes through the Sealed VM, so
                        // nothing is sent while Cloak is stopped
                        // (`VeniceMode.running`).
                        Some(_) if fw.token_tor && runtime.vm_sender().is_none() => {
                            CloudReply::failed(
                                ChatTurnFailure::NotSent,
                                START_CLOAK_WORDS.to_string(),
                                g,
                                "Cloak isn't running".to_string(),
                            )
                        }
                        Some(key) => match runtime.ensure_sender_client().await {
                            Ok(sender) => {
                                let client = VeniceClient::new(sender, identity, fw.token_tor);
                                let asked = unless_stopped(&stopped, async {
                                    announce_sending();
                                    client
                                        .stream_chat_completions(
                                            &key,
                                            &requested_model,
                                            &body,
                                            &mut show,
                                        )
                                        .await
                                });
                                match asked.await {
                                    None => stopped_reply("Direct Venice", g),
                                    Some(Ok(raw)) => answered(raw, g),
                                    Some(Err(err)) => {
                                        note_failure("venice", &err);
                                        // The key's stops that Venice did not
                                        // answer with a refusal (`.unreachable`,
                                        // `.failed`, `.torExitBlocked`).
                                        if matches!(
                                            err.code,
                                            "venice_unavailable"
                                                | "venice_failed"
                                                | "venice_stream_failed"
                                                | "venice_upstream_error"
                                        ) {
                                            runtime.forget_chat_identity(&request.chat_id);
                                        }
                                        CloudReply::failed(
                                            // The sender's stop before the
                                            // request left (`VeniceStop.sent`).
                                            if err.code == "venice_unavailable" {
                                                ChatTurnFailure::NotSent
                                            } else {
                                                ChatTurnFailure::MayHaveSent
                                            },
                                            if err.code == "venice_other_model" {
                                                err.message
                                            } else {
                                                format!(
                                                    "Venice stopped before it answered. {}",
                                                    err.message
                                                )
                                            },
                                            g,
                                            "Venice didn't answer".to_string(),
                                        )
                                    }
                                }
                            }
                            Err(_) => not_started(g),
                        },
                        None => CloudReply::failed(
                            ChatTurnFailure::NotSent,
                            VENICE_KEY_WORDS.to_string(),
                            g,
                            "No Venice key".to_string(),
                        ),
                    }
                }
                // The Mac's wallet send (`VeniceMode.send`, `Venice.ask`): the
                // wallet terms, a profile that allows Venice and Cloak running
                // when Tor is on, then the wallet, then a sign-in for this one
                // request, signed by Cloak's sender. The key never leaves it.
                VenicePays::Wallet => {
                    funds::ensure_token_wallet(&cfg, runtime.vm_sender().is_some())?;
                    let wallet = {
                        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
                        guard
                            .wallet_address_for_kind(WalletKind::Venice)
                            .zip(guard.wallet_private_key_for_kind(WalletKind::Venice))
                            .map(|(a, k)| (a.to_string(), k.to_string()))
                    };
                    match wallet {
                        None => CloudReply::failed(
                            ChatTurnFailure::NotSent,
                            VENICE_WALLET_WORDS.to_string(),
                            g,
                            "No Venice wallet".to_string(),
                        ),
                        Some((address, mut key)) => {
                            let out = match runtime.ensure_sender_client().await {
                                Ok(sender) => {
                                    let client = VeniceClient::new(
                                        Arc::clone(&sender),
                                        identity,
                                        fw.token_tor,
                                    );
                                    let asked = unless_stopped(&stopped, async {
                                        let sign_in = sender
                                            .venice_sign_in(&key, &address, &client.chat_url())
                                            .await?;
                                        announce_sending();
                                        client
                                            .stream_wallet_chat_completions(
                                                &sign_in,
                                                &requested_model,
                                                &body,
                                                &mut show,
                                            )
                                            .await
                                    });
                                    match asked.await {
                                        None => stopped_reply("Direct Venice", g),
                                        Some(Ok(raw)) => answered(raw, g),
                                        Some(Err(stop)) => {
                                            session_log::note("venice", stop.detail);
                                            if matches!(
                                                stop.kind,
                                                VeniceStopKind::Unreachable
                                                    | VeniceStopKind::Failed
                                                    | VeniceStopKind::TorExitBlocked
                                            ) {
                                                runtime.forget_chat_identity(&request.chat_id);
                                            }
                                            CloudReply::failed(
                                                if stop.sent {
                                                    ChatTurnFailure::MayHaveSent
                                                } else {
                                                    ChatTurnFailure::NotSent
                                                },
                                                stop.kind.words(fw.token_tor).to_string(),
                                                g,
                                                stop.kind.title(fw.token_tor).to_string(),
                                            )
                                        }
                                    }
                                }
                                Err(_) => not_started(g),
                            };
                            wipe_secret_string(&mut key);
                            out
                        }
                    }
                }
            }
        }
        DoorRoute::Tempo => {
            let mut tempo_key = runtime
                .credentials
                .lock()
                .map_err(|_| AppError::StateLock)?
                .wallet_private_key_for_kind(WalletKind::Tempo)
                .map(str::to_string);

            let mut g = vec![
                transport_chip(fw.token_tor),
                "Pays per prompt in USDC.e on Tempo".to_string(),
            ];
            if masked_count > 0 {
                g.push(masked_chip(masked_count));
            }
            if let Some(ref cites) = citations {
                g.push(citations_chip(cites.len()));
            }

            let out = match tempo_key.as_deref() {
                None => CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    "Set up your Boundless Tempo wallet.\n\nCreate a local Tempo wallet in **Private Cloud** and add USDC.e to pay per request through Boundless over Tor."
                        .to_string(),
                    g,
                    "Boundless Tempo wallet required".to_string(),
                ),
                // Over Tor, Boundless goes through the Sealed VM, so nothing is
                // sent while Cloak is stopped (`RemoteStop.unreachable`).
                Some(_) if fw.token_tor && runtime.vm_sender().is_none() => CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    START_CLOAK_WORDS.to_string(),
                    g,
                    "Cloak isn't running".to_string(),
                ),
                Some(key) => match runtime.ensure_sender_client().await {
                    Ok(sender) => {
                        let _tempo_lock = runtime.tempo_gate.lock().await;
                        let deposit = runtime.load_tempo_deposit();
                        let deposit_path = runtime.tempo_deposit_path();
                        let attribute = fw.boundless_attribution
                            && profile.allows_boundless_attribution();
                        let identity = runtime.chat_identity(&request.chat_id, DoorRoute::Tempo)?;
                        announce_sending();
                        match sender
                            .boundless_chat_completion(
                                key,
                                deposit,
                                &body,
                                &identity,
                                attribute,
                                move |new_state| {
                                    storage::write_owner_only_atomically(&deposit_path, new_state)
                                        .map_err(|e| e.to_string())?;
                                    Ok(())
                                },
                            )
                            .await
                        {
                            Ok(raw_reply) => {
                                let (restored_bytes, restored_count) =
                                    if restores {
                                        PrivacyShield::restore_completion_json(
                                            &raw_reply,
                                            &redaction_map,
                                        )
                                    } else {
                                        (raw_reply, 0)
                                    };
                                let answer = extract_assistant_text(&restored_bytes);
                                CloudReply {
                                    restored_count: restored_count as u32,
                                    ..CloudReply::completed(
                                        "Boundless Tempo",
                                        &requested_model,
                                        answer,
                                        None,
                                        None,
                                        g,
                                    )
                                }
                            }
                            Err(err) => {
                                note_failure("payment", &err);
                                // `.torDown`, `.torExitBlocked` and `.failed`.
                                if matches!(
                                    err.code,
                                    "tor_down" | "tor_exit_blocked" | "sender_failed"
                                ) {
                                    runtime.forget_chat_identity(&request.chat_id);
                                }
                                CloudReply::failed(
                                    ChatTurnFailure::MayHaveSent,
                                    format!(
                                        "Boundless stopped before it answered. {}",
                                        err.message
                                    ),
                                    g,
                                    "Boundless didn't answer".to_string(),
                                )
                            }
                        }
                    }
                    Err(_) => CloudReply::failed(
                        ChatTurnFailure::NotSent,
                        if cfg!(windows) {
                            "Boundless couldn't start on this PC. Restart Cloak, then try again."
                                .to_string()
                        } else {
                            "Boundless couldn't start on this machine. Restart Cloak, then try again."
                                .to_string()
                        },
                        g,
                        "Boundless couldn't start".to_string(),
                    ),
                },
            };
            if let Some(ref mut k) = tempo_key {
                wipe_secret_string(k);
            }
            out
        }
        DoorRoute::Surplus => {
            let mut g = vec![
                transport_chip(fw.token_tor),
                if cfg.surplus_require_zdr {
                    "Zero Data Retention".to_string()
                } else {
                    "Surplus marketplace".to_string()
                },
            ];
            if masked_count > 0 {
                g.push(masked_chip(masked_count));
            }
            if let Some(ref cites) = citations {
                g.push(citations_chip(cites.len()));
            }

            if cfg.surplus_uncertain_payment.is_some() {
                CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base USDC balance in Private Cloud and clear the alert before sending again."
                        .to_string(),
                    g,
                    "Surplus uncertain payment guard active".to_string(),
                )
            } else if fw.token_tor && runtime.vm_sender().is_none() {
                CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    START_CLOAK_WORDS.to_string(),
                    g,
                    "Cloak isn't running".to_string(),
                )
            } else {
                let (api_key, wallet_pair) = {
                    let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
                    let api_key = guard.surplus_api_key().map(str::to_string);
                    let wallet = guard
                        .wallet_address_for_kind(WalletKind::Surplus)
                        .zip(guard.wallet_private_key_for_kind(WalletKind::Surplus))
                        .map(|(a, k)| (a.to_string(), k.to_string()));
                    (api_key, wallet)
                };
                let signing_wallet = wallet_pair
                    .map(|(addr, hex_key)| (addr, cloak_core::WalletSigningKey::new(hex_key)));
                let wallet_addr_for_guard = signing_wallet.as_ref().map(|(a, _)| a.clone());
                let has_wallet = signing_wallet.is_some();
                if api_key.is_none() && !has_wallet {
                    CloudReply::failed(
                        ChatTurnFailure::NotSent,
                        cloak_door::SURPLUS_WALLET_WORDS.to_string(),
                        g,
                        "No Surplus wallet or key".to_string(),
                    )
                } else {
                    match runtime.ensure_sender_client().await {
                        Ok(sender) => {
                            let _surplus_lock = runtime.surplus_gate.lock().await;
                            let live_cfg = runtime.door_state.config();
                            if live_cfg.surplus_uncertain_payment.is_some() {
                                CloudReply::failed(
                                    ChatTurnFailure::NotSent,
                                    "An earlier Surplus x402 payment has an uncertain status. Check your Surplus Base USDC balance in Private Cloud and clear the alert before sending again."
                                        .to_string(),
                                    g,
                                    "Surplus uncertain payment guard active".to_string(),
                                )
                            } else {
                                let identity =
                                    runtime.chat_identity(&request.chat_id, DoorRoute::Surplus)?;
                                let client =
                                    cloak_door::SurplusClient::new(sender, identity, fw.token_tor);
                                let wallet_ref =
                                    signing_wallet.as_ref().map(|(a, k)| (a.as_str(), k));
                                let signed_guard = Arc::new(std::sync::atomic::AtomicBool::new(false));
                                let signed_guard_cb = Arc::clone(&signed_guard);
                                let asked = unless_stopped(&stopped, async {
                                    announce_sending();
                                    client
                                        .chat_completions(
                                            &body,
                                            Some(&requested_model),
                                            live_cfg.surplus_require_zdr,
                                            live_cfg.surplus_privacy_level,
                                            live_cfg.surplus_route_objective,
                                            live_cfg.surplus_min_discount_pct,
                                            live_cfg.surplus_provider_pin.as_deref(),
                                            api_key.as_deref(),
                                            wallet_ref,
                                            live_cfg.surplus_max_turn_micro_usd,
                                            live_cfg.surplus_prefer_permit2_upto,
                                            Some(&live_cfg.spend_policy),
                                            |guard_entry| {
                                                signed_guard_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                                                let updated = runtime.door_state.update_config(|c| {
                                                    c.surplus_uncertain_payment = Some(guard_entry);
                                                });
                                                runtime
                                                    .save_config_and_sync(&updated)
                                                    .map_err(|e| e.to_string())
                                            },
                                        )
                                        .await
                                });
                                match asked.await {
                                    None => stopped_reply("Surplus", g),
                                    Some(Ok(res)) => {
                                        if signed_guard.load(std::sync::atomic::Ordering::SeqCst) {
                                            let cleared = runtime.door_state.update_config(|c| {
                                                c.surplus_uncertain_payment = None;
                                            });
                                            let _ = runtime.save_config_and_sync(&cleared);
                                        }
                                        let tokens = completion_tokens(&res.body);
                                        let (restored_bytes, restored_count) = if restores {
                                            PrivacyShield::restore_completion_json(
                                                &res.body,
                                                &redaction_map,
                                            )
                                        } else {
                                            (res.body, 0)
                                        };
                                        let answer = extract_assistant_text(&restored_bytes);
                                        if let Some(ref provider) = res.receipt.provider {
                                            g.push(format!("Served by {provider}"));
                                        }
                                        if let Some(ref cost) = res.receipt.cost_usd {
                                            g.push(format!("Paid {cost}"));
                                        }
                                        CloudReply {
                                            tokens,
                                            restored_count: restored_count as u32,
                                            cost_micro_usd: res.receipt.buyer_cost_micro_usd.unwrap_or(0),
                                            surplus_receipt: Some(res.receipt),
                                            ..CloudReply::completed(
                                                "Surplus",
                                                &requested_model,
                                                answer,
                                                None,
                                                None,
                                                g,
                                            )
                                        }
                                    }
                                    Some(Err(err)) => {
                                        note_failure("surplus", &err);
                                        // Guard was already persisted pre-transmit if a payment
                                        // header was signed; do not overwrite or clear it on error.
                                        let _ = &wallet_addr_for_guard;
                                        CloudReply::failed(
                                            if err.code == "surplus_unreachable"
                                                || err.code == "surplus_cap_exceeded"
                                                || err.code == "surplus_guard_persist_failed"
                                            {
                                                ChatTurnFailure::NotSent
                                            } else {
                                                ChatTurnFailure::MayHaveSent
                                            },
                                            format!("Surplus stopped before it answered. {}", err.message),
                                            g,
                                            "Surplus didn't answer".to_string(),
                                        )
                                    }
                                }
                            }
                        }
                        Err(_) => CloudReply::failed(
                            ChatTurnFailure::NotSent,
                            "Surplus couldn't start on this PC. Restart Cloak, then try again."
                                .to_string(),
                            g,
                            "Surplus couldn't start".to_string(),
                        ),
                    }
                }
            }
        }
        DoorRoute::Zkapi => {
            let mut g = vec![
                "Runs in the Sealed VM, which has no network card".to_string(),
                "Tor and Cover Traffic always on".to_string(),
                "Nothing links to your account or wallet".to_string(),
            ];
            if masked_count > 0 {
                g.push(masked_chip(masked_count));
            }
            if let Some(ref cites) = citations {
                g.push(citations_chip(cites.len()));
            }

            match runtime.current_zkapi_client() {
                Some(_) if *stopped.borrow() => stopped_reply("zkAPI sealed VM", g),
                Some(zkapi) => {
                    let identity = runtime.chat_identity(&request.chat_id, DoorRoute::Zkapi)?;
                    announce_sending();
                    // A stop hangs up on cloak-pay, which cancels the request
                    // unspent while it waits, is held, or has not asked for its key.
                    let asked = zkapi
                        .chat_completion(&body, &identity, stop_pressed(stopped.clone()))
                        .await;
                    // A stop that leaves the Tor path in doubt starts a new one
                    // on the next send (`shouldRotateTorIdentity`); one that
                    // says nothing about the path keeps it.
                    if let Err(err) = &asked
                        && !matches!(
                            err.code,
                            "zkapi_unreachable"
                                | "pay_frame_too_large"
                                | "funding_required"
                                | "withdrawal_pending"
                                | "busy"
                                | "invalid_model"
                                | "model_budget_unavailable"
                                | "invalid_request_error"
                                | "request_cancelled"
                                | "request_stopped"
                        )
                    {
                        runtime.forget_chat_identity(&request.chat_id);
                    }
                    match asked {
                        Err(_) if *stopped.borrow() => stopped_reply("zkAPI sealed VM", g),
                        Ok(raw_reply) => {
                            let (restored_bytes, restored_count) = if restores {
                                PrivacyShield::restore_completion_json(&raw_reply, &redaction_map)
                            } else {
                                (raw_reply, 0)
                            };
                            let answer = extract_assistant_text(&restored_bytes);
                            CloudReply {
                                restored_count: restored_count as u32,
                                ..CloudReply::completed(
                                    "zkAPI sealed VM",
                                    &requested_model,
                                    answer,
                                    None,
                                    None,
                                    g,
                                )
                            }
                        }
                        Err(err) => {
                            note_failure("zkapi", &err);
                            CloudReply::failed(
                                ChatTurnFailure::MayHaveSent,
                                format!(
                                    "zkAPI stopped before it answered. {}\n\nCheck that Tor is connected and your zkAPI deposit is funded in **Private Cloud**.",
                                    err.message
                                ),
                                g,
                                "zkAPI didn't answer".to_string(),
                            )
                        }
                    }
                }
                None => CloudReply::failed(
                    ChatTurnFailure::NotSent,
                    "zkAPI Anon Inference needs the Sealed VM. Start it in **Private Cloud**, then try again."
                        .to_string(),
                    g,
                    "zkAPI sealed VM stopped".to_string(),
                ),
            }
        }
        DoorRoute::Local => unreachable!(),
    };

    let mut sent_request = sent_request;
    let reported_cost_micro_usd = cloud
        .venice_cost
        .and_then(|c| c.total_compute_micro_usd())
        .unwrap_or(0);
    if let Some(cost) = cloud.venice_cost {
        let mut parts: Vec<String> = Vec::new();
        if let Some(diem) = cost.diem_micro_units() {
            parts.push(format_diem(diem));
        }
        if let Some(usd) = cost.usd_micro_units() {
            parts.push(format!("{} USD credit", format_micro_usd(usd)));
        }
        if !parts.is_empty() {
            sent_request.spending_detail = format!(
                "Reported usage: {} ({} compute value).",
                parts.join(" + "),
                format_micro_usd(reported_cost_micro_usd)
            );
        }
    }

    let status = if scrub.secret_count > 0 || masked_count > 0 {
        "scrubbed"
    } else {
        "allowed"
    };

    let usage_receipt = (cloud.failure.is_none() && !cloud.stopped).then(|| {
        let prompt_tokens = cloud.tokens.as_ref().map(|t| t.input);
        let completion_tokens = cloud.tokens.as_ref().map(|t| t.output);
        let total_tokens = match (prompt_tokens, completion_tokens) {
            (Some(p), Some(c)) => Some(p.saturating_add(c)),
            (Some(p), None) => Some(p),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        };
        let (funding_kind, cost_source, compute_micro, rail_label) = match request.route {
            DoorRoute::Surplus => (
                cloak_core::CloudFundingKind::WalletPayment,
                if cloud.cost_micro_usd > 0 {
                    cloak_core::CloudCostSource::Reported
                } else {
                    cloak_core::CloudCostSource::Unknown
                },
                (cloud.cost_micro_usd > 0).then_some(cloud.cost_micro_usd),
                "Base USDC (Surplus)".to_string(),
            ),
            DoorRoute::Venice => (
                match pays {
                    VenicePays::Key => cloak_core::CloudFundingKind::AccountCredit,
                    VenicePays::Wallet => cloak_core::CloudFundingKind::WalletPayment,
                },
                cloak_core::CloudCostSource::Unknown,
                (cloud.cost_micro_usd > 0).then_some(cloud.cost_micro_usd),
                match pays {
                    VenicePays::Key => "Venice API Key".to_string(),
                    VenicePays::Wallet => "Base USDC (Venice)".to_string(),
                },
            ),
            DoorRoute::Tempo => (
                cloak_core::CloudFundingKind::WalletPayment,
                cloak_core::CloudCostSource::Unknown,
                (cloud.cost_micro_usd > 0).then_some(cloud.cost_micro_usd),
                "Tempo USDC.e".to_string(),
            ),
            DoorRoute::Zkapi => (
                cloak_core::CloudFundingKind::WalletPayment,
                cloak_core::CloudCostSource::Unknown,
                None,
                "zkAPI ETH".to_string(),
            ),
            DoorRoute::Near => (
                cloak_core::CloudFundingKind::AccountCredit,
                cloak_core::CloudCostSource::Unknown,
                None,
                "NEAR TEE".to_string(),
            ),
            DoorRoute::Local => (
                cloak_core::CloudFundingKind::AccountCredit,
                cloak_core::CloudCostSource::Unknown,
                Some(0),
                "Local PC".to_string(),
            ),
        };
        let receipt = cloak_core::CloudUsageReceipt {
            funding_kind,
            cost_source,
            status: cloak_core::CloudUsageStatus::Settled,
            prompt_tokens,
            completion_tokens,
            total_tokens,
            compute_value_micro_usd: compute_micro,
            diem_credits_micro_usd: None,
            usd_credits_micro_usd: None,
            eth_spent_gwei: None,
            rail_label: Some(rail_label.clone()),
            note: cloud
                .surplus_receipt
                .as_ref()
                .and_then(|r| r.provider.clone())
                .map(|p| format!("Served by {p}")),
        };
        runtime
            .parity
            .record_cloud_activity(cloak_core::CloudActivityEvent {
                id: turn_id.clone(),
                timestamp: Utc::now(),
                source: "chat".to_string(),
                app_name: "Cloak Chat".to_string(),
                provider: request.route.display_name().to_string(),
                model: requested_model.clone(),
                funding_kind: receipt.funding_kind,
                cost_source: receipt.cost_source,
                status: receipt.status,
                prompt_tokens: receipt.prompt_tokens,
                completion_tokens: receipt.completion_tokens,
                compute_value_micro_usd: receipt.compute_value_micro_usd,
                diem_credits_micro_usd: receipt.diem_credits_micro_usd,
                usd_credits_micro_usd: receipt.usd_credits_micro_usd,
                eth_spent_gwei: receipt.eth_spent_gwei,
                rail_label,
                note: receipt.note.clone(),
            });
        receipt
    });

    let effective_cost_micro_usd = if cloud.cost_micro_usd > 0 {
        cloud.cost_micro_usd
    } else {
        reported_cost_micro_usd
    };

    runtime.record_ui_activity(ActivityEntryDto {
        id: turn_id.clone(),
        timestamp: now.clone(),
        app_name: "Cloak Chat".to_string(),
        route: request.route,
        model: requested_model.clone(),
        status: status.to_string(),
        secrets_blocked: scrub.secret_count,
        entities_masked: masked_count as u32,
        secret_kinds: scrub.secret_kinds.clone(),
        cost_micro_usd: effective_cost_micro_usd,
        summary: cloud.activity_summary,
        destination_host: request.route.destination_host().to_string(),
        privacy_mode: cloud.guarantees.join(" · "),
        signature_status: cloud
            .near_signature
            .as_ref()
            .map(|signature| signature.title().to_string()),
        redacted_wire_preview: truncate_preview(&scrub.scrubbed, 260),
    });

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(app, &snapshot);

    let sent_request_out =
        (cloud.failure != Some(ChatTurnFailure::NotSent)).then_some(sent_request);
    if let Some(ref sent_record) = sent_request_out {
        let turn_usage = trust_proofs::build_turn_usage(
            request.route,
            pays,
            cloud.venice_cost.as_ref(),
            cloud.failure.is_some() || cloud.stopped,
        );
        runtime
            .trust_state
            .record_receipt(trust_proofs::ReceiptEntry::from_sent_with_usage(
                sent_record,
                cloud.near_signature.as_ref(),
                cloud.restored_count,
                Some(turn_usage),
            )?);
    }

    let mut final_guarantees = cloud.guarantees;
    if degraded_privacy_reason.is_some() {
        final_guarantees.push("Regex-only (Smart masking unavailable)".to_string());
    }

    Ok(ChatTurnResponse {
        id: turn_id,
        route: request.route,
        model: requested_model,
        reply: cloud.reply,
        blocked: false,
        block_reason: None,
        failure: cloud.failure,
        stopped: cloud.stopped,
        secrets_detected: scrub.secret_count,
        secret_kinds: scrub.secret_kinds,
        entities_masked: masked_count as u32,
        cost_micro_usd: effective_cost_micro_usd,
        tokens: cloud.tokens,
        restored_count: cloud.restored_count,
        near_signature: cloud.near_signature,
        sent_request: sent_request_out,
        guarantees: final_guarantees,
        timestamp: now,
        citations,
        attestation_summary: cloud.attestation_summary,
        surplus_receipt: cloud.surplus_receipt,
        usage_receipt,
        neural_pii_blocked: false,
        degraded_privacy_reason,
    })
}

/// What a cloud rail produced for one Chat turn.
struct CloudReply {
    reply: String,
    /// What the provider counted for the reply, when it says (NEAR and Venice, as on the Mac).
    tokens: Option<Tokens>,
    /// Dual-currency cost reported by Venice (`cost.diem` + `cost.usd`).
    venice_cost: Option<VeniceCost>,
    /// Placeholders put back into the reply on this PC.
    restored_count: u32,
    cost_micro_usd: u64,
    surplus_receipt: Option<cloak_core::SurplusTurnReceipt>,
    near_signature: Option<NearSignatureDto>,
    attestation_summary: Option<String>,
    guarantees: Vec<String>,
    activity_summary: String,
    failure: Option<ChatTurnFailure>,
    stopped: bool,
}

impl CloudReply {
    /// A turn the provider completed. A completion with no text is a failure
    /// that may already have been charged.
    fn completed(
        rail: &str,
        model: &str,
        answer: Option<String>,
        near_signature: Option<NearSignatureDto>,
        attestation_summary: Option<String>,
        guarantees: Vec<String>,
    ) -> Self {
        let failure = answer.is_none().then_some(ChatTurnFailure::MayHaveSent);
        Self {
            activity_summary: match answer {
                Some(_) => format!("Answered by {rail} ({model})"),
                None => format!("{rail} didn't answer ({model})"),
            },
            reply: answer.unwrap_or_else(|| format!("{rail} sent an empty reply. Try again.")),
            tokens: None,
            venice_cost: None,
            restored_count: 0,
            cost_micro_usd: 0,
            surplus_receipt: None,
            near_signature,
            attestation_summary,
            guarantees,
            failure,
            stopped: false,
        }
    }

    /// A turn that ended without an answer; `reply` says why.
    fn failed(
        failure: ChatTurnFailure,
        reply: String,
        guarantees: Vec<String>,
        activity_summary: String,
    ) -> Self {
        Self {
            reply,
            tokens: None,
            venice_cost: None,
            restored_count: 0,
            cost_micro_usd: 0,
            surplus_receipt: None,
            near_signature: None,
            attestation_summary: None,
            guarantees,
            activity_summary,
            failure: Some(failure),
            stopped: false,
        }
    }

    /// A turn the person stopped before `rail` answered, in the Mac's words.
    /// Once its request was on its way, it may have reached the provider.
    fn stopped(rail: &str, sent: bool, guarantees: Vec<String>) -> Self {
        Self {
            reply: "You stopped this message.".to_string(),
            tokens: None,
            venice_cost: None,
            restored_count: 0,
            cost_micro_usd: 0,
            surplus_receipt: None,
            near_signature: None,
            attestation_summary: None,
            guarantees,
            activity_summary: format!("Stopped before {rail} answered"),
            failure: Some(if sent {
                ChatTurnFailure::MayHaveSent
            } else {
                ChatTurnFailure::NotSent
            }),
            stopped: true,
        }
    }
}

/// The chip under a reply that never left this PC.
const STAYED_LOCAL: &str = "Stayed on this PC";

/// Said when a NEAR turn would go through Tor while Cloak's Tor isn't running, so
/// nothing is sent (`RegentsCloakApp.swift:379`).
const NEAR_TOR_WORDS: &str = "Start Cloak to route NEAR AI through Tor.";

/// The chip under a cloud reply for how it travelled.
fn transport_chip(via_tor: bool) -> String {
    if via_tor { "Over Tor" } else { "Direct connection" }.to_string()
}

/// The chip under a cloud reply for the personal details replaced before it was sent.
fn masked_chip(count: usize) -> String {
    match count {
        1 => "1 personal detail replaced".to_string(),
        n => format!("{n} personal details replaced"),
    }
}

/// The chip under a reply grounded in notes from the Library.
fn citations_chip(count: usize) -> String {
    match count {
        1 => "1 Library note".to_string(),
        n => format!("{n} Library notes"),
    }
}

/// What Local AI produced for one Chat turn.
struct LocalReply {
    reply: String,
    model: String,
    guarantees: Vec<String>,
    failure: Option<ChatTurnFailure>,
    stopped: bool,
}

impl LocalReply {
    /// A turn the person stopped before the local model finished. As on the
    /// Mac, nothing of the partial reply is kept.
    fn stopped(model: &str) -> Self {
        Self {
            reply: String::new(),
            model: model.to_string(),
            guarantees: vec![STAYED_LOCAL.to_string(), "$0.00".to_string()],
            failure: Some(ChatTurnFailure::MayHaveSent),
            stopped: true,
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn extract_assistant_text(openai_reply_bytes: &[u8]) -> Option<String> {
    let val = serde_json::from_slice::<Value>(openai_reply_bytes).ok()?;
    val.get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()
        .map(str::to_string)
}

/// What the provider counted in a whole completion's `usage`, when it says.
fn completion_tokens(openai_reply_bytes: &[u8]) -> Option<Tokens> {
    let val = serde_json::from_slice::<Value>(openai_reply_bytes).ok()?;
    Tokens::from_usage(val.get("usage")?)
}

/// The new message as the provider receives it: the last message of the protected body.
fn protected_prompt(protected_body: &[u8]) -> Option<String> {
    let body = serde_json::from_slice::<Value>(protected_body).ok()?;
    body.get("messages")?
        .as_array()?
        .last()?
        .get("content")?
        .as_str()
        .map(str::to_string)
}

/// The earlier messages of the protected body as the provider receives them:
/// every message before the new one but the attached notes.
fn protected_earlier(protected_body: &[u8]) -> Option<Vec<ReviewMessageDto>> {
    let body = serde_json::from_slice::<Value>(protected_body).ok()?;
    let (_, earlier) = body.get("messages")?.as_array()?.split_last()?;
    earlier
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) != Some("system"))
        .map(|message| {
            Some(ReviewMessageDto {
                role: serde_json::from_value::<ChatRole>(message.get("role")?.clone()).ok()?,
                content: message.get("content")?.as_str()?.to_string(),
            })
        })
        .collect()
}

/// The kinds of detail Privacy Shield replaced, read from its `[KIND_N]` aliases.
fn masked_kinds(redaction_map: &RedactionMap) -> Vec<String> {
    let mut kinds: Vec<String> = redaction_map
        .aliases()
        .keys()
        .filter_map(|alias| {
            let (kind, _) = alias.strip_prefix('[')?.strip_suffix(']')?.rsplit_once('_')?;
            Some(kind.to_string())
        })
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

/// The newest earlier messages whose text, with their attached files, fits
/// `MAX_CHAT_HISTORY_CHARS`, oldest first. Older messages are dropped whole;
/// none is ever cut.
fn recent_history(history: &[ChatHistoryMessage]) -> &[ChatHistoryMessage] {
    let mut used = 0;
    let kept = history
        .iter()
        .rev()
        .take_while(|message| {
            used += message.sent().chars().count();
            used += message
                .attachments
                .iter()
                .map(|file| file.text.chars().count())
                .sum::<usize>();
            used <= MAX_CHAT_HISTORY_CHARS
        })
        .count();
    &history[history.len() - kept..]
}

/// Everything a Chat turn would send, joined for the secret scan: the prompt,
/// its attached files, the attached notes and every earlier message with its files.
fn chat_scan_text(
    prompt: &str,
    attachments: &[ChatAttachment],
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
) -> String {
    std::iter::once(prompt)
        .chain(attachments.iter().map(|file| file.text.as_str()))
        .chain(notes)
        .chain(history.iter().flat_map(|message| {
            std::iter::once(message.sent())
                .chain(message.attachments.iter().map(|file| file.text.as_str()))
        }))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Whether a turn's attached files stay on this PC: only Local AI reads
/// them, as on the Mac (`ChatView.swift:2579`).
fn attachments_stay_local(request: &ChatTurnRequest) -> bool {
    request.route == DoorRoute::Local
        || (request.attachments.is_empty()
            && request
                .history
                .iter()
                .all(|message| message.attachments.is_empty()))
}

/// A local model gets the first four photos of a message, as on the Mac (`Chat.swift:2438`,
/// `LocalLlama.swift:190`), and those four may come to 8 MB at most.
const MAX_VISION_IMAGES_PER_TURN: usize = 4;
const MAX_MULTIMODAL_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

/// The photos of one message a local model gets, each with its kind.
fn sent_images(attachments: &[ChatAttachment]) -> impl Iterator<Item = (&str, &str)> {
    attachments
        .iter()
        .filter(|att| att.kind == ChatAttachmentKind::Image)
        .filter_map(|att| {
            let b64 = att.image_data_base64.as_deref()?;
            let mime = att.image_mime_type.as_deref().unwrap_or("image/png");
            Some((mime, b64))
        })
        .take(MAX_VISION_IMAGES_PER_TURN)
}

fn validate_local_image_limits(attachments: &[ChatAttachment]) -> Result<(), AppError> {
    let total_bytes = sent_images(attachments)
        .fold(0usize, |total, (_, b64)| total.saturating_add(b64.len()));
    if total_bytes > MAX_MULTIMODAL_PAYLOAD_BYTES {
        return Err(AppError::InvalidInput(
            "Attached images exceed the 8 MB per-message limit.".to_string(),
        ));
    }
    Ok(())
}

/// A message with the text of its attached files before it, the text read from a photo
/// included, as the Mac hands them to a local model (`LocalContext.attachmentsBlock` and
/// `inject`, `LocalContext.swift:1550`). Images are passed separately as OpenAI `image_url` parts.
fn with_attachments(content: &str, attachments: &[ChatAttachment]) -> String {
    let text_files: Vec<&ChatAttachment> = attachments
        .iter()
        .filter(|file| !file.text.is_empty())
        .collect();
    if text_files.is_empty() {
        return content.to_string();
    }
    let files = text_files
        .iter()
        .map(|file| {
            let note = if file.truncated { " (truncated)" } else { "" };
            format!("### {}{note}\n{}", file.name, file.text)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!(
        "[Local Context — stays strictly on this PC; use when relevant to answer the user's request]\n## Attached Local Files\n{files}\n[/Local Context]\n\nUser message:\n{content}"
    )
}

/// Builds a Local AI message `content` field: plain string for text-only turns, or an OpenAI
/// multimodal content array (`text` + `image_url` data URLs) when local images are attached.
fn local_message_content(content: &str, attachments: &[ChatAttachment]) -> Value {
    let text = with_attachments(content, attachments);
    let images: Vec<(&str, &str)> = sent_images(attachments).collect();
    if images.is_empty() {
        return Value::String(text);
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    for (mime, b64) in images {
        parts.push(json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{mime};base64,{b64}") }
        }));
    }
    Value::Array(parts)
}

/// Messages strictly for Local AI: optional local-only memory/project/PC context, optional
/// local notes, earlier messages (with local files/images), and the new prompt (with local files/images).
fn local_chat_messages(
    local_context: Option<&str>,
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
    prompt: &str,
    attachments: &[ChatAttachment],
) -> Vec<Value> {
    let mut out = Vec::new();
    let system_text = match (local_context, notes) {
        (Some(lc), Some(n)) => Some(format!("{lc}\n\n{n}")),
        (Some(lc), None) => Some(lc.to_string()),
        (None, Some(n)) => Some(n.to_string()),
        (None, None) => None,
    };
    if let Some(sys) = system_text {
        out.push(json!({ "role": "system", "content": sys }));
    }
    for message in history {
        let content = if message.role == ChatRole::User {
            local_message_content(&message.content, &message.attachments)
        } else {
            Value::String(with_attachments(&message.content, &message.attachments))
        };
        out.push(json!({ "role": message.role, "content": content }));
    }
    out.push(json!({
        "role": "user",
        "content": local_message_content(prompt, attachments)
    }));
    out
}

/// Whether the secret scan stops a turn before a single byte leaves this PC.
fn blocks_before_send(request: &ChatTurnRequest, block_secrets: bool, secret_count: u32) -> bool {
    request.route != DoorRoute::Local
        && block_secrets
        && secret_count > 0
        && !request.allow_scrub_and_send
}

/// Messages for the model: the attached notes, the earlier messages as they
/// were sent with their attached files, then the new prompt.
fn chat_messages(notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str) -> Vec<Value> {
    let notes = notes.map(|ctx| json!({ "role": "system", "content": ctx }));
    let earlier = history.iter().map(|message| {
        json!({
            "role": message.role,
            "content": with_attachments(message.sent(), &message.attachments),
        })
    });
    let prompt = json!({ "role": "user", "content": prompt });
    notes.into_iter().chain(earlier).chain([prompt]).collect()
}

/// Messages for a cloud rail. After Scrub & Send, secrets are replaced in the
/// notes, every earlier message and the prompt. A cloud turn carries no
/// attached files (`attachments_stay_local`).
fn cloud_chat_messages(
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
    prompt: &str,
    scrub_secrets: bool,
) -> Vec<Value> {
    if !scrub_secrets {
        return chat_messages(notes, history, prompt);
    }
    let scrub = |text: &str| PrivacyShield::scrub_secrets(text).0;
    let history: Vec<ChatHistoryMessage> = history
        .iter()
        .map(|message| ChatHistoryMessage {
            role: message.role,
            content: scrub(message.sent()),
            reworded: None,
            attachments: Vec::new(),
        })
        .collect();
    chat_messages(notes.map(scrub).as_deref(), &history, &scrub(prompt))
}

/// The body of a Local AI request. A model that reads a response effort gets
/// the saved one, as on the Mac: Cloak's built-in server through the model's
/// chat template, any other server as `reasoning_effort`.
fn local_request_body(
    model: &str,
    messages: &[Value],
    effort: ResponseEffort,
    built_in: bool,
) -> Value {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if takes_response_effort(model) {
        if built_in {
            body["chat_template_kwargs"] = json!({ "reasoning_effort": effort });
        } else {
            body["reasoning_effort"] = json!(effort);
        }
    }
    body
}

/// Asks the local model on 127.0.0.1, handing each piece of its reply to
/// `on_text` as it is written. As on the Mac (`Chat.ask`), the server the person
/// chose answers as it is; with none chosen, the built-in model answers while it runs.
async fn dispatch_local_loopback(
    runtime: &CloakRuntime,
    cfg: &CloakConfig,
    requested_model: &str,
    messages: &[Value],
    local_secret_count: u32,
    on_text: impl FnMut(&str),
) -> LocalReply {
    // The last field says whether this is Cloak's built-in server.
    let target: Option<(String, String, String, bool)> = match cfg.local_server_url.as_deref() {
        Some(url) => is_loopback_url(url).then(|| {
            (
                "Local server".to_string(),
                url.to_string(),
                requested_model.to_string(),
                false,
            )
        }),
        None => {
            let managed = runtime.managed_llama.status();
            managed.base_url.filter(|_| managed.running).map(|url| {
                (
                    format!("Built-in model ({})", managed.gpu_backend.label()),
                    url,
                    managed
                        .model_name
                        .unwrap_or_else(|| requested_model.to_string()),
                    true,
                )
            })
        }
    };

    if let Some((kind, base_url, model, built_in)) = target
        && let Ok(client) = LocalLoopbackClient::new(&base_url)
    {
        let body = serde_json::to_vec(&local_request_body(
            &model,
            messages,
            cfg.response_effort,
            built_in,
        ))
        .unwrap_or_default();
        let guarantees = vec![
            STAYED_LOCAL.to_string(),
            kind.clone(),
            "$0.00".to_string(),
        ];

        return match client.stream_chat_completions(&body, on_text).await {
            Ok(text) => {
                let answer = Some(text).filter(|text| !text.trim().is_empty());
                LocalReply {
                    failure: answer.is_none().then_some(ChatTurnFailure::MayHaveSent),
                    reply: answer.unwrap_or_else(|| {
                        "The model on this PC sent an empty reply. Try again.".to_string()
                    }),
                    model,
                    guarantees,
                    stopped: false,
                }
            }
            Err(err) => {
                session_log::note("model", format!("{kind} could not answer: {err:?}"));
                LocalReply {
                    reply: "The model on this PC couldn't answer. Try again, or check it in Local Models."
                        .to_string(),
                    model,
                    guarantees,
                    failure: Some(ChatTurnFailure::MayHaveSent),
                    stopped: false,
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
        reply: format!(
            "No model on this PC is running.{secret_note}\n\nStart one in **Local Models**, or choose one there from a server on this PC such as Ollama or LM Studio."
        ),
        model: requested_model.to_string(),
        guarantees: vec![
            STAYED_LOCAL.to_string(),
            "No local server yet".to_string(),
            "$0.00".to_string(),
        ],
        failure: Some(ChatTurnFailure::NotSent),
        stopped: false,
    }
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

// ---------------------------------------------------------------------------
// Phase-2 Tauri v2 IPC Commands (19–35 from docs/windows-plan.md Section 4)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn discover_local_servers(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<DiscoveredLocalServerDto>, AppError> {
    let active_url = runtime.door_state.config().local_server_url;
    let servers = discover_loopback_servers(Duration::from_millis(800)).await;
    Ok(servers
        .into_iter()
        .map(|s| {
            let active = active_url.as_deref() == Some(s.base_url.as_str());
            DiscoveredLocalServerDto {
                kind: s.kind,
                base_url: s.base_url,
                effort_models: s
                    .models
                    .iter()
                    .filter(|m| takes_response_effort(m))
                    .cloned()
                    .collect(),
                models: s.models,
                active,
            }
        })
        .collect())
}

#[tauri::command]
async fn set_local_server(
    base_url: Option<String>,
    model: Option<String>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let snapshot = runtime.set_local_server_internal(base_url, model)?;
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn list_rag_folders(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<RagFolderDto>, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.list_rag_folders_internal())
        .await?
}

#[tauri::command]
async fn add_rag_folder(
    path: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RagFolderDto, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.add_rag_folder_internal(&path))
        .await?
}

#[tauri::command]
async fn remove_rag_folder(
    folder_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.remove_rag_folder_internal(&folder_id))
        .await?
}

#[tauri::command]
async fn reindex_rag_folder(
    folder_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RagFolderDto, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.reindex_rag_folder_internal(&folder_id))
        .await?
}

#[tauri::command]
async fn get_rag_index_size(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RagIndexSize, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.rag_index_size_internal())
        .await?
}

#[tauri::command]
async fn clear_rag_index(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RagIndexSize, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.clear_rag_index_internal())
        .await?
}

#[tauri::command]
async fn search_rag(
    query: String,
    limit: Option<usize>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<RagHitDto>, AppError> {
    let rt = Arc::clone(&runtime);
    let max_hits = limit.unwrap_or(6).clamp(1, 50);
    let hits = tokio::task::spawn_blocking(move || rt.search_rag_internal(&query, max_hits))
        .await??;
    Ok(hits.into_iter().map(RagHitDto::from).collect())
}

#[tauri::command]
async fn get_provider_credentials_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProviderCredentialsStatusDto, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.provider_credentials_status())
        .await?
}

#[tauri::command]
async fn set_near_api_key(
    api_key: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProviderCredentialsStatusDto, AppError> {
    runtime.workspace_runs.invalidate();
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || {
        {
            let mut guard = rt.credentials.lock().map_err(|_| AppError::StateLock)?;
            guard
                .set_near_api_key(api_key)
                .map_err(|e| AppError::Storage(e.to_string()))?;
        }
        rt.provider_credentials_status()
    })
    .await?
}

#[tauri::command]
async fn verify_near_tee(
    model: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<NearAttestationResultDto, AppError> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    if let Some(refusal) = profile.route_refusal(cloak_core::DoorRoute::Near) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }

    let target_model = model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && m != "cloak-local")
        .or_else(|| {
            cfg.chat_models
                .get(&cloak_core::DoorRoute::Near)
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_NEAR_MODEL.to_string());

    let Some(via) =
        NearRoute::pick(cfg.firewall_snapshot.near_tor, runtime.tor_manager.socks_addr())
    else {
        return Ok(NearAttestationResultDto {
            ok: false,
            model: target_model,
            model_servers: 0,
            gpus: 0,
            model_key_fingerprint: None,
            gateway_tls_sha256: None,
            tls_protocol: None,
            tls_key_exchange: None,
            hybrid_pqc: false,
            summary: "Tor is stopped. Start Tor to check NEAR hardware through Tor, or turn off Tor for NEAR AI.".to_string(),
        });
    };

    let client = match near_client().await {
        Ok(c) => c,
        Err(err) => {
            note_failure("near", &err);
            runtime.trust_state.check_stopped(&target_model, err.code);
            return Ok(NearAttestationResultDto {
                ok: false,
                model: target_model,
                model_servers: 0,
                gpus: 0,
                model_key_fingerprint: None,
                gateway_tls_sha256: None,
                tls_protocol: None,
                tls_key_exchange: None,
                hybrid_pqc: false,
                summary: err.message,
            });
        }
    };

    match client
        .check(&target_model, via, cfg.proof_freshness.seconds(), false)
        .await
    {
        Ok(proof) => {
            runtime
                .trust_state
                .check_passed(&target_model, &proof, cfg.firewall_snapshot.near_tor);
            let summary = proof.summary();
            let key_fp: String = proof.model_key.chars().take(16).collect();
            let tls_fp: String = proof.gateway_tls_key_sha256.chars().take(16).collect();
            Ok(NearAttestationResultDto {
                ok: true,
                model: target_model,
                model_servers: proof.model_servers,
                gpus: proof.gpus,
                model_key_fingerprint: Some(format!("{key_fp}…")),
                gateway_tls_sha256: Some(format!("{tls_fp}…")),
                tls_protocol: proof.tls_protocol,
                tls_key_exchange: proof.tls_key_exchange,
                hybrid_pqc: proof.hybrid_pqc,
                summary,
            })
        }
        Err(err) => {
            note_failure("near", &err);
            runtime.trust_state.check_stopped(&target_model, err.code);
            Ok(NearAttestationResultDto {
                ok: false,
                model: target_model,
                model_servers: 0,
                gpus: 0,
                model_key_fingerprint: None,
                gateway_tls_sha256: None,
                tls_protocol: None,
                tls_key_exchange: None,
                hybrid_pqc: false,
                summary: err.message,
            })
        }
    }
}

#[tauri::command]
async fn set_venice_api_key(
    api_key: Option<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ProviderCredentialsStatusDto, AppError> {
    let rt = Arc::clone(&runtime);
    let status = tokio::task::spawn_blocking(move || {
        {
            let mut guard = rt.credentials.lock().map_err(|_| AppError::StateLock)?;
            guard
                .set_venice_api_key(api_key)
                .map_err(|e| AppError::Storage(e.to_string()))?;
        }
        rt.provider_credentials_status()
    })
    .await??;
    // Clear any stale Venice key expiry alerts whenever the key is removed or rotated.
    expiry_care::sync_venice_key_expiry(&runtime, None).await;
    Ok(status)
}

#[tauri::command]
async fn test_venice_connection(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VeniceConnectionCheckDto, AppError> {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    if let Some(refusal) = profile.route_refusal(cloak_core::DoorRoute::Venice) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }

    let key = {
        let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
        guard.venice_api_key().map(str::to_string)
    };
    let use_tor = cfg.firewall_snapshot.token_tor;
    let not_connected = |summary: String| VeniceConnectionCheckDto {
        ok: false,
        model_count: 0,
        sample_models: Vec::new(),
        via_tor: use_tor,
        latency_ms: 0,
        summary,
    };
    let Some(api_key) = key else {
        return Ok(not_connected(
            "No Venice API key saved yet. Enter your Venice key above and click Save key."
                .to_string(),
        ));
    };

    // Over Tor, the check goes through the Sealed VM, so nothing is sent
    // while Cloak is stopped.
    let sender = match runtime.ensure_sender_client().await {
        Ok(sender) => sender,
        Err(err) => return Ok(not_connected(err.to_string())),
    };
    let client = VeniceClient::new(sender, fresh_64_hex_identity(), use_tor);
    match client.fetch_models(&api_key).await {
        Ok(res) => {
            let count = res.model_ids.len();
            let sample: Vec<String> = res.model_ids.into_iter().take(6).collect();
            let transport = if res.via_tor { "Tor" } else { "Direct HTTPS" };
            Ok(VeniceConnectionCheckDto {
                ok: true,
                model_count: count,
                sample_models: sample,
                via_tor: res.via_tor,
                latency_ms: res.latency_ms,
                summary: format!(
                    "Connected to Venice ({transport} · {}ms · {count} models available)",
                    res.latency_ms
                ),
            })
        }
        Err(err) => {
            note_failure("venice", &err);
            Ok(not_connected(err.message))
        }
    }
}

/// A cloud provider's model list now, exactly as the provider answers it; Chat reads
/// it. Local AI models come from `discover_local_servers` and the managed llama-server.
#[tauri::command]
async fn list_provider_models(
    route: DoorRoute,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let cfg = runtime.door_state.config();
    if let Some(refusal) = cfg.security_profile().route_refusal(route.into()) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }
    let fw = &cfg.firewall_snapshot;
    let listed = match route {
        DoorRoute::Local => {
            return Err(AppError::InvalidInput(
                "Local AI models are found on this PC, not listed by a provider.".to_string(),
            ));
        }
        DoorRoute::Near => {
            let via = NearRoute::pick(fw.near_tor, runtime.tor_manager.socks_addr()).ok_or_else(
                || AppError::Runtime("Tor isn't running. Start Tor in Private Cloud.".to_string()),
            )?;
            near_client()
                .await
                .map_err(|err| {
                    note_failure("near", &err);
                    AppError::Runtime(err.message)
                })?
                .models(via, false)
                .await
        }
        DoorRoute::Venice => {
            // Over Tor, the list comes through the Sealed VM, so it waits for
            // Cloak to run (`WalletView.swift:1042`).
            if fw.token_tor && runtime.vm_sender().is_none() {
                return Err(AppError::Runtime("Start Cloak to load Venice models.".to_string()));
            }
            let sender = runtime.ensure_sender_client().await?;
            VeniceClient::new(sender, fresh_64_hex_identity(), fw.token_tor)
                .fetch_text_models()
                .await
        }
        DoorRoute::Tempo => {
            // As on the Mac, Boundless lists its models only for a wallet that can connect.
            let has_wallet = runtime
                .credentials
                .lock()
                .map_err(|_| AppError::StateLock)?
                .wallet_private_key_for_kind(WalletKind::Tempo)
                .is_some();
            if !has_wallet {
                return Err(AppError::Runtime(
                    "Boundless lists its models once a Tempo wallet is set up in Funds.".to_string(),
                ));
            }
            // Over Tor, the list comes through the Sealed VM, so it waits for
            // Cloak to run (`WalletView.swift:1158`).
            if fw.token_tor && runtime.vm_sender().is_none() {
                return Err(AppError::Runtime(
                    "Start Cloak to load the Boundless models.".to_string(),
                ));
            }
            runtime.ensure_sender_client().await?.list_boundless_models().await
        }
        DoorRoute::Surplus => {
            if fw.token_tor && runtime.vm_sender().is_none() {
                return Err(AppError::Runtime(
                    "Start Cloak to load Surplus models over Tor.".to_string(),
                ));
            }
            let api_key = runtime
                .credentials
                .lock()
                .map_err(|_| AppError::StateLock)?
                .surplus_api_key()
                .map(str::to_string);
            let sender = runtime.ensure_sender_client().await?;
            let (raw, models) =
                cloak_door::SurplusClient::new(sender, fresh_64_hex_identity(), fw.token_tor)
                    .fetch_catalog(api_key.as_deref())
                    .await
                    .map_err(|err| {
                        note_failure("surplus", &err);
                        AppError::Runtime(err.message)
                    })?;
            runtime.parity.set_surplus_catalog(models);
            Ok(raw)
        }
        DoorRoute::Zkapi => match runtime.current_zkapi_client() {
            Some(client) => client.list_models().await,
            None => {
                return Err(AppError::Runtime(
                    "zkAPI lists its models once Tor and the Sealed VM are running.".to_string(),
                ));
            }
        },
    }
    .map_err(|err| {
        note_failure("model", &err);
        AppError::Runtime(err.message)
    })?;
    serde_json::from_slice(&listed).map_err(|_| {
        session_log::note("model", "the provider's model list is not JSON");
        AppError::Runtime("Cloak couldn't read the provider's model list. Try again.".to_string())
    })
}

#[tauri::command]
async fn list_vault_wallets(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<VaultWalletDto>, AppError> {
    let guard = runtime.credentials.lock().map_err(|_| AppError::StateLock)?;
    Ok(guard
        .list_wallets()
        .into_iter()
        .map(VaultWalletDto::from)
        .collect())
}

#[tauri::command]
async fn create_local_wallet(
    kind: VaultWalletKind,
    label: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VaultWalletDto, AppError> {
    let core_kind = cloak_core::WalletKind::try_from(kind).map_err(AppError::InvalidInput)?;
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || {
        let mut guard = rt.credentials.lock().map_err(|_| AppError::StateLock)?;
        let summary = guard
            .create_wallet(core_kind, label)
            .map_err(|e| AppError::Vault(e.to_string()))?;
        Ok(VaultWalletDto::from(summary))
    })
    .await?
}

/// Said when a backup is read with no file chosen.
const NO_BACKUP_FILE: &str = "Choose a backup file.";

#[tauri::command]
async fn export_cloakvault(
    passphrase: String,
    destination_path: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VaultExportResultDto, AppError> {
    let trimmed = destination_path.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Choose where to save the backup.".to_string()));
    }
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || {
        let guard = rt.credentials.lock().map_err(|_| AppError::StateLock)?;
        let summary = guard
            .export_cloakvault(&passphrase, Path::new(&trimmed))
            .map_err(|e| AppError::Vault(e.to_string()))?;
        Ok(VaultExportResultDto::from(summary))
    })
    .await?
}

#[tauri::command]
async fn inspect_cloakvault(
    source_path: String,
    passphrase: String,
) -> Result<VaultInspectResultDto, AppError> {
    let trimmed = source_path.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(NO_BACKUP_FILE.to_string()));
    }
    tokio::task::spawn_blocking(move || {
        let summary = EncryptedCredentialStore::inspect_cloakvault(Path::new(&trimmed), &passphrase)
            .map_err(|e| AppError::Vault(e.to_string()))?;
        Ok(VaultInspectResultDto::from(summary))
    })
    .await?
}

#[tauri::command]
async fn import_cloakvault(
    source_path: String,
    passphrase: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<VaultImportResultDto, AppError> {
    let trimmed = source_path.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(NO_BACKUP_FILE.to_string()));
    }
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || {
        let mut guard = rt.credentials.lock().map_err(|_| AppError::StateLock)?;
        let summary = guard
            .import_cloakvault(Path::new(&trimmed), &passphrase)
            .map_err(|e| AppError::Vault(e.to_string()))?;
        Ok(VaultImportResultDto::from(summary))
    })
    .await?
}

// ---------------------------------------------------------------------------
// Phase-2 Completion & Phase-3 Tauri v2 IPC Commands (36–51 in Section 5)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_wallet_balances(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ChainBalanceSummaryDto, AppError> {
    runtime.compute_wallet_balances().await
}

#[tauri::command]
async fn quote_chain_bridge(
    request: BridgeQuoteRequestDto,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<BridgeQuoteDto, AppError> {
    funds::ensure_wallet_terms(&runtime.door_state.config())?;
    runtime.quote_chain_bridge_internal(request).await
}

#[tauri::command]
async fn execute_chain_bridge(
    request: BridgeExecuteRequestDto,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<BridgeTransferRecordDto, AppError> {
    funds::ensure_wallet_terms(&runtime.door_state.config())?;
    let record = runtime.execute_chain_bridge_internal(request).await?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(record)
}

#[tauri::command]
async fn list_bridge_transfers(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<BridgeTransferRecordDto>, AppError> {
    runtime.list_bridge_transfers_internal()
}

#[tauri::command]
async fn refresh_bridge_transfer_status(
    request_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<BridgeTransferRecordDto, AppError> {
    runtime
        .refresh_bridge_transfer_status_internal(&request_id)
        .await
}

#[tauri::command]
async fn list_gguf_catalog(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<GgufCatalogSnapshotDto, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || rt.list_gguf_catalog_internal())
        .await?
}

#[tauri::command]
async fn download_gguf_model(
    model_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<GgufModelStatusDto, AppError> {
    let spec =
        find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let on_disk = || {
        GgufModelStatusDto::from(&inspect_model_on_disk(&models_dir, spec.clone())).downloaded_bytes
    };
    run_download(&app, &runtime, &spec.id, &spec.display_name, &spec.files, on_disk).await?;
    Ok(GgufModelStatusDto::from(&inspect_model_on_disk(&models_dir, spec)))
}

/// Downloads the Unfiltered adapter of `model_id` as Download does a model, so Pause and Cancel
/// (commands 86 and 87) take the adapter's id (the Mac's `UnfilteredAdapterSection`).
#[tauri::command]
async fn download_unfiltered_adapter(
    model_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<UnfilteredAdapterDto, AppError> {
    let spec =
        find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let adapter = spec.unfiltered_lora.ok_or_else(|| {
        AppError::InvalidInput(format!("{} has no Unfiltered adapter.", spec.display_name))
    })?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let on_disk = || inspect_adapter_on_disk(&models_dir, adapter.clone()).downloaded_bytes;
    let files = [adapter.file.clone()];
    run_download(&app, &runtime, &adapter.id, "Unfiltered adapter", &files, on_disk).await?;
    Ok(UnfilteredAdapterDto::from(&inspect_adapter_on_disk(&models_dir, adapter)))
}

/// Downloads `files` into the models folder under `id`, telling the window how it goes, until it
/// ends or Pause or Cancel stops it; Cancel deletes what was downloaded. `on_disk` answers how
/// much of it is on this PC.
async fn run_download(
    app: &AppHandle,
    runtime: &CloakRuntime,
    id: &str,
    name: &str,
    files: &[ModelFileSpec],
    on_disk: impl Fn() -> u64,
) -> Result<(), AppError> {
    let models_dir = default_models_dir(&runtime.data_dir);
    let total_bytes: u64 = files.iter().map(|f| f.size).sum();
    let initial_file = files
        .iter()
        .find(|f| f.is_weights_gguf())
        .or_else(|| files.first())
        .map_or_else(|| id.to_string(), |f| f.path.clone());

    struct DownloadSlotGuard<'a> {
        runtime: &'a CloakRuntime,
        id: String,
    }
    impl Drop for DownloadSlotGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut downloads) = self.runtime.downloads.lock() {
                downloads.remove(&self.id);
            }
        }
    }

    let (stop_tx, stop_rx) = oneshot::channel();
    {
        let mut downloads = runtime.downloads.lock().map_err(|_| AppError::StateLock)?;
        if downloads.contains_key(id) {
            return Err(AppError::InvalidInput(format!(
                "{name} is already downloading."
            )));
        }
        downloads.insert(id.to_string(), Some(stop_tx));
    }
    let _slot_guard = DownloadSlotGuard {
        runtime,
        id: id.to_string(),
    };

    let already = on_disk();
    let _ = app.emit(
        EVENT_MODEL_DOWNLOAD_PROGRESS,
        ModelDownloadProgressEvent {
            model_id: id.to_string(),
            file_name: initial_file.clone(),
            downloaded_bytes: already,
            total_bytes,
            percent: already as f64 / total_bytes.max(1) as f64 * 100.0,
            phase: "downloading".to_string(),
            message: format!("Starting download of {name}…"),
        },
    );

    let app_for_progress = app.clone();
    let model_name_for_progress = name.to_string();
    let throttle_state = Arc::new(Mutex::new((
        Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now),
        -1.0_f64,
        usize::MAX,
    )));

    let download = download_files(&models_dir, id, files, move |prog| {
        if prog.reused {
            session_log::note(
                "model",
                format!("used {} already on this PC", prog.file_path),
            );
        }
        let total = prog.overall_total_bytes.max(1);
        let pct = ((prog.overall_bytes_downloaded as f64) / (total as f64) * 100.0).clamp(0.0, 99.9);
        let should_emit = if let Ok(mut st) = throttle_state.lock() {
            let now = Instant::now();
            let file_changed = st.2 != prog.file_index;
            let pct_jumped = (pct - st.1).abs() >= 1.0;
            let interval_elapsed = now.duration_since(st.0) >= Duration::from_millis(180);
            let done_file = prog.file_bytes_downloaded >= prog.file_total_bytes;
            if file_changed || pct_jumped || interval_elapsed || done_file {
                *st = (now, pct, prog.file_index);
                true
            } else {
                false
            }
        } else {
            false
        };

        if should_emit {
            let phase = if prog.file_bytes_downloaded >= prog.file_total_bytes {
                "verifying"
            } else {
                "downloading"
            };
            let message = if prog.reused {
                format!(
                    "Found {} on this PC ({}/{})",
                    prog.file_path,
                    prog.file_index + 1,
                    prog.total_files
                )
            } else if phase == "verifying" {
                format!(
                    "Verifying SHA-256 for {} ({}/{})…",
                    prog.file_path,
                    prog.file_index + 1,
                    prog.total_files
                )
            } else {
                format!(
                    "Downloading {} · file {}/{} ({})",
                    model_name_for_progress,
                    prog.file_index + 1,
                    prog.total_files,
                    prog.file_path
                )
            };
            let _ = app_for_progress.emit(
                EVENT_MODEL_DOWNLOAD_PROGRESS,
                ModelDownloadProgressEvent {
                    model_id: prog.model_id,
                    file_name: prog.file_path,
                    downloaded_bytes: prog.overall_bytes_downloaded,
                    total_bytes: prog.overall_total_bytes,
                    percent: pct,
                    phase: phase.to_string(),
                    message,
                },
            );
        }
    });
    // Pause and Cancel drop the download, which keeps each `.part` file it was writing.
    // `_slot_guard` keeps `id` reserved until Cancel cleanup finishes so a concurrent
    // delete or second download cannot race partial files.
    let outcome = tokio::select! {
        result = download => Ok(result),
        Ok(stop) = stop_rx => Err(stop),
    };

    let result = match outcome {
        Ok(result) => result,
        Err(stop) => {
            if stop == DownloadStop::Cancel {
                let dir = models_dir.clone();
                let id = id.to_string();
                tokio::task::spawn_blocking(move || delete_model_files(&dir, &id))
                    .await?
                    .map_err(logged("model", AppError::Model))?;
            }
            let (phase, message, kept) = match stop {
                DownloadStop::Pause => ("paused", format!("Paused {name}"), on_disk()),
                DownloadStop::Cancel => ("cancelled", format!("Cancelled {name}"), 0),
            };
            let _ = app.emit(
                EVENT_MODEL_DOWNLOAD_PROGRESS,
                ModelDownloadProgressEvent {
                    model_id: id.to_string(),
                    file_name: initial_file,
                    downloaded_bytes: kept,
                    total_bytes,
                    percent: kept as f64 / total_bytes.max(1) as f64 * 100.0,
                    phase: phase.to_string(),
                    message,
                },
            );
            return Ok(());
        }
    };

    match result {
        Ok(()) => {
            // Every file is here and checked, which puts right a stop for this model's files;
            // it goes before the window hears, so what the window reads next no longer has it.
            runtime.clear_model_stop(id);
            let _ = app.emit(
                EVENT_MODEL_DOWNLOAD_PROGRESS,
                ModelDownloadProgressEvent {
                    model_id: id.to_string(),
                    file_name: initial_file,
                    downloaded_bytes: total_bytes,
                    total_bytes,
                    percent: 100.0,
                    phase: "complete".to_string(),
                    message: format!("SHA-256 verified · {name} ready to run locally"),
                },
            );
            Ok(())
        }
        Err(err) => {
            let msg = err.to_string();
            let _ = app.emit(
                EVENT_MODEL_DOWNLOAD_PROGRESS,
                ModelDownloadProgressEvent {
                    model_id: id.to_string(),
                    file_name: initial_file,
                    downloaded_bytes: 0,
                    total_bytes,
                    percent: 0.0,
                    phase: "failed".to_string(),
                    message: msg.clone(),
                },
            );
            Err(AppError::Model(msg))
        }
    }
}

/// Pauses a model download under way; what has downloaded so far stays for Download to continue
/// (`ModelDownload.pause()` on the Mac). Answers whether a download was under way.
#[tauri::command]
async fn pause_gguf_download(
    model_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    runtime.stop_download(&model_id, DownloadStop::Pause)
}

/// Cancels a model download under way and deletes what has downloaded so far
/// (`ModelDownload.cancel()` on the Mac). Answers whether a download was under way.
#[tauri::command]
async fn cancel_gguf_download(
    model_id: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    runtime.stop_download(&model_id, DownloadStop::Cancel)
}

#[tauri::command]
async fn delete_gguf_model(
    model_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    let trimmed = model_id.trim().to_string();
    let _ = runtime.stop_download(&trimmed, DownloadStop::Cancel);
    let deadline = Instant::now() + Duration::from_secs(5);
    while runtime.is_downloading(&trimmed) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let rt = Arc::clone(&runtime);
    let deleted = tokio::task::spawn_blocking(move || rt.delete_gguf_model_internal(&trimmed))
        .await
        .map_err(|e| AppError::Model(format!("Delete model worker failed: {e}")))??;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(deleted)
}

/// Shows the model's folder in File Explorer, beside Repair Model (the Mac's Show in Finder,
/// `Fix.showModel`; command 231).
#[tauri::command]
async fn show_gguf_model(
    model_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let spec =
        find_curated_model(model_id.trim(), None).map_err(logged("model", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let dir = cloak_core::models::installed_model_dir(&models_dir, &spec);
    app.opener().reveal_item_in_dir(&dir).map_err(|e| {
        session_log::note("model", format!("could not show {}: {e:?}", spec.display_name));
        AppError::Model("Cloak couldn't open the model's folder. Try again.".to_string())
    })
}

/// The programs Cloak started, each with its arguments, as last started since Cloak
/// opened: Tor, then the local model server (the Mac's Commands list,
/// `RegentsCloak/SettingsView.swift:3626`).
#[tauri::command]
async fn started_commands(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<Vec<String>>, AppError> {
    Ok([runtime.tor_manager.command(), runtime.managed_llama.command()]
        .into_iter()
        .flatten()
        .collect())
}

#[tauri::command]
async fn get_managed_llama_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ManagedLlamaStatusDto, AppError> {
    Ok(runtime.managed_llama_status_dto(runtime.managed_llama.status()))
}

#[tauri::command]
async fn start_managed_llama(
    model_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ManagedLlamaStatusDto, AppError> {
    runtime.workspace_runs.invalidate();
    runtime.set_model_stop(None);
    let trimmed = model_id.trim().to_string();
    let spec =
        find_curated_model(&trimmed, None).map_err(logged("model", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let inspected = inspect_model_on_disk(&models_dir, spec.clone());

    let weights_path = match (inspected.installed, inspected.weights_path) {
        (true, Some(path)) => path,
        _ => {
            runtime.set_model_stop(Some(ModelStopDto::missing(&spec.id, &spec.display_name)));
            return Err(AppError::Model(format!("Download {} to start it.", spec.display_name)));
        }
    };

    // With Unfiltered on, a model that has the adapter starts with it, as the Mac answers with it.
    let adapter = inspected
        .unfiltered
        .filter(|_| runtime.door_state.config().unfiltered_local);
    if adapter.as_ref().is_some_and(|a| !a.installed) {
        return Err(AppError::Model(format!(
            "Download the Unfiltered adapter to start {}, or turn Unfiltered off.",
            spec.display_name
        )));
    }

    let verify_spec = spec.clone();
    let checked = tokio::task::spawn_blocking(move || {
        cloak_core::models::verify_installed_model(&models_dir, &verify_spec)
            .map(|()| adapter.map(|a| verify_adapter(&models_dir, &a.spec)).transpose())
    })
    .await?;
    // A model file that no longer matches has Repair as its fix; the adapter's is said as it came.
    let lora_path = checked
        .inspect_err(|err| {
            if matches!(err, ModelError::ModifiedModel(_)) {
                runtime.set_model_stop(Some(ModelStopDto::changed(&spec.id, &spec.display_name)));
            }
        })
        .and_then(|adapter| adapter)
        .map_err(logged("model", AppError::Model))?;
    // The worker runs only as the file checked here, as the Mac places it (`placeWorker`).
    let worker = pins::checked(pins::WORKER, locate_llama_server())
        .await
        .map_err(|(reason, detail)| {
            session_log::note("model", detail);
            AppError::Model(reason.to_string())
        })?;
    let mut cfg = ManagedLlamaConfig::new(&spec.id, &spec.display_name, weights_path);
    cfg.binary_override = Some(worker);
    cfg.mmproj_path = inspected.mmproj_path;
    cfg.lora_path = lora_path;
    let max_ctx_for_ram = detect_system_memory_gib().map_or(8_192, |gb| {
        if gb <= 16 {
            8_192
        } else {
            16_384
        }
    });
    cfg.ctx_size = spec.context_tokens.clamp(4_096, max_ctx_for_ram);
    cfg.sleep_idle = runtime.door_state.config().free_memory.after();

    // Single-active-model mutual exclusion: release the prompt rewriter before loading Local Chat.
    runtime.rewording.stop();
    let status = runtime.managed_llama.start(cfg).await.map_err(|e| {
        session_log::note("model", format!("could not start {}: {e:?}", spec.display_name));
        AppError::Model(e.to_string())
    })?;
    session_log::note("model", format!("started {}", spec.display_name));

    // The model started is Local AI's choice, as the Mac's Use on a built-in model.
    let snap = runtime.set_local_server_internal(None, Some(spec.display_name.clone()))?;
    sync_tray_and_emit(&app, &snap);

    Ok(runtime.managed_llama_status_dto(status))
}

#[tauri::command]
async fn stop_managed_llama(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ManagedLlamaStatusDto, AppError> {
    runtime.workspace_runs.invalidate();
    let rt = Arc::clone(&runtime);
    let status = tokio::task::spawn_blocking(move || rt.managed_llama.stop())
        .await?;
    session_log::note("model", "stopped");
    runtime.point_local_upstream()?;

    Ok(runtime.managed_llama_status_dto(status))
}

#[tauri::command]
async fn get_phase3_runtime_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(&runtime);
    tokio::task::spawn_blocking(move || Ok(rt.phase3_runtime_status()))
        .await?
}

#[tauri::command]
async fn start_tor_daemon(
    control: State<'_, Arc<Control>>,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    control.press(Part::Tor, true).await
}

#[tauri::command]
async fn stop_tor_daemon(
    control: State<'_, Arc<Control>>,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    control.press(Part::Tor, false).await
}

/// Starts or stops Tor for Private Cloud or the tray, then shows the change in both.
async fn run_tor(
    app: &AppHandle,
    runtime: &Arc<CloakRuntime>,
    start: bool,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(runtime);
    let status = tokio::task::spawn_blocking(move || {
        if start {
            rt.start_tor_daemon_internal()
        } else {
            Ok(rt.stop_tor_daemon_internal())
        }
    })
    .await?;
    match (&status, start) {
        (Ok(_), true) => session_log::note("tor", "started"),
        (Ok(_), false) => session_log::note("tor", "stopped"),
        (Err(err), _) => session_log::note("tor", format!("could not start: {err}")),
    }
    sync_tray_and_emit(app, &runtime.snapshot());
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    status
}

#[tauri::command]
async fn start_zkapi_vm(
    control: State<'_, Arc<Control>>,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    control.press(Part::SealedVm, true).await
}

#[tauri::command]
async fn stop_zkapi_vm(
    control: State<'_, Arc<Control>>,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    control.press(Part::SealedVm, false).await
}

/// Starts or stops the Sealed VM for Private Cloud or `cloak`, then shows the change in
/// Private Cloud.
async fn run_vm(
    app: &AppHandle,
    runtime: &Arc<CloakRuntime>,
    start: bool,
) -> Result<Phase3RuntimeStatusDto, AppError> {
    let rt = Arc::clone(runtime);
    let status = tokio::task::spawn_blocking(move || {
        if start {
            return rt.start_zkapi_vm_internal();
        }
        let status = rt.stop_zkapi_vm_internal();
        // A Sealed VM that stopped by itself is left as it stopped, keeping why.
        if status.vm_state == "stopped" || status.vm_stop.is_some() {
            Ok(status)
        } else {
            Err(AppError::Runtime(status.vm_summary))
        }
    })
    .await?;
    match (&status, start) {
        (Ok(_), true) => session_log::note("vm", "started the Sealed VM"),
        (Ok(_), false) => session_log::note("vm", "stopped the Sealed VM"),
        (Err(err), true) => {
            session_log::note("vm", format!("could not start the Sealed VM: {err}"))
        }
        (Err(_), false) => session_log::note("vm", "could not stop the Sealed VM"),
    }
    let _ = app.emit(EVENT_TOR_CHANGED, ());
    status
}

// ---------------------------------------------------------------------------
// Tripwire HUD & Quick Bar Commands
// ---------------------------------------------------------------------------

fn present_tripwire_hud(
    app: &AppHandle,
    runtime: &CloakRuntime,
    prompt: TripwirePromptEvent,
) -> Result<(), AppError> {
    {
        let mut guard = runtime
            .active_tripwire
            .lock()
            .map_err(|_| AppError::StateLock)?;
        *guard = Some(prompt.clone());
    }

    let (window, created) = ensure_tripwire_window(app).ok_or(AppError::Window)?;

    position_tripwire_window(&window);
    configure_tripwire_non_activating(&window);

    let _ = app.emit_to("tripwire", EVENT_TRIPWIRE_PROMPT, &prompt);
    window.show()?;
    if created {
        let app_clone = app.clone();
        let prompt_clone = prompt.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = app_clone.emit_to("tripwire", EVENT_TRIPWIRE_PROMPT, &prompt_clone);
        });
    }
    #[cfg(target_os = "linux")]
    if is_wayland_session() {
        notify_linux_tripwire(&prompt);
    }
    Ok(())
}

#[tauri::command]
async fn toggle_quick_bar(app: AppHandle) -> Result<(), AppError> {
    toggle_quickbar_window(&app)
}

/// The Quick Bar's Open in Chat: opens `text` in a new Chat conversation's
/// message box in the main window (`QuickPrompt.swift:776`).
#[tauri::command]
async fn open_chat_with_draft(app: AppHandle, text: String) -> Result<(), AppError> {
    let created = show_main_window(&app);
    let _ = app.emit_to("main", EVENT_CHAT_COMPOSE, text.clone());
    if created {
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let _ = app_clone.emit_to("main", EVENT_CHAT_COMPOSE, text);
        });
    }
    Ok(())
}

/// The tray panel's ways into the main window, each on one of the tray's screens (the Mac
/// panel's tiles, Inspect and footer links, `MenuPanel.swift:685`, `:883`, `:978`).
#[tauri::command]
async fn open_main_window(app: AppHandle, screen: String) -> Result<(), AppError> {
    match screen.as_str() {
        "chat" | "apps" | "cloud" | "general" | "tour" | "updates" => {
            open_screen(&app, &screen);
            Ok(())
        }
        other => Err(AppError::InvalidInput(format!("No screen named {other}."))),
    }
}

/// The tray panel's "Try a cloud model…": opens a new chat on `route` in the main window
/// (the Mac's `tryCloudModel`, `RegentsCloakApp.swift:856`).
#[tauri::command]
async fn open_new_chat(app: AppHandle, route: DoorRoute) -> Result<(), AppError> {
    show_main_window(&app);
    Ok(app.emit_to("main", EVENT_CHAT_NEW, route)?)
}

#[tauri::command]
async fn preview_tripwire_hud(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let prompt = TripwirePromptEvent {
        id: Uuid::new_v4().to_string(),
        app_name: "Claude Code".to_string(),
        destination: "Direct Venice".to_string(),
        secret_kinds: vec!["OpenAI API Key".to_string(), "Env Secret".to_string()],
        can_reroute_local: true,
        timeout_seconds: 8,
    };
    present_tripwire_hud(&app, &runtime, prompt)
}

fn take_matching_tripwire(
    slot: &Mutex<Option<TripwirePromptEvent>>,
    prompt_id: &str,
) -> Result<(Option<TripwirePromptEvent>, bool), AppError> {
    let mut guard = slot.lock().map_err(|_| AppError::StateLock)?;
    let matches = guard
        .as_ref()
        .is_some_and(|p| prompt_id.is_empty() || p.id == prompt_id);
    if matches {
        Ok((guard.take(), false))
    } else {
        Ok((None, guard.is_some()))
    }
}

#[tauri::command]
async fn resolve_tripwire_decision(
    prompt_id: String,
    decision: TripwireDecision,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let (active, has_newer_active) =
        take_matching_tripwire(&runtime.active_tripwire, &prompt_id)?;

    if let Some(prompt) = active {
        let secrets = match prompt.secret_kinds.len() {
            1 => "1 secret".to_string(),
            n => format!("{n} secrets"),
        };
        let (status, route, summary) = match decision {
            TripwireDecision::Block => (
                "blocked",
                DoorRoute::Venice,
                format!("Blocked {secrets} from {} before sending", prompt.app_name),
            ),
            TripwireDecision::ScrubAndSend => (
                "scrubbed",
                DoorRoute::Venice,
                format!(
                    "Scrubbed {secrets} and forwarded {} safely",
                    prompt.app_name
                ),
            ),
            TripwireDecision::RerouteLocal => (
                "allowed",
                DoorRoute::Local,
                format!("Rerouted {} to this PC", prompt.app_name),
            ),
        };
        let default_model = runtime.door_state.config().default_model;
        runtime.record_ui_activity(ActivityEntryDto {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now().to_rfc3339(),
            app_name: prompt.app_name,
            route,
            model: if route == DoorRoute::Local {
                default_model
            } else {
                "qwen3-235b-a22b".to_string()
            },
            status: status.to_string(),
            secrets_blocked: prompt.secret_kinds.len() as u32,
            entities_masked: 0,
            secret_kinds: prompt.secret_kinds,
            cost_micro_usd: 0,
            summary,
            destination_host: route.destination_host().to_string(),
            privacy_mode: "Secret alert".to_string(),
            signature_status: None,
            redacted_wire_preview: "Your choice was recorded. Secrets are never saved.".to_string(),
        });
    }

    if !has_newer_active
        && let Some(win) = app.get_webview_window("tripwire")
    {
        let _ = win.hide();
        schedule_window_hibernation(&app, "tripwire");
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(())
}

/// Stops all local helper processes before the Windows NSIS/MSI updater replaces binaries.
#[tauri::command]
async fn prepare_for_update(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    app.state::<websites::ActiveImport>().cancel_all();
    if let Some(wallet) = app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>() {
        wallet.stop_session().await;
    }
    runtime.invalidate_sender_client().await;
    let rt = Arc::clone(&runtime);
    let _ = tokio::task::spawn_blocking(move || {
        rt.shutdown_subprocesses();
    })
    .await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Linux Desktop Helpers (Wayland/NVIDIA WebKitGTK guard, Autostart, Quick Bar IPC)
// ---------------------------------------------------------------------------

/// Pure predicate deciding whether to set `WEBKIT_DISABLE_DMABUF_RENDERER=1` at startup.
/// Guards against blank WebKitGTK frames on NVIDIA + Wayland while respecting any explicit user override.
pub fn should_disable_webkit_dmabuf(
    has_nvidia: bool,
    is_wayland: bool,
    existing_env: Option<&str>,
) -> bool {
    has_nvidia
        && is_wayland
        && existing_env.is_none_or(|v| v.trim().is_empty())
}

/// Pure Wayland session detector (`XDG_SESSION_TYPE=wayland` or non-empty `WAYLAND_DISPLAY`).
pub fn detect_wayland_from_env(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
) -> bool {
    session_type.is_some_and(|s| s.trim().eq_ignore_ascii_case("wayland"))
        || wayland_display.is_some_and(|d| !d.trim().is_empty())
}

/// Returns `true` when running inside a Linux Wayland session.
pub fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        let session = std::env::var("XDG_SESSION_TYPE").ok();
        let display = std::env::var("WAYLAND_DISPLAY").ok();
        detect_wayland_from_env(session.as_deref(), display.as_deref())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Applies the NVIDIA + Wayland WebKitGTK DMABUF fallback BEFORE GTK/WebKit initializes.
/// Must be called from `main()` before spawning threads or constructing `tauri::Builder`.
#[cfg(target_os = "linux")]
pub fn configure_linux_graphics_env() {
    let has_nvidia = Path::new("/dev/nvidiactl").exists();
    let is_wayland = is_wayland_session();
    let existing = std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok();
    if should_disable_webkit_dmabuf(has_nvidia, is_wayland, existing.as_deref()) {
        // SAFETY: Called once in single-threaded `main()` before GTK/WebKit or Tokio start.
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
}

fn shortcut_refusal_message(text: &str, saved: Option<&str>, kept_active: bool) -> String {
    if is_wayland_session() {
        return format!(
            "Wayland didn't accept global shortcut {text}. Bind `cloak quickbar` in your desktop shortcut settings instead."
        );
    }
    let os_name = match PlatformKind::current() {
        PlatformKind::Windows => "Windows",
        PlatformKind::Macos => "macOS",
        PlatformKind::Linux => "Linux",
    };
    match (saved, kept_active) {
        (Some(kept), true) => {
            format!("{os_name} didn't accept {text}. {kept} is still the shortcut.")
        }
        (Some(kept), false) if kept != text => {
            format!("{os_name} didn't accept {text} or {kept}. Choose another.")
        }
        _ => format!("{os_name} didn't accept {text}. Choose another."),
    }
}

/// Path to the XDG autostart desktop entry (`$XDG_CONFIG_HOME/autostart/sh.regents.cloak.desktop`).
pub fn linux_autostart_desktop_path(xdg_config_home: Option<&Path>, home: &Path) -> PathBuf {
    let base = xdg_config_home
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config"));
    base.join("autostart").join("sh.regents.cloak.desktop")
}

/// Renders a valid freedesktop.org `.desktop` autostart entry for Regents Cloak.
pub fn render_linux_autostart_desktop_entry(exec_path: &Path) -> String {
    let escaped_exec = exec_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Regents Cloak\n\
         Comment=Private local and cloud AI firewall\n\
         Exec=\"{escaped_exec}\" {bg}\n\
         Icon=sh.regents.cloak\n\
         Terminal=false\n\
         Categories=Development;Security;Utility;\n\
         X-GNOME-Autostart-enabled=true\n\
         StartupNotify=false\n",
        bg = login_item::BACKGROUND_FLAG,
    )
}

/// Enables or disables the Linux XDG autostart `.desktop` entry inside `xdg_config_home` / `home`.
pub fn set_linux_autostart_in(
    xdg_config_home: Option<&Path>,
    home: &Path,
    exec_path: &Path,
    enabled: bool,
) -> Result<bool, AppError> {
    let desktop_path = linux_autostart_desktop_path(xdg_config_home, home);
    if enabled {
        let entry = render_linux_autostart_desktop_entry(exec_path);
        storage::write_owner_only_atomically(&desktop_path, entry.as_bytes())
            .map_err(|e| AppError::Runtime(format!("Failed writing autostart entry: {e}")))?;
        Ok(true)
    } else {
        if desktop_path.exists() {
            fs::remove_file(&desktop_path)
                .map_err(|e| AppError::Runtime(format!("Failed removing autostart entry: {e}")))?;
        }
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
fn notify_linux_tripwire(prompt: &TripwirePromptEvent) {
    let summary = format!("Cloak Secret Tripwire — {}", prompt.app_name);
    let kinds = if prompt.secret_kinds.is_empty() {
        "Sensitive credential".to_string()
    } else {
        prompt.secret_kinds.join(", ")
    };
    let body = format!(
        "Paused outbound request to {} ({kinds}). Open Cloak to block, scrub, or reroute locally.",
        prompt.destination
    );
    let _ = std::process::Command::new("notify-send")
        .args([
            "--app-name=Regents Cloak",
            "--urgency=critical",
            "--icon=security-high",
            &summary,
            &body,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(unix)]
fn spawn_quickbar_unix_listener(app: AppHandle) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    std::thread::spawn(move || {
        let rt_dir = storage::default_runtime_dir();
        if storage::make_owner_only_dir(&rt_dir).is_err() {
            return;
        }
        let sock_path = rt_dir.join("quickbar.sock");
        let _ = fs::remove_file(&sock_path);
        let Ok(listener) = UnixListener::bind(&sock_path) else {
            return;
        };
        let _ = storage::set_owner_only_file_permissions(&sock_path);

        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let cmd = line.trim();
                if cmd == "toggle-quickbar" || cmd.is_empty() {
                    let _ = toggle_quickbar_window(&app);
                }
                let mut stream = reader.into_inner();
                let _ = stream.write_all(b"ok\n");
                let _ = stream.flush();
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Window, Tray & Platform Helpers (Lazy WebView Creation + 30s Hibernation)
// ---------------------------------------------------------------------------

/// Tracks generation tokens per WebView label so hidden windows stay warm for 30s
/// (~20 ms instant reopen) and then destroy cleanly to reclaim ~400–550 MB of tray RAM.
#[derive(Default)]
struct WindowHibernator(Mutex<HashMap<String, u64>>);

impl WindowHibernator {
    fn bump(&self, label: &str) -> u64 {
        if let Ok(mut map) = self.0.lock() {
            let entry = map.entry(label.to_string()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        } else {
            0
        }
    }

    fn matches(&self, label: &str, token: u64) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|m| m.get(label).copied())
            .is_some_and(|current| current == token)
    }
}

fn cancel_window_hibernation(app: &AppHandle, label: &str) {
    if let Some(hib) = app.try_state::<WindowHibernator>() {
        hib.bump(label);
    }
}

pub(crate) fn schedule_window_hibernation(app: &AppHandle, label: &'static str) {
    let Some(hib) = app.try_state::<WindowHibernator>() else {
        return;
    };
    let token = hib.bump(label);
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(cloak_core::DEFAULT_WEBVIEW_HIBERNATE_DELAY).await;
        let still_idle = app_handle
            .try_state::<WindowHibernator>()
            .is_some_and(|h| h.matches(label, token));
        if !still_idle {
            return;
        }
        if let Some(win) = app_handle.get_webview_window(label)
            && !win.is_visible().unwrap_or(false)
        {
            let _ = win.destroy();
        }
    });
}

fn ensure_main_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "main");
    if let Some(win) = app.get_webview_window("main") {
        return Some((win, false));
    }
    let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Regents Cloak")
        .inner_size(1280.0, 720.0)
        .min_inner_size(860.0, 580.0)
        .resizable(true)
        .center()
        .decorations(true)
        .visible(false)
        .build()
        .ok()?;
    apply_windows_mica(&win);
    Some((win, true))
}

fn ensure_quickbar_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "quickbar");
    if let Some(win) = app.get_webview_window("quickbar") {
        return Some((win, false));
    }
    let win = WebviewWindowBuilder::new(
        app,
        "quickbar",
        WebviewUrl::App("index.html?window=quickbar".into()),
    )
    .title("Cloak Quick Bar")
    .inner_size(640.0, 420.0)
    .resizable(false)
    .center()
    .decorations(false)
    .always_on_top(true)
    .visible(false)
    .skip_taskbar(true)
    .build()
    .ok()?;
    Some((win, true))
}

fn ensure_traypanel_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "traypanel");
    if let Some(win) = app.get_webview_window("traypanel") {
        return Some((win, false));
    }
    let win = WebviewWindowBuilder::new(
        app,
        "traypanel",
        WebviewUrl::App("index.html?window=traypanel".into()),
    )
    .title("Cloak")
    .inner_size(360.0, 560.0)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .visible(false)
    .skip_taskbar(true)
    .build()
    .ok()?;
    Some((win, true))
}

fn ensure_tripwire_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "tripwire");
    if let Some(win) = app.get_webview_window("tripwire") {
        return Some((win, false));
    }
    let win = WebviewWindowBuilder::new(
        app,
        "tripwire",
        WebviewUrl::App("index.html?window=tripwire".into()),
    )
    .title("Cloak Secret Tripwire")
    .inner_size(440.0, 170.0)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .focused(false)
    .visible(false)
    .skip_taskbar(true)
    .build()
    .ok()?;
    configure_tripwire_non_activating(&win);
    Some((win, true))
}

pub(crate) fn ensure_permission_window(app: &AppHandle) -> Option<(WebviewWindow, bool)> {
    cancel_window_hibernation(app, "permission");
    if let Some(win) = app.get_webview_window("permission") {
        return Some((win, false));
    }
    let win = WebviewWindowBuilder::new(
        app,
        "permission",
        WebviewUrl::App("index.html?window=permission".into()),
    )
    .title("Cloak Permission Request")
    .inner_size(440.0, 290.0)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .focused(false)
    .visible(false)
    .skip_taskbar(true)
    .build()
    .ok()?;
    configure_tripwire_non_activating(&win);
    Some((win, true))
}

fn show_main_window(app: &AppHandle) -> bool {
    if let Some((win, created)) = ensure_main_window(app) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return created;
    }
    false
}

/// Shows the main window on one of its screens for a tray item: "chat", "apps", "cloud",
/// "general", "tour" or "updates".
fn open_screen(app: &AppHandle, screen: &str) {
    let created = show_main_window(app);
    let _ = app.emit_to("main", EVENT_OPEN_SCREEN, screen);
    if created {
        let app_clone = app.clone();
        let screen_owned = screen.to_string();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let _ = app_clone.emit_to("main", EVENT_OPEN_SCREEN, screen_owned);
        });
    }
}

fn toggle_quickbar_window(app: &AppHandle) -> Result<(), AppError> {
    let (win, _created) = ensure_quickbar_window(app).ok_or(AppError::Window)?;

    if win.is_visible().unwrap_or(false) {
        // Hiding stops and clears the Quick Bar, as the Mac's `dismiss` does (`QuickPrompt.swift:219`).
        win.hide()?;
        app.emit_to("quickbar", EVENT_QUICKBAR_HIDDEN, ())?;
        schedule_window_hibernation(app, "quickbar");
    } else {
        let _ = win.center();
        win.show()?;
        let _ = win.set_focus();
    }
    Ok(())
}

/// When the tray panel last hid on losing focus.
#[derive(Default)]
struct TrayPanelHidden(Mutex<Option<Instant>>);

/// A left click on the tray icon: opens the tray panel beside the pointer, inside the free
/// part of the screen the pointer is on, or closes it (the Mac's `MenuPanelController`).
fn toggle_tray_panel(app: &AppHandle, pointer: PhysicalPosition<f64>) {
    let just_hid = app.state::<TrayPanelHidden>().0.lock().is_ok_and(
        |hid| matches!(*hid, Some(at) if at.elapsed() < TRAY_PANEL_REOPEN_DELAY),
    );
    if just_hid {
        if let Some(panel) = app.get_webview_window("traypanel") {
            let _ = panel.hide();
            schedule_window_hibernation(app, "traypanel");
        }
        return;
    }
    let Some((panel, _created)) = ensure_traypanel_window(app) else {
        return;
    };
    if panel.is_visible().unwrap_or(false) {
        let _ = panel.hide();
        schedule_window_hibernation(app, "traypanel");
        return;
    }
    if let (Ok(Some(monitor)), Ok(size), Ok(scale)) = (
        panel.monitor_from_point(pointer.x, pointer.y),
        panel.outer_size(),
        panel.scale_factor(),
    ) {
        let size = size
            .to_logical::<f64>(scale)
            .to_physical::<i32>(monitor.scale_factor());
        let work = monitor.work_area();
        let margin = (12.0 * monitor.scale_factor()) as i32;
        let (left, top) = (work.position.x + margin, work.position.y + margin);
        let right = work.position.x + work.size.width as i32 - size.width - margin;
        let bottom = work.position.y + work.size.height as i32 - size.height - margin;
        let x = (pointer.x as i32 - size.width / 2).clamp(left, right.max(left));
        let y = (pointer.y as i32 - size.height - margin).clamp(top, bottom.max(top));
        let _ = panel.set_position(PhysicalPosition::new(x, y));
    }
    let _ = panel.show();
    let _ = panel.set_focus();
}

/// Opens or closes the tray panel centered on the current monitor (used on Linux where
/// StatusNotifierItem / AppIndicator opens its menu on left click without pointer coordinates).
#[cfg(target_os = "linux")]
fn toggle_tray_panel_centered(app: &AppHandle) {
    let Some((panel, _created)) = ensure_traypanel_window(app) else {
        return;
    };
    if panel.is_visible().unwrap_or(false) {
        let _ = panel.hide();
        schedule_window_hibernation(app, "traypanel");
        return;
    }
    let _ = panel.center();
    let _ = panel.show();
    let _ = panel.set_focus();
}

fn position_tripwire_window(window: &WebviewWindow) {
    if let Ok(Some(monitor)) = window.current_monitor() {
        let work = monitor.work_area();
        let scale = monitor.scale_factor().max(1.0);
        let hud_w = (440.0 * scale).round() as i32;
        #[cfg(target_os = "windows")]
        let hud_h = (170.0 * scale).round() as i32;
        let margin = (16.0 * scale).round() as i32;

        let x = (work.position.x + work.size.width as i32 - hud_w - margin).max(work.position.x);
        #[cfg(target_os = "windows")]
        let y = (work.position.y + work.size.height as i32 - hud_h - margin).max(work.position.y);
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST,
    };
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: hwnd is a valid Win32 window handle owned by this Tauri WebviewWindow.
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
            let next_style =
                ex_style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) as isize;
            SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, next_style);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn configure_tripwire_non_activating(_window: &WebviewWindow) {}

/// One pinned app's row in the tray, worked out like the Mac's `PinnedAppCloud`
/// (`RegentsCloak/Menu.swift:34`). Its cloud route is the Mac door's `configuredCloudRoute`
/// (`CloakDoor/Door.swift:578`, `:1417`): the first cloud provider the security profile
/// allows of the app's own route or the default, its allowed alternatives, and, while Smart
/// Private Cloud failover is on and that route is a cloud provider, the door's failover order.
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum PinnedAppCloud {
    /// No allowed cloud route yet: the cloud providers the security profile allows.
    ChooseProvider { providers: Vec<cloak_core::DoorRoute> },
    /// The switch, ticked while the app's requests go to the cloud.
    Switch {
        enabled: bool,
        can_switch: bool,
        detail: String,
    },
}

/// `smart_plan` is the door's Smart Private Cloud order for the picked preset, every provider
/// taken as ready, as the Mac's `autoFailoverRoutes` asks for it (`RegentsCloakApp.swift:779`).
fn pinned_app_cloud(
    policy: &ConnectedAppPolicy,
    cfg: &CloakConfig,
    smart_plan: &[cloak_core::DoorRoute],
) -> PinnedAppCloud {
    let profile = cfg.security_profile();
    let primary = policy.route.unwrap_or(cfg.default_route);
    if cfg.door_paused || policy.is_paused {
        return PinnedAppCloud::Switch {
            enabled: false,
            can_switch: false,
            detail: "Paused".to_string(),
        };
    }
    if !profile.allows_any_cloud() {
        return PinnedAppCloud::Switch {
            enabled: false,
            can_switch: false,
            detail: "Cloud blocked in Settings".to_string(),
        };
    }

    let failover = if cfg.smart_auto_failover && primary.is_cloud() {
        smart_plan
    } else {
        &[]
    };
    let mut candidates = vec![primary];
    for &route in policy.allowed_alternatives.iter().chain(failover) {
        if !candidates.contains(&route) {
            candidates.push(route);
        }
    }
    let resolved_cloud = candidates
        .into_iter()
        .find(|r| r.is_cloud() && profile.allows_route(*r));

    if let Some(resolved) = resolved_cloud {
        if policy.local_only {
            PinnedAppCloud::Switch {
                enabled: false,
                can_switch: true,
                detail: "On this PC only".to_string(),
            }
        } else if resolved == primary {
            PinnedAppCloud::Switch {
                enabled: true,
                can_switch: true,
                detail: resolved.provider_name().to_string(),
            }
        } else {
            PinnedAppCloud::Switch {
                enabled: true,
                can_switch: true,
                detail: format!("{} instead", resolved.provider_name()),
            }
        }
    } else {
        // No route the profile allows: the Mac asks for a provider (`needsProvider`).
        PinnedAppCloud::ChooseProvider {
            providers: cloak_core::DoorRoute::ALL
                .into_iter()
                .filter(|r| r.is_cloud() && profile.allows_route(*r))
                .collect(),
        }
    }
}

/// Everything the tray menu shows that can change.
#[derive(PartialEq)]
struct TrayContents {
    pinned: Vec<PinnedApp>,
    status: String,
    door_paused: bool,
    /// The security profile allows a cloud provider, so Funds and Tor show.
    allows_cloud: bool,
    /// Tor is starting or running, so the menu offers Stop Tor.
    tor_on: bool,
    quick_bar_shortcut: Option<String>,
    /// The daily check found an update, so Check for Updates… reads Update Available….
    update_available: bool,
}

#[derive(PartialEq, serde::Serialize)]
struct PinnedApp {
    id: Uuid,
    name: String,
    cloud: PinnedAppCloud,
}

/// The contents of the tray menu as it was last set.
struct TrayShown(Mutex<TrayContents>);

/// The apps pinned to the tray, as the tray menu and the tray panel show them.
fn pinned_apps(runtime: &CloakRuntime) -> Vec<PinnedApp> {
    let cfg = runtime.door_state.config();
    let smart_plan = runtime
        .door_state
        .smart_private_plan(cfg.smart_private_preset, |_| true);
    runtime
        .door_state
        .list_apps()
        .into_iter()
        .filter(|app| app.policy.pinned_to_menu_bar)
        .map(|app| PinnedApp {
            cloud: pinned_app_cloud(&app.policy, &cfg, &smart_plan),
            id: app.id,
            name: app.name,
        })
        .collect()
}

fn tray_contents(runtime: &CloakRuntime, snapshot: &AppStateSnapshot) -> TrayContents {
    let cfg = runtime.door_state.config();
    TrayContents {
        pinned: pinned_apps(runtime),
        status: format!(
            "Firewall: {} · {}",
            snapshot.firewall_level.title(),
            snapshot.security_profile.short_title()
        ),
        door_paused: snapshot.door_paused,
        quick_bar_shortcut: snapshot.quick_bar_shortcut.clone(),
        update_available: snapshot.update_available.is_some(),
        allows_cloud: cfg.security_profile().allows_any_cloud(),
        tor_on: matches!(
            runtime.tor_manager.status().state,
            cloak_core::TorState::Starting | cloak_core::TorState::Bootstrapped
        ),
    }
}

/// The tray menu, in the order of the Mac's menu bar menu (`Menu.swift:333`), with the
/// Quick Bar beside Open Chat.
fn tray_menu<M: Manager<tauri::Wry>>(
    manager: &M,
    contents: &TrayContents,
) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, title: &str| MenuItem::with_id(manager, id, title, true, None::<&str>);
    let separator = || PredefinedMenuItem::separator(manager);
    let menu = Menu::new(manager)?;
    menu.append_items(&[
        &MenuItem::with_id(manager, "status", &contents.status, false, None::<&str>)?,
        &separator()?,
    ])?;
    if !contents.pinned.is_empty() {
        menu.append(&MenuItem::new(
            manager,
            "Private cloud through Cloak",
            false,
            None::<&str>,
        )?)?;
        for app in &contents.pinned {
            match &app.cloud {
                PinnedAppCloud::ChooseProvider { providers: routes } => {
                    let providers =
                        Submenu::new(manager, format!("{} · Choose provider…", app.name), true)?;
                    for route in routes {
                        providers.append(&MenuItem::with_id(
                            manager,
                            format!("app-provider:{}:{}", app.id, route.as_str()),
                            route.provider_name(),
                            true,
                            None::<&str>,
                        )?)?;
                    }
                    menu.append(&providers)?;
                }
                PinnedAppCloud::Switch {
                    enabled,
                    can_switch,
                    detail,
                } => menu.append(&CheckMenuItem::with_id(
                    manager,
                    format!("app-cloud:{}", app.id),
                    format!("{} · {detail}", app.name),
                    *can_switch,
                    *enabled,
                    None::<&str>,
                )?)?,
            }
        }
        menu.append(&separator()?)?;
    }
    let pause = if contents.door_paused {
        "Resume Connected Apps"
    } else {
        "Pause Connected Apps"
    };
    let quick_bar = match &contents.quick_bar_shortcut {
        Some(keys) => format!("Quick Bar ({keys})"),
        None => "Quick Bar".to_string(),
    };
    #[cfg(target_os = "linux")]
    menu.append(&item("panel", "Show Cloak Panel")?)?;
    menu.append_items(&[
        &item("chat", "Open Chat")?,
        &item("quickbar", &quick_bar)?,
        &item("apps", "Connected Apps")?,
        &item("toggle_pause", pause)?,
    ])?;
    if contents.allows_cloud {
        menu.append(&item("funds", "Funds")?)?;
    }
    menu.append(&item("settings", "Models & Settings…")?)?;
    if contents.allows_cloud {
        let tor = if contents.tor_on {
            item("stop_tor", "Stop Tor")?
        } else {
            item("start_tor", "Start Tor")?
        };
        menu.append_items(&[&separator()?, &tor])?;
    }
    let updates = if contents.update_available {
        "Update Available…"
    } else {
        "Check for Updates…"
    };
    menu.append_items(&[
        &separator()?,
        &item("improve_skill", "Improve a Skill")?,
        &item("tour", "Take a Tour…")?,
        &item("updates", updates)?,
        &item("quit", "Quit")?,
        &MenuItem::new(
            manager,
            manager.package_info().version.to_string(),
            false,
            None::<&str>,
        )?,
    ])?;
    Ok(menu)
}

/// Saves a pinned app's tray choice. When it cannot be saved Cloak opens, as the Mac opens
/// Connected Apps.
fn save_pinned_app_choice(app: &AppHandle, item_id: &str) {
    let Some(runtime) = app.try_state::<Arc<CloakRuntime>>() else {
        return;
    };
    let saved = if let Some(app_id) = item_id.strip_prefix("app-cloud:") {
        Uuid::parse_str(app_id)
            .map_err(|e| AppError::InvalidInput(e.to_string()))
            .and_then(|id| {
                runtime.update_app_policy(id, |policy| policy.local_only = !policy.local_only)
            })
    } else if let Some((app_id, route)) = item_id
        .strip_prefix("app-provider:")
        .and_then(|choice| choice.split_once(':'))
    {
        let route = cloak_core::DoorRoute::ALL
            .into_iter()
            .find(|r| r.as_str() == route);
        match (Uuid::parse_str(app_id), route) {
            (Ok(id), Some(route)) => runtime.update_app_policy(id, |policy| {
                policy.route = Some(route);
                policy.local_only = false;
            }),
            _ => Err(AppError::InvalidInput(item_id.to_string())),
        }
    } else {
        return;
    };
    if saved.is_err() {
        show_main_window(app);
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(app, &snapshot);
}

/// The tray panel's "Private cloud through Cloak" rows (`MenuPanel.swift:809`).
#[tauri::command]
async fn get_pinned_apps(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<PinnedApp>, AppError> {
    Ok(pinned_apps(&runtime))
}

/// A pinned app's private cloud switch in the tray panel; a provider picked under
/// "Choose provider…" also becomes the app's route (`MenuPanel.swift:832`, `:843`).
#[tauri::command]
async fn set_pinned_app_cloud(
    app_id: String,
    cloud: bool,
    provider: Option<DoorRoute>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let uuid = Uuid::parse_str(app_id.trim())
        .map_err(|_| AppError::InvalidInput(APP_GONE.to_string()))?;
    runtime.update_app_policy(uuid, |policy| {
        policy.local_only = !cloud;
        if let Some(route) = provider {
            policy.route = Some(route.into());
        }
    })?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(())
}

fn setup_tray(
    app: &tauri::App,
    runtime: &CloakRuntime,
    initial: &AppStateSnapshot,
) -> tauri::Result<()> {
    let contents = tray_contents(runtime, initial);
    let menu = tray_menu(app, &contents)?;
    app.manage(TrayShown(Mutex::new(contents)));
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Regents Cloak")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            #[cfg(target_os = "linux")]
            "panel" => toggle_tray_panel_centered(app),
            "chat" => open_screen(app, "chat"),
            "apps" => open_screen(app, "apps"),
            "funds" => open_screen(app, "cloud"),
            "settings" => open_screen(app, "general"),
            "tour" => open_screen(app, "tour"),
            "updates" => open_screen(app, "updates"),
            id @ ("start_tor" | "stop_tor") => {
                let (app, start) = (app.clone(), id == "start_tor");
                tauri::async_runtime::spawn(async move {
                    if let Some(control) = app.try_state::<Arc<Control>>()
                        && control.press(Part::Tor, start).await.is_err()
                    {
                        // Private Cloud shows why Tor did not start.
                        open_screen(&app, "cloud");
                    }
                });
            }
            "quickbar" => {
                let _ = toggle_quickbar_window(app);
            }
            "toggle_pause" => {
                if let Some(runtime) = app.try_state::<Arc<CloakRuntime>>() {
                    let updated_cfg = runtime.door_state.update_config(|cfg| {
                        cfg.door_paused = !cfg.door_paused;
                    });
                    let _ = runtime.save_config_and_sync(&updated_cfg);
                    let snap = runtime.snapshot();
                    sync_tray_and_emit(app, &snap);
                }
            }
            "improve_skill" => {
                let _ = app.opener().open_url(SKILL_PILOT_URL, None::<&str>);
            }
            "quit" => {
                if let Some(wallet) =
                    app.try_state::<Arc<shielded_wallet::ShieldedWalletManager>>()
                {
                    wallet.stop_session_blocking();
                }
                if let Some(runtime) = app.try_state::<Arc<CloakRuntime>>() {
                    runtime.shutdown_subprocesses();
                }
                app.exit(0);
            }
            other => save_pinned_app_choice(app, other),
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = event
            {
                toggle_tray_panel(tray.app_handle(), position);
            }
        });

    #[cfg(target_os = "linux")]
    {
        let tray_dir = runtime.data_dir.join("tray-icons");
        if storage::make_owner_only_dir(&tray_dir).is_ok() {
            builder = builder.temp_dir_path(tray_dir);
        }
    }

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let runtime = Arc::new(CloakRuntime::open_default());
    runtime.reword_at_the_door();
    let clipboard_guard = Arc::new(clipboard_guard::ClipboardGuardState::default());
    let shielded_wallet = Arc::new(shielded_wallet::ShieldedWalletManager::new(
        runtime.data_dir.clone(),
    ));

    tauri::Builder::default()
        // A second launch brings this copy forward (or toggles Quick Bar when passed `--quickbar`).
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|arg| arg == "--quickbar") {
                let _ = toggle_quickbar_window(app);
            } else {
                show_main_window(app);
            }
        }))
        .manage(runtime.clone())
        .manage(clipboard_guard.clone())
        .manage(shielded_wallet.clone())
        .manage(websites::ActiveImport::default())
        .manage(offline_data::OfflineData::default())
        .manage(TrayPanelHidden::default())
        .manage(WindowHibernator::default())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                // The Quick Bar's shortcut is the only one Cloak registers.
                .with_handler(|app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        let _ = toggle_quickbar_window(app);
                    }
                })
                .build(),
        )
        // Closing any Cloak window hides it instead of destroying the webview; Cloak keeps
        // running in the tray until Quit, so Quick Bar / Tripwire / Tray Panel keep working.
        // Closing main also tears down any live Shielded Wallet engine and clears owned clipboard secrets.
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. }
                if matches!(
                    window.label(),
                    "main" | "quickbar" | "tripwire" | "traypanel" | "permission"
                ) =>
            {
                if window.label() == "main"
                    && let Some(wallet) = window
                        .app_handle()
                        .try_state::<Arc<shielded_wallet::ShieldedWalletManager>>()
                {
                    wallet.stop_session_blocking();
                }
                api.prevent_close();
                let _ = window.hide();
                let label: &'static str = match window.label() {
                    "main" => "main",
                    "quickbar" => "quickbar",
                    "tripwire" => "tripwire",
                    "traypanel" => "traypanel",
                    _ => "permission",
                };
                if label == "quickbar" {
                    let _ = window.app_handle().emit_to("quickbar", EVENT_QUICKBAR_HIDDEN, ());
                }
                schedule_window_hibernation(window.app_handle(), label);
            }
            // The tray panel hides once another window takes the keyboard, as the Mac's does.
            WindowEvent::Focused(false) if window.label() == "traypanel" => {
                let _ = window.hide();
                if let Ok(mut hid) = window.state::<TrayPanelHidden>().0.lock() {
                    *hid = Some(Instant::now());
                }
                schedule_window_hibernation(window.app_handle(), "traypanel");
            }
            _ => {}
        })
        .setup(move |app| {
            shielded_wallet.attach_clipboard(app.handle().clone());
            // Started by Windows at sign-in with `--background`, Cloak stays in the tray with
            // ZERO WebView processes allocated until the user opens a window (~35–55 MB RAM).
            if !std::env::args().any(|arg| arg == login_item::BACKGROUND_FLAG) {
                let _ = show_main_window(app.handle());
            }
            // Background auxiliary memory reaper: unloads idle Supertonic TTS (~240 MB) and
            // NewmeanPII (~60 MB) after 60s without blocking any active inference call.
            let mem_runtime = Arc::clone(&runtime);
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(30));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let _ = mem_runtime
                        .supertonic_voice
                        .unload_if_idle(cloak_core::DEFAULT_AUXILIARY_IDLE_TIMEOUT);
                    let _ = mem_runtime
                        .neural_pii
                        .unload_if_idle(cloak_core::DEFAULT_AUXILIARY_IDLE_TIMEOUT);
                }
            });
            runtime.parity.attach_app_handle(app.handle().clone());
            runtime.phone_companion.attach_app_handle(app.handle().clone());
            if runtime.phone_companion.has_persisted_pairing() {
                let resume_rt = Arc::clone(&runtime);
                tauri::async_runtime::spawn(async move {
                    let _ = resume_rt.phone_companion.status(&resume_rt, true).await;
                });
            }

            let initial_snapshot = runtime.snapshot();
            if let Err(err) = setup_tray(app, &runtime, &initial_snapshot) {
                #[cfg(target_os = "linux")]
                session_log::note("tray", format!("system tray unavailable: {err}"));
                #[cfg(not(target_os = "linux"))]
                return Err(err.into());
            }

            if let Some(text) = runtime.door_state.config().quick_bar_shortcut {
                let taken = text
                    .parse::<Shortcut>()
                    .is_ok_and(|keys| app.global_shortcut().register(keys).is_ok());
                if !taken && let Ok(mut refusal) = runtime.quick_bar_refusal.lock() {
                    *refusal = Some(shortcut_refusal_message(&text, None, false));
                }
            }

            #[cfg(unix)]
            spawn_quickbar_unix_listener(app.handle().clone());

            // Looks for an update at launch and once a day after, while Check automatically is on.
            let daily_runtime = Arc::clone(&runtime);
            let daily_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut daily = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
                daily.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    daily.tick().await;
                    if daily_runtime.door_state.config().check_updates_automatically {
                        look_for_update(daily_app.clone()).await;
                    }
                }
            });
            // Remind before the zkAPI deposit expires, and withdraw it when opted in (plan row 130).
            expiry_care::spawn_expiry_guard(Arc::clone(&runtime));
            // Start the opt-in local Clipboard Secret Guard poller (inactive unless enabled).
            clipboard_guard::spawn_clipboard_secret_guard(
                app.handle().clone(),
                Arc::clone(&runtime),
                Arc::clone(&clipboard_guard),
            );
            // Start cover traffic on the PC (runs only while Tor is up and its switch is on).
            cover_traffic::spawn_cover_traffic(app.handle().clone(), Arc::clone(&runtime));
            // Answer `cloak` on the command line (plan row 120), and keep the door for
            // connected apps open, moved or closed as Cloak's phase and settings say.
            control::start(app.handle(), Arc::clone(&runtime));

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            chat_history::read_chats,
            chat_history::create_chat,
            chat_history::delete_chat,
            chat_history::set_chat_saving,
            chat_history::save_chat_message,
            websites::start_website_import,
            websites::control_website_import,
            websites::list_websites,
            websites::save_website,
            websites::read_website,
            websites::remove_website,
            get_app_state,
            set_security_profile,
            apply_firewall_preset,
            update_firewall_rule,
            update_spend_policy,
            set_door_paused,
            set_local_voice_auto_speak,
            set_response_effort,
            set_door_port,
            open_door_again,
            clear_spend_receipts,
            reveal_ledger_backup,
            reset_spend_ledger,
            get_cloud_spend_summary,
            export_cloud_spend_report,
            set_door_model,
            set_venice_all_tiers,
            set_venice_pays,
            set_proof_freshness,
            restore_defaults,
            mark_welcomed,
            mark_coding_agent_quickstart_completed,
            set_chat_model,
            set_default_route,
            detect_coding_tools,
            wire_coding_tool,
            unwire_coding_tool,
            test_door_connection,
            list_connected_apps,
            create_connected_app,
            remove_connected_app,
            set_app_pinned,
            set_app_paused,
            set_app_rules,
            list_recent_activity,
            scrub_preview,
            send_chat_turn,
            review_chat_turn,
            stop_chat_turn,
            get_neural_pii_status,
            download_neural_pii_model,
            remove_neural_pii_model,
            trust_proofs::export_chat_receipt,
            discover_local_servers,
            set_local_server,
            workspace_voice::list_voice_notes,
            workspace_voice::save_voice_transcript,
            workspace_voice::summarize_voice_note,
            workspace_voice::transcribe_voice_wav,
            workspace_voice::delete_voice_note,
            upsert_project_profile,
            delete_project_profile,
            set_active_project_profile,
            near_traces::list_near_traces,
            near_traces::export_near_trace,
            near_traces::remove_near_trace,
            near_traces::set_near_share_traces,
            near_traces::open_near_traces_folder,
            clipboard_guard::scrub_clipboard_secrets,
            clipboard_guard::clear_clipboard,
            clipboard_guard::copy_private_key,
            cover_traffic::get_cover_log,
            cover_traffic::clear_cover_log,
            session_log::read_session_log,
            login_item::get_launch_at_login,
            login_item::set_launch_at_login,
            offline_data::get_offline_data,
            offline_data::set_offline_data_level,
            offline_data::download_offline_data,
            offline_data::cancel_offline_data,
            offline_data::remove_offline_data,
            offline_data::open_offline_data_folder,
            local_memory::read_local_memory,
            local_memory::save_local_memory,
            local_memory::import_hermes_memory,
            local_memory::open_local_memory_folder,
            local_memory::set_local_context_settings,
            diagnostics::check_latest_crash,
            diagnostics::generate_diagnostic_report,
            diagnostics::read_license_notices,
            funds::accept_wallet_terms,
            funds::reveal_wallet_private_key,
            funds::get_zkapi_wallet_status,
            funds::quote_zkapi_deposit,
            funds::estimate_zkapi_withdrawal_fee,
            funds::quote_zkapi_withdrawal,
            funds::quote_zkapi_send_eth,
            funds::approve_zkapi_quote,
            expiry_care::set_auto_withdraw_before_expiry,
            funds::get_venice_credit_balance,
            funds::get_venice_onchain_holdings,
            funds::top_up_venice_credit,
            funds::clear_venice_uncertain_top_up,
            funds::close_boundless_channel,
            funds::withdraw_boundless_channel,
            funds::send_arc_usdc,
            funds::circle_gateway_deposit,
            funds::circle_gateway_estimate,
            funds::circle_gateway_transfer,
            funds::circle_gateway_status,
            funds::list_arc_bridges,
            funds::circle_cctp_burn,
            funds::check_cctp_burn,
            funds::circle_cctp_mint,
            funds::clear_cctp_burn,
            shielded_wallet::shielded_wallet_dev_status,
            shielded_wallet::shielded_wallet_set_dev_enabled,
            shielded_wallet::shielded_wallet_status,
            shielded_wallet::shielded_wallet_set_network,
            shielded_wallet::shielded_wallet_new_phrase,
            shielded_wallet::shielded_wallet_create,
            shielded_wallet::shielded_wallet_import,
            shielded_wallet::shielded_wallet_open,
            shielded_wallet::shielded_wallet_close,
            shielded_wallet::shielded_wallet_sync,
            shielded_wallet::shielded_wallet_quote,
            shielded_wallet::shielded_wallet_send,
            shielded_wallet::shielded_wallet_faucet,
            shielded_wallet::shielded_wallet_reveal_phrase,
            shielded_wallet::shielded_wallet_forget,
            shielded_wallet::shielded_wallet_pool_stats,
            shielded_wallet::shielded_wallet_notes_and_utxos,
            shielded_wallet::shielded_wallet_activity_history,
            shielded_wallet::shielded_wallet_copy_secret,
            shielded_wallet::shielded_wallet_clear_clipboard,
            shielded_wallet::shielded_wallet_export_activity,
            shielded_wallet::shielded_wallet_supported_chains,
            shielded_wallet::shielded_wallet_private_swap_quote,
            shielded_wallet::shielded_wallet_private_swap_execute,
            shielded_wallet::shielded_wallet_fund_ai_quote,
            shielded_wallet::shielded_wallet_fund_ai_execute,
            shielded_wallet::shielded_wallet_hardware_devices,
            shielded_wallet::shielded_wallet_hardware_derive,
            shielded_wallet::shielded_wallet_ephemeral_vaults,
            shielded_wallet::shielded_wallet_sweep_ephemeral,
            shielded_wallet::shielded_wallet_privacy_audit,
            shielded_wallet::shielded_wallet_lean_pcs_prove_whir,
            workspace_translation::translate_workspace_text,
            workspace_media::choose_windows_media_pack,
            workspace_media::search_windows_media,
            workspace_media::open_windows_media,
            read_aloud::synthesize_speech,
            read_aloud::get_offline_voice_status,
            read_aloud::download_offline_voice,
            read_aloud::pause_offline_voice_download,
            read_aloud::cancel_offline_voice_download,
            read_aloud::remove_offline_voice,
            set_local_use_downloaded_voice,
            attachments::read_chat_attachment,
            recipes::recipe_list,
            recipes::recipe_save,
            recipes::recipe_review,
            recipes::recipe_send,
            agent_tasks::start_agent_task,
            agent_tasks::stop_agent_task,
            agent_tasks::ran_agent_chats,
            library_agent::library_ask_local,
            library::library_search,
            library::library_renewal,
            library::library_open_passage,
            library::library_export,
            library::library_restore,
            list_rag_folders,
            add_rag_folder,
            remove_rag_folder,
            reindex_rag_folder,
            search_rag,
            get_provider_credentials_status,
            set_near_api_key,
            verify_near_tee,
            set_venice_api_key,
            test_venice_connection,
            list_provider_models,
            list_vault_wallets,
            create_local_wallet,
            export_cloakvault,
            inspect_cloakvault,
            import_cloakvault,
            get_wallet_balances,
            quote_chain_bridge,
            execute_chain_bridge,
            list_bridge_transfers,
            refresh_bridge_transfer_status,
            list_gguf_catalog,
            download_gguf_model,
            pause_gguf_download,
            cancel_gguf_download,
            set_free_memory,
            set_quick_bar_shortcut,
            // Linux quickbar & runtime commands registered in login_item above.
            set_check_updates_automatically,
            set_unfiltered_local,
            download_unfiltered_adapter,
            get_rag_index_size,
            clear_rag_index,
            delete_gguf_model,
            started_commands,
            get_managed_llama_status,
            start_managed_llama,
            stop_managed_llama,
            get_phase3_runtime_status,
            start_tor_daemon,
            stop_tor_daemon,
            start_zkapi_vm,
            stop_zkapi_vm,
            toggle_quick_bar,
            open_chat_with_draft,
            get_pinned_apps,
            set_pinned_app_cloud,
            open_main_window,
            open_new_chat,
            preview_tripwire_hud,
            resolve_tripwire_decision,
            prepare_for_update,
            trust_proofs::get_trust_proofs_snapshot,
            trust_proofs::export_trust_receipt_bundle,
            trust_proofs::verify_trust_receipt_file,
            trust_proofs::send_expiry_test_alert,
            smart_private_suggestions,
            set_smart_private_preset,
            memory::read_memory,
            show_gguf_model,
            rewording::get_rewording_model,
            rewording::download_rewording_model,
            rewording::reword_texts,
            rewording::cancel_reword,
            parity_070::set_surplus_api_key,
            parity_070::update_surplus_settings,
            parity_070::list_surplus_models,
            parity_070::list_surplus_providers,
            parity_070::surplus_permit2_status,
            parity_070::surplus_permit2_approve,
            parity_070::probe_surplus_route,
            parity_070::clear_surplus_uncertain_payment,
            parity_070::get_venice_account_status,
            parity_070::estimate_cloud_turn_cost,
            parity_070::get_cloud_spend_analytics,
            parity_070::export_cloud_activity,
            parity_070::get_tray_credit_glance,
            parity_070::list_private_inbox,
            parity_070::add_private_inbox_item,
            parity_070::add_private_inbox_file,
            parity_070::set_private_inbox_status,
            parity_070::promote_inbox_item,
            parity_070::delete_private_inbox_item,
            parity_070::get_ai_profile,
            parity_070::add_ai_profile_entry,
            parity_070::approve_ai_profile_entry,
            parity_070::update_ai_profile_entry,
            parity_070::delete_ai_profile_entry,
            parity_070::toggle_ai_profile_category,
            parity_070::import_ai_profile_file,
            parity_070::export_ai_profile,
            parity_070::list_knowledge_snapshots,
            parity_070::capture_knowledge_snapshot,
            parity_070::rollback_knowledge_snapshot,
            parity_070::run_secret_firewall_demo,
            parity_070::list_unified_activity,
            parity_070::list_permission_grants,
            parity_070::list_permission_audit,
            parity_070::grant_context_permission,
            parity_070::revoke_context_permission,
            parity_070::get_active_permission_prompt,
            parity_070::respond_permission_prompt,
            parity_070::preview_permission_hud,
            parity_070::export_intelligence_backup_v2,
            parity_070::restore_intelligence_backup_v2,
            regents_account::get_regents_account_state,
            regents_account::start_regents_device_link,
            regents_account::poll_regents_device_link,
            regents_account::cancel_regents_device_link,
            regents_account::open_regents_device_link_browser,
            regents_account::refresh_regents_account,
            regents_account::disconnect_regents_account,
            phone_companion::get_phone_companion_status,
            phone_companion::create_phone_pairing_invite,
            phone_companion::approve_phone_pairing,
            phone_companion::revoke_phone_pairing,
            phone_companion::stage_phone_guardian_vault,
            phone_companion::clear_phone_guardian_vault,
            phone_companion::cancel_phone_approval,
            phone_companion::ack_phone_transfer,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Regents Cloak")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(imports) = app.try_state::<websites::ActiveImport>() {
                    imports.cancel_all();
                }
                if let Some(rt) = app.try_state::<Arc<CloakRuntime>>() {
                    rt.shutdown_subprocesses();
                }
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

    fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ChatRole, FirewallSettingsSnapshot};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn send_raw_http(port: u16, raw_request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect 127.0.0.1");
        stream
            .write_all(raw_request.as_bytes())
            .await
            .expect("write HTTP request");
        stream.flush().await.expect("flush HTTP request");
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(err)
                    if !buf.is_empty()
                        && matches!(
                            err.kind(),
                            std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted
                        ) =>
                {
                    break;
                }
                Err(err) => panic!("read response: {err}"),
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        (status, text)
    }

    #[test]
    fn firewall_presets_enforce_fail_closed_monotonicity() {
        let fresh = FirewallSettingsSnapshot::fresh_defaults();
        assert_eq!(FirewallLevel::detect(&fresh), FirewallLevel::Standard);

        let paranoid = FirewallLevel::applying(FirewallPreset::Paranoid, &fresh);
        assert_eq!(paranoid.security_profile, SecurityProfile::AnonCloud);
        assert_eq!(FirewallLevel::detect(&paranoid), FirewallLevel::Paranoid);

        let mut local = FirewallSettingsSnapshot::fresh_defaults();
        local.security_profile = SecurityProfile::LocalOnly;
        for preset in [
            FirewallPreset::Standard,
            FirewallPreset::Strict,
            FirewallPreset::Paranoid,
        ] {
            let applied = FirewallLevel::applying(preset, &local);
            assert_eq!(applied.security_profile, SecurityProfile::LocalOnly);
        }

        let standard_from_anon = FirewallLevel::applying(FirewallPreset::Standard, &paranoid);
        assert_eq!(
            standard_from_anon.security_profile,
            SecurityProfile::AnonCloud
        );
        assert_eq!(
            FirewallLevel::detect(&standard_from_anon),
            FirewallLevel::Standard
        );
    }

    #[test]
    fn scrub_preview_delegates_to_cloak_core_including_zero_width_and_windows_paths() {
        let openai = "sk-proj-abc1234567890123456789012";
        let smuggled_aws = "AKIA\u{200B}IOSFODNN7EXAMPLE";
        let sample = format!(
            "Deploy {openai} and {smuggled_aws} for dev@acme.example at C:\\Users\\dev\\repo with CedarRelay"
        );
        let res = scrub_with_cloak_core(&sample, true, "CedarRelay");
        assert!(res.secret_count >= 2);
        assert!(!res.scrubbed.contains(openai));
        assert!(!res.scrubbed.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(res.scrubbed.contains("[EMAIL_1]"));
        assert!(res.scrubbed.contains("[PATH_1]"));
        assert!(res.scrubbed.contains("[ENTITY_1]"));
        assert_eq!(res.entity_count, 3);
    }

    #[test]
    fn runtime_persists_config_and_apps_without_plaintext_keys() {
        let tmp = TempDirGuard::new("persist");
        let data_dir = tmp.path().join("data");
        let home_dir = tmp.path().join("home");

        let created_key = {
            let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
            let updated = rt.door_state.update_config(|cfg| {
                cfg.set_security_profile(cloak_core::SecurityProfile::LocalOnly);
                cfg.apply_firewall_preset(cloak_core::FirewallPreset::Strict);
            });
            rt.save_config_and_sync(&updated).expect("save config");
            let created = rt
                .create_connected_app_internal("Cursor Desktop".to_string())
                .expect("create app");
            assert!(created.one_time_api_key.starts_with("cloak-"));
            created.one_time_api_key
        };

        let apps_raw = fs::read_to_string(data_dir.join("connected-apps.json"))
            .expect("connected-apps.json written");
        assert!(!apps_raw.contains(&created_key));

        let reloaded = CloakRuntime::open_in_dir(data_dir, home_dir);
        let snap = reloaded.snapshot();
        assert_eq!(snap.security_profile, SecurityProfile::LocalOnly);
        assert_eq!(snap.firewall_level, FirewallLevel::Strict);
        let apps = reloaded.list_connected_apps_dto();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Cursor Desktop");
        assert!(apps[0].key_prefix.starts_with("cloak-•••"));
    }

    #[test]
    fn runtime_wires_and_unwires_claude_code_reversibly() {
        let tmp = TempDirGuard::new("wire");
        let data_dir = tmp.path().join("data");
        let home_dir = tmp.path().join("home");
        fs::create_dir_all(home_dir.join(".claude")).unwrap();

        let settings_path = home_dir.join(".claude").join("settings.json");
        fs::write(&settings_path, r#"{"theme":"dark"}"#).unwrap();

        let rt = CloakRuntime::open_in_dir(data_dir, home_dir);
        let outcome = rt
            .wire_coding_tool_internal("claude-code")
            .expect("wire claude-code");
        assert_eq!(outcome.tool_id, "claude-code");
        assert_eq!(outcome.mode, "nativeConfig");
        assert_eq!(rt.list_connected_apps_dto().len(), 1);

        let wired_json: Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(wired_json["theme"], "dark");
        assert_eq!(
            wired_json["env"]["ANTHROPIC_BASE_URL"],
            "http://127.0.0.1:8742"
        );
        assert_eq!(
            wired_json["env"]["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"],
            "1"
        );
        assert!(
            wired_json["env"]["ANTHROPIC_API_KEY"]
                .as_str()
                .unwrap()
                .starts_with("cloak-")
        );

        let removed = rt
            .unwire_coding_tool_internal("claude-code")
            .expect("unwire claude-code");
        assert!(removed);
        assert!(rt.list_connected_apps_dto().is_empty());

        let restored_json: Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(restored_json["theme"], "dark");
        assert!(restored_json["env"]["ANTHROPIC_BASE_URL"].is_null());
    }

    #[test]
    fn restore_defaults_keeps_spending_limits() {
        let tmp = TempDirGuard::new("restore");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let chosen = rt.door_state.update_config(|cfg| {
            cfg.apply_spend_policy_patch(CoreSpendPatch {
                enabled: Some(false),
                daily_limit_micro_usd: Some(1_000_000),
                per_call_limit_micro_usd: Some(10_000),
                ..CoreSpendPatch::default()
            });
            cfg.door_paused = true;
            cfg.private_words = "Acme".to_string();
            cfg.wallet_terms_version = 1;
            cfg.wallet_terms_accepted_at = Some("2026-12-05T00:00:00Z".to_string());
            cfg.completed_coding_agent_quickstart = true;
        });

        rt.restore_settings().expect("restore settings");

        let restored = rt.door_state.config();
        assert_eq!(restored.spend_policy, chosen.spend_policy);
        assert_eq!(restored.wallet_terms_version, chosen.wallet_terms_version);
        assert_eq!(restored.wallet_terms_accepted_at, chosen.wallet_terms_accepted_at);
        assert!(restored.completed_coding_agent_quickstart);
        assert!(!restored.firewall_snapshot.spend_guard_enabled);
        assert!(!restored.door_paused);
        assert!(restored.private_words.is_empty());
        assert_eq!(CloakConfig::load_or_default(&rt.config_path()), restored);
    }

    #[test]
    fn a_chat_keeps_its_tor_identity_until_it_changes_provider_or_is_forgotten() {
        let tmp = TempDirGuard::new("identity");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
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
        let tmp = TempDirGuard::new("door");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|free| free.local_addr())
            .expect("a free 127.0.0.1 port")
            .port();
        rt.door_state.update_config(|cfg| cfg.door_port = port);
        assert!(rt.turn_door(true).await);
        assert_eq!(rt.door(), DoorStateDto::Open { port });

        let check = verify_door_connection(port, None).await;
        assert!(check.ok);
        assert_eq!(check.status_code, 200);

        let unauth_req = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        let (status, _) = send_raw_http(port, &unauth_req).await;
        assert_eq!(status, 401);

        let created = rt
            .create_connected_app_internal("Test Agent".to_string())
            .expect("issue key");
        let leaked_secret = "sk-proj-9999888877776666555544443333";
        let payload = format!(
            r#"{{"model":"cloak-local","messages":[{{"role":"user","content":"use {leaked_secret}"}}]}}"#
        );
        let auth_req = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            created.one_time_api_key,
            payload.len(),
            payload
        );
        let (status, resp_body) = send_raw_http(port, &auth_req).await;
        assert_eq!(status, 400);
        assert!(!resp_body.contains(leaked_secret));

        let activity = rt.merged_recent_activity();
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].status, "blocked");
        assert!(!activity[0].redacted_wire_preview.contains(leaked_secret));

        rt.door_state.update_config(|cfg| cfg.door_paused = true);
        let (paused_status, _) = send_raw_http(port, &auth_req).await;
        assert_eq!(paused_status, 503);

        assert!(rt.turn_door(false).await);
        assert_eq!(rt.door(), DoorStateDto::Closed);
    }

    #[test]
    fn resetting_a_quarantined_ledger_keeps_the_backup_and_starts_empty() {
        let tmp = TempDirGuard::new("ledger-reset");
        let data_dir = tmp.path().join("data");
        let home_dir = tmp.path().join("home");
        fs::create_dir_all(&data_dir).unwrap();
        let unreadable = br#"{"receipts":[{"id":"half a ledger"#;
        fs::write(data_dir.join("spend-ledger.json"), unreadable).unwrap();

        let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
        let quarantined = rt.snapshot().spend_snapshot;
        assert!(quarantined.corrupt_ledger_reason.is_some());
        let backup = rt
            .door_state
            .quarantined_spend_ledger()
            .expect("the unreadable ledger is kept");
        assert_eq!(
            quarantined.quarantined_file.as_deref(),
            backup.file_name().and_then(|name| name.to_str())
        );
        // Clearing receipts neither lifts the quarantine nor touches the backup.
        rt.door_state.clear_spend_receipts();
        assert!(rt.snapshot().spend_snapshot.corrupt_ledger_reason.is_some());

        rt.door_state.recover_corrupt_spend_ledger(0);

        assert_eq!(fs::read(&backup).unwrap(), unreadable);
        assert_eq!(rt.door_state.quarantined_spend_ledger(), None);
        let reset = rt.snapshot().spend_snapshot;
        assert_eq!(reset.corrupt_ledger_reason, None);
        assert_eq!(reset.quarantined_file, None);
        assert!(reset.recent_receipts.is_empty());
        assert_eq!(
            (
                reset.spent_today_micro_usd,
                reset.reserved_micro_usd,
                reset.spent_this_month_micro_usd,
                reset.reserved_this_month_micro_usd,
            ),
            (0, 0, 0, 0)
        );

        drop(rt);
        let reopened = CloakRuntime::open_in_dir(data_dir, home_dir);
        let spend = reopened.snapshot().spend_snapshot;
        assert_eq!(spend.corrupt_ledger_reason, None);
        assert!(spend.recent_receipts.is_empty());
        assert_eq!(spend.spent_today_micro_usd, 0);
        assert_eq!(fs::read(&backup).unwrap(), unreadable);
    }

    const LEAKED_SECRET: &str = "sk-proj-9999888877776666555544443333";

    fn cloud_turn_with_secret_in_history(allow_scrub_and_send: bool) -> ChatTurnRequest {
        ChatTurnRequest {
            turn_id: Uuid::new_v4(),
            chat_id: Uuid::new_v4().to_string(),
            route: DoorRoute::Near,
            model: "Qwen/Qwen3.8-27B".to_string(),
            prompt: "Which key did I mention earlier?".to_string(),
            wording: TurnWording::AsWritten,
            history: vec![
                ChatHistoryMessage {
                    role: ChatRole::User,
                    content: format!("Deploy the release with {LEAKED_SECRET}"),
                    reworded: None,
                    attachments: Vec::new(),
                },
                ChatHistoryMessage {
                    role: ChatRole::Assistant,
                    content: "The release is deployed.".to_string(),
                    reworded: None,
                    attachments: Vec::new(),
                },
            ],
            attachments: Vec::new(),
            allow_scrub_and_send,
            allow_degraded_neural: false,
            use_rag: false,
            continued: false,
            reviewed: None,
            pays: None,
        }
    }

    #[test]
    fn attached_files_never_reach_a_cloud_provider() {
        let file = ChatAttachment {
            name: "deploy.env".to_string(),
            text: format!("TOKEN={LEAKED_SECRET}"),
            truncated: false,
            kind: ChatAttachmentKind::Text,
            detail: None,
            image_data_base64: None,
            image_mime_type: None,
        };
        let image = ChatAttachment {
            name: "photo.png".to_string(),
            text: String::new(),
            truncated: false,
            kind: ChatAttachmentKind::Image,
            detail: Some("1×1".to_string()),
            image_data_base64: Some("iVBORw0KGgo=".to_string()),
            image_mime_type: Some("image/png".to_string()),
        };
        let mut attached_now = cloud_turn_with_secret_in_history(true);
        attached_now.history.clear();
        attached_now.attachments = vec![file.clone()];
        let mut attached_earlier = cloud_turn_with_secret_in_history(true);
        attached_earlier.history[1].attachments = vec![file];
        let mut attached_image = cloud_turn_with_secret_in_history(true);
        attached_image.history.clear();
        attached_image.attachments = vec![image.clone()];

        for request in [&attached_now, &attached_earlier, &attached_image] {
            assert!(!attachments_stay_local(request));
            let local = ChatTurnRequest {
                route: DoorRoute::Local,
                ..request.clone()
            };
            assert!(attachments_stay_local(&local));
        }
        assert!(attachments_stay_local(&cloud_turn_with_secret_in_history(true)));

        // Local multimodal encoding keeps image_url strictly on local turns.
        let local_msgs = local_chat_messages(None, None, &[], "What is this?", std::slice::from_ref(&image));
        assert_eq!(local_msgs.len(), 1);
        let parts = local_msgs[0]["content"].as_array().expect("multimodal array");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,iVBORw0KGgo=");

        // The secret scan reads attached text as well.
        let scan = scrub_with_cloak_core(
            &chat_scan_text(&attached_now.prompt, &attached_now.attachments, None, &[]),
            true,
            "",
        );
        assert!(scan.secret_count > 0);
    }

    #[tokio::test]
    async fn active_project_terms_mask_on_cloud_while_local_notes_and_memory_stay_local() {
        let tmp = TempDirGuard::new("project-cloud-isolation");
        let data_dir = tmp.path().join("data");
        let rt = Arc::new(CloakRuntime::open_in_dir(
            data_dir.clone(),
            tmp.path().join("home"),
        ));
        let mdir = local_memory::memories_dir(&data_dir);
        fs::create_dir_all(&mdir).unwrap();
        fs::write(mdir.join("USER.md"), "Private local user bio: SECRET_BIO_TOKEN").unwrap();
        fs::write(mdir.join("MEMORY.md"), "Private local memory: SECRET_MEM_TOKEN").unwrap();

        let project_id = Uuid::new_v4();
        let now = Utc::now();
        rt.door_state.update_config(|cfg| {
            cfg.local_use_memory = true;
            cfg.local_share_machine_info = true;
            cfg.project_profiles.push(cloak_core::ProjectProfile {
                id: project_id,
                name: "Apollo".to_string(),
                approved_folders: Vec::new(),
                private_terms: "OrionCodename".to_string(),
                route: cloak_core::ProjectRoutePreference::KeepCurrent,
                door_model_override: String::new(),
                local_notes: "Strictly local project note: SECRET_NOTE_TOKEN".to_string(),
                created_at: now,
                updated_at: now,
            });
            cfg.active_project_id = Some(project_id);
        });

        let cfg = rt.door_state.config();
        let request = ChatTurnRequest {
            prompt: "Summarize OrionCodename progress.".to_string(),
            history: Vec::new(),
            use_rag: false,
            ..cloud_turn_with_secret_in_history(false)
        };
        let turn = prepare_turn(&request, &cfg, &rt).await.expect("prepare");
        let CloudPrepareOutcome::Ready(cloud) =
            prepare_cloud_request(&request, &cfg, &turn, &rt.neural_pii).expect("cloud")
        else {
            panic!("expected ready cloud request");
        };
        let wire = String::from_utf8_lossy(&cloud.body);
        assert!(!wire.contains("OrionCodename"));
        assert!(!wire.contains("SECRET_NOTE_TOKEN"));
        assert!(!wire.contains("SECRET_BIO_TOKEN"));
        assert!(!wire.contains("SECRET_MEM_TOKEN"));

        // Local AI receives project notes + local memory.
        let local_ctx = local_memory::build_local_context_prefix(&data_dir, &cfg).expect("local ctx");
        assert!(local_ctx.contains("SECRET_NOTE_TOKEN"));
        assert!(local_ctx.contains("SECRET_BIO_TOKEN"));
        assert!(local_ctx.contains("SECRET_MEM_TOKEN"));
    }

    #[test]
    fn tray_pinned_app_cloud_resolves_fallback_and_asks_for_a_provider() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(cloak_core::SecurityProfile::AnonCloud);
        cfg.smart_auto_failover = false;

        let mut policy = ConnectedAppPolicy {
            route: Some(cloak_core::DoorRoute::Near),
            local_only: false,
            ..Default::default()
        };

        // Primary NEAR blocked under AnonCloud with no allowed fallback: choose a provider.
        assert!(matches!(
            pinned_app_cloud(&policy, &cfg, &[]),
            PinnedAppCloud::ChooseProvider { providers }
                if providers.contains(&cloak_core::DoorRoute::Zkapi)
                    && !providers.contains(&cloak_core::DoorRoute::Near)
        ));

        // Enabling zkAPI as allowed alternative resolves to "zkAPI instead".
        policy.allowed_alternatives = vec![cloak_core::DoorRoute::Zkapi];
        assert_eq!(
            pinned_app_cloud(&policy, &cfg, &[]),
            PinnedAppCloud::Switch {
                enabled: true,
                can_switch: true,
                detail: "zkAPI instead".to_string(),
            }
        );
    }

    #[test]
    fn secret_in_earlier_messages_blocks_cloud_turn_before_send() {
        let request = cloud_turn_with_secret_in_history(false);
        let history = recent_history(&request.history);
        assert_eq!(history.len(), 2);

        let scanned = chat_scan_text(&request.prompt, &request.attachments, None, history);
        let scan = scrub_with_cloak_core(&scanned, true, "");
        assert!(scan.secret_count > 0);
        assert!(blocks_before_send(&request, true, scan.secret_count));
    }

    #[test]
    fn scrub_and_send_removes_secrets_from_earlier_messages() {
        let request = cloud_turn_with_secret_in_history(true);
        let history = recent_history(&request.history);
        let scanned = chat_scan_text(&request.prompt, &request.attachments, None, history);
        let scan = scrub_with_cloak_core(&scanned, true, "");
        assert!(scan.secret_count > 0);
        assert!(!blocks_before_send(&request, true, scan.secret_count));

        let messages = cloud_chat_messages(
            None,
            history,
            &request.prompt,
            request.allow_scrub_and_send && scan.secret_count > 0,
        );
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user"]);
        assert_eq!(messages[1]["content"], "The release is deployed.");
        assert_eq!(messages[2]["content"], request.prompt.as_str());

        let wire = serde_json::to_string(&messages).unwrap();
        assert!(!wire.contains(LEAKED_SECRET));
    }

    #[test]
    fn response_effort_reaches_only_models_that_read_it() {
        let messages = [json!({ "role": "user", "content": "Hi" })];
        let built_in = local_request_body(
            "Qwen 3.5 4B (Fast + Vision)",
            &messages,
            ResponseEffort::High,
            true,
        );
        assert_eq!(built_in["chat_template_kwargs"]["reasoning_effort"], "high");
        assert!(built_in.get("reasoning_effort").is_none());

        let outside = local_request_body("gpt-oss:20b", &messages, ResponseEffort::Low, false);
        assert_eq!(outside["reasoning_effort"], "low");
        assert!(outside.get("chat_template_kwargs").is_none());

        let plain = local_request_body(
            "SmolLM2 360M Instruct",
            &messages,
            ResponseEffort::High,
            true,
        );
        assert_eq!(
            plain,
            json!({ "model": "SmolLM2 360M Instruct", "messages": messages, "stream": true })
        );
    }

    #[tokio::test]
    async fn reviewed_request_goes_out_only_as_reviewed() {
        let tmp = TempDirGuard::new("review");
        let rt = Arc::new(CloakRuntime::open_in_dir(
            tmp.path().join("data"),
            tmp.path().join("home"),
        ));
        let cfg = rt.door_state.config();
        let prepare = async |request: &ChatTurnRequest, cfg: &CloakConfig| {
            let turn = prepare_turn(request, cfg, &rt).await.expect("prepare turn");
            match prepare_cloud_request(request, cfg, &turn, &rt.neural_pii)
                .expect("prepare cloud request")
            {
                CloudPrepareOutcome::Ready(cloud) => *cloud,
                CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => {
                    panic!("unexpected neural block: {message}")
                }
            }
        };
        let request = ChatTurnRequest {
            prompt: "Email dev@acme.example about the release.".to_string(),
            ..cloud_turn_with_secret_in_history(true)
        };

        // The review is built from the very body that is sent, byte for byte.
        let review = prepare(&request, &cfg).await;
        let sending = prepare(&request, &cfg).await;
        assert_eq!(sending.body, review.body);
        assert_eq!(sending.fingerprint, review.fingerprint);
        assert_eq!(protected_prompt(&review.body).as_ref(), Some(&review.sent.message));
        assert!(!review.sent.message.contains("dev@acme.example"));
        assert!(review.sent.secrets_scrubbed > 0);
        let earlier = protected_earlier(&review.body).expect("earlier messages");
        assert_eq!(earlier.len(), 2);
        assert!(earlier.iter().all(|message| !message.content.contains(LEAKED_SECRET)));

        let reviewed = ChatTurnRequest {
            reviewed: Some(review.fingerprint.clone()),
            ..request.clone()
        };
        assert!(matches_review(&reviewed, &sending));
        assert!(matches_review(&request, &sending));

        // Text edited after the review is not sent.
        let edited = ChatTurnRequest {
            prompt: "Email ops@acme.example instead.".to_string(),
            ..reviewed.clone()
        };
        assert!(!matches_review(&edited, &prepare(&edited, &cfg).await));

        // Nor is a request whose Tor routing changed after the review.
        let mut over_tor = cfg.clone();
        over_tor.firewall_snapshot.near_tor = !cfg.firewall_snapshot.near_tor;
        assert!(!matches_review(&reviewed, &prepare(&reviewed, &over_tor).await));

        // A thread carried from Venice to Boundless is shielded like any turn:
        // its earlier messages are masked again for Boundless, and a review
        // made for Venice never sends it to Boundless.
        let mut on_venice = ChatTurnRequest {
            route: DoorRoute::Venice,
            wording: TurnWording::Original,
            ..request.clone()
        };
        on_venice.history[1].content = "Deployed. I told dev@acme.example.".to_string();
        let venice_review = prepare(&on_venice, &cfg).await;
        let carried = ChatTurnRequest {
            route: DoorRoute::Tempo,
            reviewed: Some(venice_review.fingerprint.clone()),
            ..on_venice
        };
        let to_boundless = prepare(&carried, &cfg).await;
        let earlier = protected_earlier(&to_boundless.body).expect("earlier messages");
        assert_eq!(earlier.len(), 2);
        assert!(earlier.iter().all(|message| {
            !message.content.contains(LEAKED_SECRET)
                && !message.content.contains("dev@acme.example")
        }));
        assert!(!matches_review(&carried, &to_boundless));

        // A Venice chat is paid as it chose, else as the setting says, and a
        // review made for one payment never sends by the other.
        let by_key = ChatTurnRequest {
            route: DoorRoute::Venice,
            wording: TurnWording::Original,
            pays: Some(VenicePays::Key),
            ..request.clone()
        };
        let key_review = prepare(&by_key, &cfg).await;
        assert_eq!(key_review.pays, VenicePays::Key);
        let by_wallet = ChatTurnRequest {
            pays: Some(VenicePays::Wallet),
            reviewed: Some(key_review.fingerprint.clone()),
            ..by_key.clone()
        };
        let wallet_sending = prepare(&by_wallet, &cfg).await;
        assert_eq!(wallet_sending.pays, VenicePays::Wallet);
        assert_eq!(wallet_sending.body, key_review.body);
        assert!(!matches_review(&by_wallet, &wallet_sending));
        let unchosen = ChatTurnRequest {
            pays: None,
            ..by_key.clone()
        };
        assert_eq!(prepare(&unchosen, &cfg).await.pays, VenicePays::Wallet);
        let mut keyed = cfg.clone();
        keyed.venice_pays = VenicePays::Key;
        assert_eq!(prepare(&unchosen, &keyed).await.pays, VenicePays::Key);

        // Under Local PC only, a wallet-paid Venice turn stops before anything is built.
        let mut local_only = cfg.clone();
        local_only.set_security_profile(cloak_core::SecurityProfile::LocalOnly);
        assert!(matches!(
            prepare_turn(&by_wallet, &local_only, &rt).await,
            Err(AppError::SecurityProfileBlocked(_))
        ));
    }

    #[tokio::test]
    async fn a_route_that_rewords_sends_only_the_reworded_text_or_what_the_person_chose() {
        let tmp = TempDirGuard::new("wording");
        let rt = Arc::new(CloakRuntime::open_in_dir(
            tmp.path().join("data"),
            tmp.path().join("home"),
        ));
        let cfg = rt.door_state.config();
        assert_ne!(cfg.firewall_snapshot.rewrite_mode, cloak_core::FirewallRewriteMode::Off);
        let turn = |route, wording| ChatTurnRequest {
            route,
            prompt: "Could you please summarise the Bluefinch launch plan?".to_string(),
            wording,
            history: Vec::new(),
            ..cloud_turn_with_secret_in_history(false)
        };
        let reworded = || TurnWording::Reworded {
            text: "Summarise the launch plan.".to_string(),
        };
        let sent = async |request: &ChatTurnRequest, cfg: &CloakConfig| {
            let prepared = prepare_turn(request, cfg, &rt).await?;
            match prepare_cloud_request(request, cfg, &prepared, &rt.neural_pii)? {
                CloudPrepareOutcome::Ready(cloud) => Ok(cloud.sent),
                CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => {
                    Err(AppError::SecurityProfileBlocked(message))
                }
            }
        };

        for route in [DoorRoute::Zkapi, DoorRoute::Tempo, DoorRoute::Venice] {
            // As written, with rewording on: refused before anything is built.
            assert!(sent(&turn(route, TurnWording::AsWritten), &cfg).await.is_err());
            // A blank reworded text is no reworded text.
            let blank = TurnWording::Reworded { text: " \n".to_string() };
            assert!(sent(&turn(route, blank), &cfg).await.is_err());
            // The reworded text is what leaves, and the turn says it was reworded.
            let request = turn(route, reworded());
            let out = sent(&request, &cfg).await.expect("reworded turn");
            assert_eq!(out.message, "Summarise the launch plan.");
            assert!(out.rewritten_locally);
            // Send Original Text for this turn sends it as written.
            let out = sent(&turn(route, TurnWording::Original), &cfg).await.expect("original");
            assert!(out.message.contains("Bluefinch"));
            assert!(!out.rewritten_locally);
        }

        // Never reword on in the stored settings sends it as written.
        let mut never = cfg.clone();
        never.firewall_snapshot.rewrite_mode = cloak_core::FirewallRewriteMode::Off;
        let out = sent(&turn(DoorRoute::Venice, TurnWording::AsWritten), &never).await;
        assert!(out.expect("as written").message.contains("Bluefinch"));
        // NEAR never rewords.
        assert!(sent(&turn(DoorRoute::Near, TurnWording::AsWritten), &cfg).await.is_ok());

        // Earlier messages go as they were sent, a reworded one reworded.
        let mut later = turn(DoorRoute::Zkapi, reworded());
        later.history = vec![
            ChatHistoryMessage {
                role: ChatRole::User,
                content: "Tell me about Bluefinch, my codename.".to_string(),
                reworded: Some("Describe the project.".to_string()),
                attachments: Vec::new(),
            },
            ChatHistoryMessage {
                role: ChatRole::Assistant,
                content: "It is a project.".to_string(),
                reworded: None,
                attachments: Vec::new(),
            },
        ];
        let prepared = prepare_turn(&later, &cfg, &rt).await.expect("prepare");
        let CloudPrepareOutcome::Ready(cloud) =
            prepare_cloud_request(&later, &cfg, &prepared, &rt.neural_pii).expect("cloud")
        else {
            panic!("expected ready cloud request");
        };
        let body = cloud.body;
        let wire = String::from_utf8_lossy(&body);
        assert!(wire.contains("Describe the project."));
        assert!(!wire.contains("Bluefinch"));
    }

    #[tokio::test]
    async fn the_zkapi_only_lock_refuses_every_way_to_send_as_written() {
        let tmp = TempDirGuard::new("wording-lock");
        let rt = Arc::new(CloakRuntime::open_in_dir(
            tmp.path().join("data"),
            tmp.path().join("home"),
        ));
        let mut locked = rt.door_state.config();
        locked.set_security_profile(cloak_core::SecurityProfile::AnonCloud);
        // Even a stored Never reword sends nothing as written under the lock.
        locked.firewall_snapshot.rewrite_mode = cloak_core::FirewallRewriteMode::Off;
        let turn = |wording| ChatTurnRequest {
            route: DoorRoute::Zkapi,
            prompt: "Summarise the Bluefinch launch plan.".to_string(),
            wording,
            history: Vec::new(),
            ..cloud_turn_with_secret_in_history(false)
        };

        for wording in [TurnWording::AsWritten, TurnWording::Original] {
            assert!(matches!(
                prepare_turn(&turn(wording), &locked, &rt).await,
                Err(AppError::SecurityProfileBlocked(_))
            ));
        }
        let reworded = turn(TurnWording::Reworded {
            text: "Summarise the launch plan.".to_string(),
        });
        let prepared = prepare_turn(&reworded, &locked, &rt).await.expect("reworded turn");
        assert_eq!(prepared.prompt, "Summarise the launch plan.");
    }

    #[tokio::test]
    async fn continued_chat_sends_no_local_notes() {
        let tmp = TempDirGuard::new("continued");
        let notes_dir = tmp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();
        fs::write(notes_dir.join("launch.md"), "The launch codename is Bluefinch.\n").unwrap();
        let rt = Arc::new(CloakRuntime::open_in_dir(
            tmp.path().join("data"),
            tmp.path().join("home"),
        ));
        rt.add_rag_folder_internal(notes_dir.to_str().unwrap())
            .expect("index notes");
        let cfg = rt.door_state.config();
        let prepare = async |request: &ChatTurnRequest| {
            let turn = prepare_turn(request, &cfg, &rt).await.expect("prepare turn");
            match prepare_cloud_request(request, &cfg, &turn, &rt.neural_pii)
                .expect("prepare cloud request")
            {
                CloudPrepareOutcome::Ready(cloud) => *cloud,
                CloudPrepareOutcome::NeuralPiiBlocked { message, .. } => {
                    panic!("unexpected neural block: {message}")
                }
            }
        };
        let request = ChatTurnRequest {
            prompt: "What is the launch codename?".to_string(),
            history: Vec::new(),
            use_rag: true,
            ..cloud_turn_with_secret_in_history(false)
        };

        let with_notes = prepare(&request).await;
        assert_eq!(with_notes.sent.note_files, ["launch.md"]);
        assert!(String::from_utf8_lossy(&with_notes.body).contains("Bluefinch"));

        let continued = prepare(&ChatTurnRequest {
            continued: true,
            ..request
        })
        .await;
        assert!(continued.sent.note_files.is_empty());
        assert!(!String::from_utf8_lossy(&continued.body).contains("Bluefinch"));
    }

    #[test]
    fn phase2_local_server_rejects_non_loopback_and_persists_valid_loopback() {
        let tmp = TempDirGuard::new("local-srv");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));

        let err = rt.set_local_server_internal(Some("http://192.168.1.44:11434".to_string()), None);
        assert!(err.is_err());

        let snap = rt
            .set_local_server_internal(
                Some("http://127.0.0.1:11434".to_string()),
                Some("qwen3:8b".to_string()),
            )
            .expect("accept loopback URL");
        assert_eq!(snap.default_model, "qwen3:8b");
        let status = rt.provider_credentials_status().expect("status");
        assert_eq!(
            status.active_local_server_url.as_deref(),
            Some("http://127.0.0.1:11434")
        );
    }

    #[tokio::test]
    async fn local_ai_answers_from_the_chosen_server_or_the_built_in_model_alone() {
        let tmp = TempDirGuard::new("local-choice");
        let (data_dir, home_dir) = (tmp.path().join("data"), tmp.path().join("home"));
        let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());

        // Choosing the built-in model saves no address; while it is not running, a Local AI
        // turn goes to no other server.
        let snap = rt
            .set_local_server_internal(None, Some("Inkling 2 Mini".to_string()))
            .expect("choose the built-in model");
        assert_eq!(snap.local_server_url, None);
        assert_eq!(snap.default_model, "Inkling 2 Mini");
        let status = rt.provider_credentials_status().expect("status");
        assert_eq!(status.active_local_server_url, None);
        let cfg = rt.door_state.config();
        let reply = dispatch_local_loopback(&rt, &cfg, "Inkling 2 Mini", &[], 0, |_| {}).await;
        assert_eq!(reply.failure, Some(ChatTurnFailure::NotSent));

        // A server the person chose stays chosen after a restart, running or not.
        rt.set_local_server_internal(
            Some("http://127.0.0.1:11434".to_string()),
            Some("qwen3:8b".to_string()),
        )
        .expect("choose a server");
        drop(rt);
        let reopened = CloakRuntime::open_in_dir(data_dir, home_dir);
        assert_eq!(
            reopened.snapshot().local_server_url.as_deref(),
            Some("http://127.0.0.1:11434")
        );
    }

    /// "Route through Tor" picks the sender for Chat's Venice, Boundless and
    /// their wallets: on, the Sealed VM's alone, and none while Cloak is stopped;
    /// off, the helper on this PC alone. Arc always has the helper.
    #[tokio::test]
    async fn the_tor_switch_picks_the_sealed_vm_or_the_helper_and_never_both() {
        use cloak_door::{
            SENDER_FRAME_ANSWER, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, read_wire_frame,
            write_wire_frame,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tmp = TempDirGuard::new("sender-route");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        rt.door_state.update_config(|cfg| cfg.firewall_snapshot.token_tor = true);

        // Tor on and Cloak stopped: nothing to send through, and no helper starts.
        let stopped = rt.ensure_sender_client().await.err().expect("no sender");
        assert_eq!(stopped.to_string(), START_CLOAK_WORDS);
        assert!(rt.helper.lock().await.is_none());

        // A sender that answers every request with an empty model list.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                write_wire_frame(&mut stream, SENDER_FRAME_TURN, &[]).unwrap();
                let Some((SENDER_FRAME_REQUEST, _)) = read_wire_frame(&mut stream).unwrap() else {
                    continue;
                };
                write_wire_frame(&mut stream, SENDER_FRAME_ANSWER, br#"{"ok":{"models":[]}}"#)
                    .unwrap();
            }
        });

        // Tor on and Cloak running: the Sealed VM's sender, through its opener.
        let opened = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&opened);
        let vm = Arc::new(SenderSidecarClient::with_opener(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let stream =
                std::net::TcpStream::connect(addr).map_err(|_| cloak_door::cloak_stopped())?;
            Ok(cloak_door::PayConnection {
                stream: Box::new(stream),
                hang_up: Box::new(|| {}),
            })
        })));
        rt.composite_upstream.set_vm_sender_client(Some(Arc::clone(&vm)));
        let sender = rt.ensure_sender_client().await.expect("the Sealed VM's sender");
        assert!(Arc::ptr_eq(&sender, &vm));
        sender.list_boundless_models().await.expect("listed");
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert!(rt.helper.lock().await.is_none());

        // Tor off: the helper on this PC, never the Sealed VM's sender.
        let helper = Arc::new(SenderSidecarClient::connect_tcp(addr).unwrap());
        *rt.helper.lock().await = Some(Arc::clone(&helper));
        rt.door_state.update_config(|cfg| cfg.firewall_snapshot.token_tor = false);
        let sender = rt.ensure_sender_client().await.expect("the helper");
        assert!(Arc::ptr_eq(&sender, &helper));
        sender.list_boundless_models().await.expect("listed");
        assert_eq!(opened.load(Ordering::SeqCst), 1);

        // `helper_sender()` stays fail-closed under LocalOnly and AnonCloud, and only runs
        // under PrivateCloud (while Arc and chain bridges use `ensure_sender_client()` to
        // respect the Tor switch too).
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::LocalOnly);
        });
        assert!(rt.helper_sender().await.is_err());

        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::AnonCloud);
        });
        assert!(rt.helper_sender().await.is_err());

        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::PrivateCloud);
            cfg.firewall_snapshot.token_tor = true;
        });
        let direct = rt.helper_sender().await.expect("the helper under PrivateCloud");
        assert!(Arc::ptr_eq(&direct, &helper));
    }

    #[test]
    fn phase2_rag_indexes_obsidian_notes_searches_and_skips_secrets() {
        let tmp = TempDirGuard::new("rag");
        let notes_dir = tmp.path().join("vault");
        fs::create_dir_all(&notes_dir).unwrap();
        fs::write(
            notes_dir.join("privacy-architecture.md"),
            "---\ntitle: Privacy Gateway Design\ntags: [cloak, security]\n---\n\nSee [[Threat Model]] and #local-first.\nCloakDoor enforces fail-closed zero-width secret detection.\n",
        )
        .unwrap();
        fs::write(notes_dir.join(".env"), "OPENAI_API_KEY=sk-proj-secret1234567890123456").unwrap();

        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let folder = rt
            .add_rag_folder_internal(notes_dir.to_str().unwrap())
            .expect("index vault");
        assert_eq!(folder.file_count, 1);
        assert!(folder.chunk_count >= 1);
        assert!(folder.tag_count >= 2);
        assert!(folder.wikilink_count >= 1);

        let hits = rt
            .search_rag_internal("zero-width secret detection", 5)
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].relative_path, "privacy-architecture.md");
        assert!(hits[0].citation.starts_with('L'));

        let env_hits = rt.search_rag_internal("OPENAI_API_KEY", 5).expect("search env");
        assert!(env_hits.is_empty());

        let removed = rt.remove_rag_folder_internal(&folder.id).expect("remove");
        assert!(removed);
        assert!(rt.list_rag_folders_internal().unwrap().is_empty());
    }

    #[test]
    fn phase2_credentials_create_wallet_and_roundtrip_cloakvault_without_leaking_secrets() {
        let tmp = TempDirGuard::new("vault");
        let data_a = tmp.path().join("data-a");
        let data_b = tmp.path().join("data-b");
        let home = tmp.path().join("home");
        let export_file = tmp.path().join("backup.cloakvault");

        let rt_a = CloakRuntime::open_in_dir(data_a.clone(), home.clone());
        {
            let mut guard = rt_a.credentials.lock().unwrap();
            guard
                .set_near_api_key(Some("near-secret-test-key-0001".to_string()))
                .unwrap();
            guard
                .set_venice_api_key(Some("venice-secret-test-key-0002".to_string()))
                .unwrap();
            let wallet = guard
                .create_wallet(cloak_core::WalletKind::Tempo, "Primary Tempo")
                .unwrap();
            assert!(wallet.address.starts_with("0x"));
            assert_eq!(wallet.address.len(), 42);

            let exported = guard
                .export_cloakvault_with_rounds("correct-horse-battery-staple!", &export_file, 100_000)
                .unwrap();
            assert_eq!(exported.entry_count, 1);
        }

        // Plaintext API keys must NEVER appear in encrypted credentials.enc or status DTO.
        let enc_bytes = fs::read(data_a.join("credentials.enc")).unwrap();
        let enc_lossy = String::from_utf8_lossy(&enc_bytes);
        assert!(!enc_lossy.contains("near-secret-test-key-0001"));
        assert!(!enc_lossy.contains("venice-secret-test-key-0002"));

        let status = rt_a.provider_credentials_status().unwrap();
        assert!(status.has_near_key);
        assert!(status.has_venice_key);

        // Inspect & import into a brand-new profile (`data_b`).
        let inspected = EncryptedCredentialStore::inspect_cloakvault(
            &export_file,
            "correct-horse-battery-staple!",
        )
        .unwrap();
        assert_eq!(inspected.entries.len(), 1);

        let rt_b = CloakRuntime::open_in_dir(data_b, home);
        let imported = rt_b
            .credentials
            .lock()
            .unwrap()
            .import_cloakvault(&export_file, "correct-horse-battery-staple!")
            .unwrap();
        assert_eq!(imported.imported_count, 1);
        assert_eq!(imported.wallets.len(), 1);
        assert_eq!(imported.wallets[0].address, inspected.entries[0].address);
    }

    #[test]
    fn contract_serializes_canonical_camel_case_json() {
        let tmp = TempDirGuard::new("json");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let state = rt.snapshot();
        let json = serde_json::to_value(&state).expect("snapshot serializes");
        assert_eq!(json["securityProfile"], "privateCloud");
        assert_eq!(json["firewallLevel"], "standard");
        assert_eq!(json["doorPort"], 8742);
        assert_eq!(json["defaultRoute"], "local");
        assert_eq!(json["firewallSnapshot"]["rewriteMode"], "review");
        assert_eq!(json["firewallSnapshot"]["tripwireHud"], true);
        assert_eq!(
            json["firewallSnapshot"]["neuralPiiFailurePolicyIsBlock"],
            true
        );
        assert_eq!(json["spendPolicy"]["dailyLimitMicroUsd"], 5_000_000);

        let status_json = serde_json::to_value(rt.provider_credentials_status().unwrap()).unwrap();
        assert_eq!(status_json["hasNearKey"], false);
        assert_eq!(status_json["hasVeniceKey"], false);
    }

    #[tokio::test]
    async fn phase3_wallet_balances_respect_security_profile_and_attach_addresses() {
        let tmp = TempDirGuard::new("balances");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));

        let (arc_addr, base_addr, tempo_addr) = {
            let mut creds = rt.credentials.lock().unwrap();
            let arc = creds.create_wallet(WalletKind::Arc, "Arc Wallet").unwrap();
            let base = creds
                .create_wallet(WalletKind::Venice, "Base Wallet")
                .unwrap();
            let tempo = creds
                .create_wallet(WalletKind::Tempo, "Tempo Wallet")
                .unwrap();
            (arc.address, base.address, tempo.address)
        };

        // 1. PrivateCloud shows all 4 chains with public EIP-55 addresses and zero private keys.
        let pc = rt.compute_wallet_balances().await.expect("privateCloud balances");
        assert!(!pc.is_eth_only);
        assert_eq!(pc.total_formatted_usd, "$0.00");
        assert_eq!(pc.chains.len(), 4);
        assert_eq!(pc.chains[0].id, "arc");
        assert_eq!(pc.chains[0].address.as_deref(), Some(arc_addr.as_str()));
        assert_eq!(pc.chains[1].id, "base");
        assert_eq!(pc.chains[1].address.as_deref(), Some(base_addr.as_str()));
        assert_eq!(pc.chains[2].id, "tempo");
        assert_eq!(pc.chains[2].address.as_deref(), Some(tempo_addr.as_str()));
        assert_eq!(pc.chains[3].id, "ethereum");

        let pc_json = serde_json::to_value(&pc).expect("serialize ChainBalanceSummaryDto");
        assert_eq!(pc_json["totalFormattedUsd"], "$0.00");
        assert_eq!(pc_json["isEthOnly"], false);
        assert_eq!(pc_json["isLowBalance"], false);
        assert_eq!(pc_json["exceedsBetaGuidance"], false);
        assert_eq!(pc_json["chains"][0]["assetLabel"], "USDC");

        // 2. AnonCloud (zkAPI only) shows Ethereum ETH only (`isEthOnly: true`).
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::AnonCloud);
        });
        let anon = rt.compute_wallet_balances().await.expect("anonCloud balances");
        assert!(anon.is_eth_only);
        assert_eq!(anon.chains.len(), 1);
        assert_eq!(anon.chains[0].id, "ethereum");

        // 3. LocalOnly hides all cloud chains and emits zero RPCs.
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::LocalOnly);
        });
        let local = rt.compute_wallet_balances().await.expect("localOnly balances");
        assert!(local.chains.is_empty());
        assert_eq!(local.total_formatted_usd, "$0.00");
    }

    #[tokio::test]
    async fn phase3_bridge_enforces_fail_closed_policy_and_never_leaks_keys() {
        let tmp = TempDirGuard::new("bridge-policy");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));

        // Non-PrivateCloud fails closed on quote.
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::AnonCloud);
        });
        let blocked = rt
            .quote_chain_bridge_internal(BridgeQuoteRequestDto {
                origin: BridgeAsset::ArcUsdc,
                destination: BridgeAsset::BaseUsdc,
                amount_text: "5".to_string(),
                custom_recipient: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(blocked, AppError::SecurityProfileBlocked(_)));

        // Switch back to PrivateCloud and verify same-chain + invalid recipient + invalid amount.
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::PrivateCloud);
        });
        let same = rt
            .quote_chain_bridge_internal(BridgeQuoteRequestDto {
                origin: BridgeAsset::BaseUsdc,
                destination: BridgeAsset::BaseUsdc,
                amount_text: "5".to_string(),
                custom_recipient: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(same, AppError::InvalidInput(_)));

        let bad_recipient = rt
            .quote_chain_bridge_internal(BridgeQuoteRequestDto {
                origin: BridgeAsset::ArcUsdc,
                destination: BridgeAsset::BaseUsdc,
                amount_text: "5".to_string(),
                custom_recipient: Some("not-an-evm-address".to_string()),
            })
            .await
            .unwrap_err();
        assert!(matches!(bad_recipient, AppError::InvalidInput(_)));

        // Unquoted execute fails closed before ever reading keys.
        let unquoted = rt
            .execute_chain_bridge_internal(BridgeExecuteRequestDto {
                request_id: "0x11223344556677889900aabbccddeeff".to_string(),
                origin: BridgeAsset::ArcUsdc,
                destination: BridgeAsset::BaseUsdc,
                amount_text: "5".to_string(),
                custom_recipient: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(unquoted, AppError::Bridge(_)));
        assert!(rt.list_bridge_transfers_internal().unwrap().is_empty());
    }

    #[test]
    fn phase3_gguf_catalog_and_managed_llama_status_serialize_canonical_contract() {
        let tmp = TempDirGuard::new("gguf");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));

        let catalog = rt.list_gguf_catalog_internal().expect("scan catalog");
        assert_eq!(catalog.models.len(), 8);

        let ids: Vec<&str> = catalog.models.iter().map(|m| m.id.as_str()).collect();
        assert!(ids.contains(&"qwen3-4b"));
        assert!(ids.contains(&"inkling-2-mini-2.6"));
        assert!(ids.contains(&"inkling-mini-cyber-iq4"));
        assert!(ids.contains(&"inkling-mini-cyber-q6k"));

        let primary_count = catalog
            .models
            .iter()
            .filter(|m| m.role != "specialist")
            .count();
        let specialist_count = catalog
            .models
            .iter()
            .filter(|m| m.role == "specialist")
            .count();
        assert_eq!(primary_count, 6);
        assert_eq!(specialist_count, 2);

        let cat_json = serde_json::to_value(&catalog).expect("serialize GgufCatalogSnapshotDto");
        assert!(cat_json["gpuBackend"].is_string());
        assert!(cat_json["modelsDir"].is_string());
        assert!(cat_json["llamaServerAvailable"].is_boolean());
        assert_eq!(cat_json["models"][0]["recommended"], true);
        assert_eq!(cat_json["models"][0]["hasVisionMmproj"], true);
        assert!(cat_json["models"][0]["sha256Prefix"].is_string());

        let llama_st = rt.managed_llama_status_dto(rt.managed_llama.status());
        assert!(!llama_st.running);
        let llama_json = serde_json::to_value(&llama_st).expect("serialize ManagedLlamaStatusDto");
        assert_eq!(llama_json["running"], false);
        assert!(llama_json["gpuBackend"].is_string());
        assert!(llama_json["summary"].is_string());

        // Unsafe path-traversal delete must fail closed.
        let bad_del = rt.delete_gguf_model_internal("../escape");
        assert!(bad_del.is_err());
    }

    #[test]
    fn phase3_runtime_status_and_hyperv_vm_enforce_invariants_and_fail_closed() {
        let tmp = TempDirGuard::new("phase3");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));

        let status = rt.phase3_runtime_status();
        assert!(status.cover_traffic_locked_on);
        assert!(status.cover_target_count >= 50);
        assert!(status.hyperv_preflight.nicless_guaranteed);
        assert!(!status.zkapi_ready);

        let status_json = serde_json::to_value(&status).expect("serialize Phase3RuntimeStatusDto");
        assert_eq!(status_json["coverTrafficLockedOn"], true);
        assert_eq!(status_json["zkapiReady"], false);
        assert_eq!(status_json["hypervPreflight"]["niclessGuaranteed"], true);
        assert!(status_json["hypervPreflight"]["checks"].is_array());

        // LocalOnly blocks Tor & zkAPI VM startup fail-closed.
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::LocalOnly);
        });
        assert!(matches!(
            rt.start_tor_daemon_internal(),
            Err(AppError::SecurityProfileBlocked(_))
        ));
        assert!(matches!(
            rt.start_zkapi_vm_internal(),
            Err(AppError::SecurityProfileBlocked(_))
        ));

        // Even under PrivateCloud, a Sealed VM whose kernel isn't there is refused before
        // anything starts, and the stop that names why has no start again.
        rt.door_state.update_config(|cfg| {
            cfg.set_security_profile(cloak_core::SecurityProfile::PrivateCloud);
        });
        assert!(rt.start_zkapi_vm_internal().is_err());
        let vm = rt.hyperv_supervisor.status();
        assert_eq!(vm.vm_id, None);
        assert_eq!(vm.stop_reason, Some(cloak_core::control::Reason::PartMissing));
        let vm_stop = rt.phase3_runtime_status().vm_stop.expect("the refusal names why");
        assert!(!vm_stop.start_again);
    }

    #[test]
    fn stale_tripwire_timeout_cannot_dismiss_newer_live_prompt() {
        let slot = Mutex::new(Some(TripwirePromptEvent {
            id: "prompt-new".to_string(),
            app_name: "Claude Code".to_string(),
            destination: "Direct Venice".to_string(),
            secret_kinds: vec!["OpenAI API Key".to_string()],
            can_reroute_local: true,
            timeout_seconds: 8,
        }));

        let (matched, has_newer) = take_matching_tripwire(&slot, "prompt-old").unwrap();
        assert!(matched.is_none());
        assert!(has_newer, "newer prompt must remain active and visible");

        let (matched, has_newer) = take_matching_tripwire(&slot, "prompt-new").unwrap();
        assert_eq!(matched.expect("matching prompt").id, "prompt-new");
        assert!(!has_newer);
    }

    #[test]
    fn stop_download_reserves_slot_until_cleanup_and_catalog_reports_active_downloads() {
        let tmp = TempDirGuard::new("dl-slot");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let (tx, mut rx) = oneshot::channel();
        rt.downloads
            .lock()
            .unwrap()
            .insert("qwen3-4b".to_string(), Some(tx));

        let catalog = rt.list_gguf_catalog_internal().unwrap();
        assert_eq!(catalog.active_downloads, vec!["qwen3-4b".to_string()]);
        assert!(rt.is_downloading("qwen3-4b"));

        assert!(rt.stop_download("qwen3-4b", DownloadStop::Cancel).unwrap());
        assert_eq!(rx.try_recv().unwrap(), DownloadStop::Cancel);
        // Slot stays reserved while cleanup runs so concurrent delete/download cannot race.
        assert!(rt.is_downloading("qwen3-4b"));
        // Calling stop again returns false cleanly.
        assert!(!rt.stop_download("qwen3-4b", DownloadStop::Cancel).unwrap());
    }

    #[test]
    fn linux_wayland_and_nvidia_webkit_dmabuf_guard() {
        assert!(detect_wayland_from_env(Some("wayland"), None));
        assert!(detect_wayland_from_env(Some("Wayland"), None));
        assert!(detect_wayland_from_env(Some("x11"), Some("wayland-0")));
        assert!(!detect_wayland_from_env(Some("x11"), None));
        assert!(!detect_wayland_from_env(None, Some("  ")));

        // Enables DMABUF workaround strictly for NVIDIA + Wayland when unset.
        assert!(should_disable_webkit_dmabuf(true, true, None));
        assert!(should_disable_webkit_dmabuf(true, true, Some("")));
        assert!(!should_disable_webkit_dmabuf(true, true, Some("0")));
        assert!(!should_disable_webkit_dmabuf(false, true, None));
        assert!(!should_disable_webkit_dmabuf(true, false, None));
    }

    #[test]
    fn linux_autostart_desktop_entry_enable_status_disable() {
        let dir = TempDirGuard::new("linux-autostart");
        let xdg = dir.path().join("xdg-config");
        let home = dir.path().join("home");
        let exe = Path::new("/usr/bin/regents-cloak");

        let path = linux_autostart_desktop_path(Some(&xdg), &home);
        assert_eq!(path, xdg.join("autostart/sh.regents.cloak.desktop"));
        assert!(!path.exists());

        assert!(set_linux_autostart_in(Some(&xdg), &home, exe, true).unwrap());
        assert!(path.is_file());
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("[Desktop Entry]"));
        assert!(content.contains("Exec=\"/usr/bin/regents-cloak\" --background"));
        assert!(content.contains("X-GNOME-Autostart-enabled=true"));

        assert!(!set_linux_autostart_in(Some(&xdg), &home, exe, false).unwrap());
        assert!(!path.exists());

        // Fallback to `$HOME/.config/autostart` when XDG_CONFIG_HOME is None.
        let fallback = linux_autostart_desktop_path(None, &home);
        assert_eq!(fallback, home.join(".config/autostart/sh.regents.cloak.desktop"));
    }
}
