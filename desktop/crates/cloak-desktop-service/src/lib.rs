//! UI-agnostic Rust application service for the Cloak GPUI desktop shell.
//!
//! Boundary rules:
//! - Owns principal/policy checks, `ApprovalBindingV3` execution-time revalidation, durable SQLite
//!   WAL host commits, single-winner CAS decisions, worker fencing, `MemoryGovernor` prover
//!   coordination, redacted snapshots/projections, lifecycle teardown, crash reconciliation, and
//!   the single shared Tokio <-> `smol::channel` runtime bridge.
//! - Zero dependency on GPUI or any GUI widget type.
//! - Never holds a database write lock while waiting for an OS prompt or worker call.

pub mod domains;
#[cfg(any(test, feature = "fixture-pilot"))]
pub mod fake_worker;
pub mod host_readonly;
pub mod ipc;
pub mod ledger;
#[cfg(target_os = "macos")]
mod mac_upgrade;
pub mod offline_docs;
pub mod preferences;
pub mod runtime_bridge;
pub mod service;

pub use cloak_core::external_mcp::ExternalMcpTraceStep;
pub use cloak_door::local_server::{
    HealthProbeInfo, apply_omlx_models_metadata, classify_server_tag, format_muse_inference_error,
    format_omlx_error, identify_from_health, is_omlx_native_video_model_type, omlx_supports_v088,
    qualify_server_caveats,
};
pub use cloak_door::{CloudRouteSettings, ContextPermissionDecision, ContextPermissionPrompt};
pub use domains::agent_home::{
    AgentHomeOp, AgentHomePosture, PacksFileSnapshot, PolicyEpochFileView, VerifiedAgentHomeOp,
    list_readonly_siwa_identities_in, reject_store_and_lock_symlink,
};
pub use domains::antseed::{
    AntseedActionOutcome, AntseedActionRequest, AntseedDesktopWalletSnapshot, AntseedRuntimeStatus,
    AntseedVerifierRepairOutcome,
};
pub use domains::antseed_colony::ColonyRuntimeSnapshot;
pub use domains::aztec::{
    AztecAuthWitView, AztecBridgeClaimView, AztecSendRequest, AztecServiceSnapshot,
    AztecTokenBalanceView, AztecTxView,
};
pub use domains::blackthorn::BlackthornBridgeStatus;
pub use domains::boundless_sessions::{
    ALL_CLOUD_ROUTES, BOUNDLESS_BASE_PRESET_CAPS, BOUNDLESS_MIN_QUOTE_MICRO_USD,
    BOUNDLESS_SESSION_DURATION_SECS, BOUNDLESS_TEMPO_PRESET_CAPS, BoundlessRailKind,
    BoundlessReceiptEntry, BoundlessServiceSnapshot, BoundlessSessionScopeKind,
    BoundlessSessionSnapshot, CloudAgentRoutingSnapshot, TRAY_CYCLE_CLOUD_ROUTES,
    cloud_route_effective_for_tool, cloud_route_next_in_cycle, cloud_route_short_label,
    cloud_route_uses_tor_toggle, effective_boundless_per_call_cap_micro_usd,
    max_boundless_session_budget_micro_usd, parse_usd_micros_checked,
    validate_boundless_session_budget,
};
pub use domains::door_gateway::{
    PayQuote, WithdrawalFeeEstimate, ZkApiDepositSnapshot, ZkApiState, ZkApiWallet,
    ZkApiWithdrawOutcome, ZkApiWithdrawalQuoteView, discover_managed_tor_endpoint_in,
    format_eth_wei, format_zkapi_expiry_date, quote_expires_at_unix_secs,
};
pub use domains::external_mcp::{
    ExternalMcpAgentTool, ExternalMcpServerView, ExternalMcpSnapshot, ExternalMcpToolView,
    ExternalMcpUpsertRequest,
};
pub use domains::imd::{
    ImdPermit2Input, ImdPreflightInput, ImdQuoteInput, ImdServiceSnapshot, ImdSpendPolicyInput,
    ImdSubmitQuoteInput, imd_compare_atomic, imd_decimal_to_atomic_string,
    imd_format_atomic_display, imd_parse_watch_batch,
};
pub use domains::knowledge_snapshots::{
    KnowledgeCaptureOutcome, KnowledgeRestoreOutcome, KnowledgeRollbackPayload,
    SavedProjectsSnapshot,
};
pub use domains::kv_cache::{
    BUILTIN_RENEWAL_RECIPE_ID, CloudRecipeBriefPreview, DocumentRecipe, KvCacheMode,
    KvCacheRuntimeSnapshot, KvCacheShredOutcome, LocalInferencePolicy, LocalSpeculativeStrategy,
    PersistedImportedModel, RecipeClauseHit, RecipeComparisonEntry, RecipeComparisonReport,
    RecipeDocumentMatch, RecipePhraseCoverage, RecipeReadinessCheckItem, RecipeRunResult,
    SAMPLE_RECIPE_BRIEFS, SecretsBrokerRuntimeSnapshot, build_recipe_comparison,
    delete_document_recipe, draft_recipe_locally_from_brief, export_recipe_report_atomic,
    format_recipe_report_json, format_recipe_report_markdown, list_document_recipes_readonly,
    load_persisted_imported_models_readonly, prepare_cloud_recipe_brief_preview,
    replace_all_document_recipes, run_document_recipe_on_folder, save_document_recipe,
};
pub use domains::legacy_chat_import::LegacyChatProbe;
pub use domains::library_archive_v2::{
    ArchiveRestoreOutcome, ArchiveRestorePreview, ArchiveRestoreSelection,
};
pub use domains::local_access::{
    LOCAL_ACCESS_SETTINGS_FILE, LocalAccessSettings, LocalAccessSnapshot,
};
pub use domains::monerium::{
    MoneriumExecuteOrderParams, MoneriumExecutionResult, MoneriumPrepareOrderParams,
    MoneriumServiceSnapshot,
};
pub use domains::muse_inference::{
    MuseInferenceBinary, MuseInferenceDetectionReport, MuseInferenceLaunchOptions,
    SpawnedMuseInference, detect_muse_inference_readonly, export_supports_vision_video,
    spawn_managed_muse_inference,
};
pub use domains::openrouter_credits::{OpenRouterCreditsServiceSnapshot, OpenRouterLiveBalances};
pub use domains::secrets_broker_ops::SecretsBrokerPolicyUpdate;
pub use domains::skycloak::SkycloakSnapshot;
pub use domains::taskmarket::{TaskmarketTapAction, TaskmarketWalletSetup};
pub use domains::types::ContextPermissionPromptDto;
pub use domains::workspace_agent::attachments::{
    MAX_CHAT_MEDIA_ATTACHMENT_BYTES, PreparedLocalAttachment, prepare_attachment_from_path,
};
pub use domains::workspace_agent::catalog::LocalPickerModel;
pub use domains::workspace_agent::runtime::ManagedLoopbackEndpoint;
pub use domains::workspace_agent::saved_chat::{
    DeleteThreadAction, DeleteThreadError, DeleteThreadPolicy, DraftConflict, EditDraftError,
    FlushSaveResult, FlushSaveTarget, OrphanedRecoveryRecord, QueueDraftError, SavedThreadView,
    StartTurnError, StartTurnResult, WaitingItem, WaitingItemConflict, WaitingItemError,
};
pub use domains::workspace_agent::{
    AgentRunState, AnswerComparisonLink, AppliedUndoRecord, ChatMode, ConversationThread,
    GuestCheckState, MessageCompletionStatus, ProjectGrant, RouteLock, StagedFileEdit,
    StagedFileStatus, StagedPatch, ThreadSidebarSummary, ToolChronologyItem, TurnNearProof,
    TurnPreferenceAudit, TurnReceipt, TurnSubmissionOutcome, UsageKind, WorkspaceAgentSnapshot,
    WorkspaceMessage, build_unified_diff, compute_check_binding, is_check_report_stale,
    validate_scoped_rel_path,
};
pub use domains::zama::{ZamaActionRequest, ZamaServiceSnapshot};
#[cfg(any(test, feature = "fixture-pilot"))]
pub use fake_worker::{FakeCustodyWorker, WorkerDispatchBehavior, WorkerPrepBehavior};
pub use host_readonly::{
    ActivationSignal, DeepLinkAction, HostReadOnlyError, ModelInventoryEntry, NotificationIntent,
    OAuthCallbackParams, OfflinePackStatus, ProcessMemorySample, ProviderSummary,
    ReadOnlyHostSnapshot, SingleInstanceLock, TrayMenuAction, TrayStatusProjection,
    UpdateChannelProjection, build_redacted_notification, current_process_rss_mib,
    evaluate_update_channel, inspect_readonly_host_dir, parse_deep_link_url,
    parse_deep_link_with_oauth_params, sample_process_memory_mib,
};
pub use ipc::{IPC_ENDPOINT_FILE, IPC_PROTOCOL_VERSION, IPC_SOCKET_ENV, MAX_IPC_FRAME_BYTES};
pub use ledger::{
    ActivityOutcome, AttemptRecord, ClearSignActivityRecord, HeldPositionBinding, HoldEffectRole,
    HostLedger, LedgerError, ProposalRecord, ServiceMeta, clear_sign_proposal_id,
};
pub use offline_docs::{
    GuideHeading, GuideLinkTarget, GuidePageMeta, GuideSearchHit, OfflineGuideCatalog,
    RECOVERY_GUIDE_KEY,
};
pub use preferences::{
    JUNIPER_DEFAULT_CANDIDATE_TEXT, JUNIPER_DEFAULT_REPLY, JUNIPER_PLAIN_LANGUAGE_REPLY,
    JUNIPER_REVOKED_NOTICE, JuniperAgentRun, JuniperProjectFixture,
};
pub use runtime_bridge::RuntimeBridge;
pub use service::{
    ChatMessage, ChatReplayState, DesktopService, DispatchFaultInjector, DrainOutcome,
    EventSubscriber, HostInterruptionPoint, LifecycleEvent, PresenceEvidence, ProverLeaseHandle,
    SaveAckScope, ServiceError, ServiceEvent, ServiceEventKind, ServiceSnapshot, TeardownAck,
    ThreadSaveAck,
};
