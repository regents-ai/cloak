//! Regents Cloak shared cross-platform Rust core.
//!
//! Provides 1:1 security, policy, wire-format, and privacy parity with Regents Cloak
//! `v0.6.4` across Windows, macOS, and Linux:
//! - [`security_profile`]: `SecurityProfile` (`localOnly`, `anonCloud`, `privateCloud`) and `DoorRoute`
//! - [`firewall`]: `FirewallPreset`, `FirewallLevel`, `FirewallSettingsSnapshot`, monotonicity invariants
//! - [`privacy_shield`]: Deterministic Private Data Mask (credential catcher + reversible Rewrite/Rehydration `RedactionMap`)
//! - [`mcp_firewall`]: Newline-delimited JSON-RPC 2.0 stdio MCP Privacy Firewall (`-32001`/`-32002`/`-32003`)
//! - [`scrub_engine`]: File/stdin/staged-diff secret scanner, scrubber, and Git pre-commit hook helper
//! - [`spend_guard`]: Exact micro-USD `SpendPolicy`, `SpendLedger`, and fail-closed corrupt-ledger quarantine
//! - [`vault`]: Portable `.cloakvault` (PBKDF2-HMAC-SHA512 600k + ChaCha20-Poly1305 + versioned AAD)
//! - [`storage`]: Cross-platform owner-only atomic writes (`0700`/`0600` on Unix, DPAPI + DACL on Windows) & Job Objects
//! - [`agents`]: 12-tool `LocalToolDetector` (+ WSL2 probe) and reversible `AgentAutoWirer`
//! - [`state`]: Persisted `CloakConfig` and shared `camelCase` IPC DTOs
//! - [`rag`]: SQLite FTS5 local folder RAG index, Obsidian metadata parser, and live folder watcher
//! - [`credentials`]: Encrypted at-rest provider credentials & secp256k1 wallet store with `.cloakvault` export/import
//! - [`bridge`]: Cross-rail Relay.link bridge policy, journal, and per-chain `ChainBalanceSummary`
//! - [`models`]: Shared `reference/models.json` catalog, GPU detection, and SHA-256 verified GGUF downloader
//! - [`tor`]: Managed Tor Expert Bundle supervisor and locked-on `CoverTrafficPolicy`
//! - [`tor_relay`]: The host end of the Sealed VM's Tor port: SOCKS5 greetings only, carried to tor on this PC
//! - [`hyperv_guest`]: Windows HCS / Hyper-V (`AF_HYPERV`) sealed NIC-less Linux MicroVM preflight & supervisor
//! - [`control`]: `cloak`'s one-line JSON control channel to the running Windows app, over an owner-only named pipe
//! - [`agent_task`]: The owner's agent tasks in the Sealed VM: the runner's frames, Pi's event lines, and how a task ends
//! - [`jcs`]: RFC 8785 canonical JSON, a strict parser that refuses duplicate keys, and `sha256:` digests over it
//! - [`job_record`]: A signed record of each job the Sealed VM runs, sealed with this computer's record key, and its check

pub mod agent_task;
pub mod agents;
pub mod ai_profile;
pub mod attachments;
pub mod bridge;
pub mod cloud_usage;
pub mod control;
pub mod credentials;
pub mod diagnostics;
pub mod encrypted_kv_cache;
pub mod firewall;
pub mod firewall_demo;
pub mod gguf;
pub mod gguf_scan;
pub mod hermes;
pub mod hyperv_guest;
#[cfg(windows)]
mod hyperv_boot_files;
pub mod jcs;
pub mod job_record;
pub mod knowledge_history;
pub mod linux_sandbox;
pub mod local_ai_power;
pub mod local_ai_wave2;
pub mod local_models_studio;
pub mod local_models_workflows;
pub mod mcp_firewall;
pub mod memory_governor;
pub mod model_matrix;
pub mod models;
pub mod neural_pii;
pub mod opengradient;
pub mod orbio;
pub mod permissions;
pub mod prime;
pub mod privacy_guardrails;
pub mod privacy_shield;
pub mod private_inbox;
pub mod projects;
pub mod provider_catalog;
pub mod provider_registry;
pub mod rag;
pub mod regents_account;
pub mod remote_mcp;
pub mod library_archive;
pub mod scrub_engine;
pub mod secrets_broker;
pub mod security_profile;
pub mod sidecar_integrity;
pub mod siwa_identity;
pub mod spend_guard;
pub mod state;
pub mod storage;
pub mod surplus;
pub mod task_grant;
pub mod taskmarket;
pub(crate) mod taskmarket_tempo;
pub mod tor;
pub mod tor_relay;
pub mod trust_bundle;
pub mod vault;

pub use agent_task::{
    AgentStep, PiEvent, RUNNER_MAX_FRAME_BYTES, RunnerExit, RunnerRequest, RunnerStop, TaskEnd,
    TaskLines, run_task,
};
pub use agents::{
    AgentAutoWirer, AgentError, ContextMcpWireOutcome, DetectedCodingTool, HarnessLaunchMode,
    HarnessLaunchPlan, LocalToolDetector, PrimeModelCompat, PrimeModelProfile, TargetShell,
    ToolSpec, WireOutcome, WiringMode, build_harness_launch_plan,
};
pub use remote_mcp::{
    CLOAK_SESSION_AFFINITY_HEADER, CLOAK_TASK_ID_HEADER, REMOTE_MCP_CONTEXT_TOOLS,
    REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS, REMOTE_MCP_TASKMARKET_READ_TOOLS, REMOTE_MCP_TOKEN_PREFIX,
    RemoteMcpCreateOutcome, RemoteMcpLeaseOptions, RemoteMcpLeaseSummary, RemoteMcpStatus,
    RemoteMcpValidated, create_remote_mcp_lease, forward_mcp_jsonrpc_http, is_remote_mcp_safe_tool,
    record_remote_mcp_call, remote_mcp_status, revoke_remote_mcp_lease, validate_remote_mcp_token,
};
pub use hermes::{
    HERMES_REMOTE_MCP_SAFE_TOOLS, HERMES_REMOTE_MCP_TOKEN_PREFIX, HERMES_SESSION_AFFINITY_HEADER,
    HermesCloudAuditReport, HermesCloudBundleExport, HermesCloudBundleFile, HermesCloudFinding,
    HermesInstallationStatus, HermesProfileStatus, HermesRemoteMcpCreateOutcome,
    HermesRemoteMcpLeaseSummary, HermesRemoteMcpStatus, HermesRemoteMcpValidated,
    HermesWireOptions, HermesWireOutcome, audit_hermes_profile_for_cloud,
    create_hermes_remote_mcp_lease, detect_hermes_installation,
    export_hermes_cloud_migration_bundle, hermes_home_for_profile, hermes_remote_mcp_status,
    is_hermes_context_mcp_wired, is_hermes_wired, read_active_profile,
    record_hermes_remote_mcp_call, redact_remote_mcp_json_secrets, revoke_hermes_remote_mcp_lease,
    unwire_hermes, unwire_hermes_context_mcp, validate_hermes_remote_mcp_token, wire_hermes,
    wire_hermes_context_mcp, wired_hermes_api_key,
};
pub use attachments::{
    PdfPages, extract_docx_text, extract_odt_text, extract_rtf_text, inspect_image_attachment,
    read_pdf_pages,
};
pub use bridge::{
    ArcBridgeJournal, ArcBridgeSnapshot, BAD_QUOTE_WORDS, BridgeAsset, BridgeExecutionKind,
    BridgeTransferJournal, BridgeTransferRecord, ChainBalanceInputs, ChainBalanceRow,
    ChainBalanceSummary, ChainId, CrossRailBridgePolicy, CrossRailBridgeViolation,
    GatewayTransferRecord, PendingCctpBurn, RelayBasePermitPayload, RelayBridgeQuote,
    RelayDepositReceipt, RelayIntentStatus, RelayPermitReceipt, is_valid_relay_request_id,
};
pub use credentials::{
    CredentialError, EncryptedCredentialStore, ProviderKeyMetadata, StoredWallet, VaultExportSummary,
    VaultImportSummary, VaultInspectSummary, VaultWalletSummary, WalletSigningKey,
    derive_eip55_address, generate_secp256k1_evm_keypair, keccak256, to_eip55_checksum,
};
pub use diagnostics::{redact_and_truncate_line, redact_diagnostic_text};
pub use encrypted_kv_cache::{
    DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, EncryptedKvCacheStatus, KvCacheError,
    KvCacheKeyMode,
};
pub use firewall::{
    FirewallLevel, FirewallPreset, FirewallRewriteMode, FirewallSettingsSnapshot,
};
pub use gguf::{GgufError, GgufMetadata, parse_gguf_header_path, parse_gguf_header_reader};
pub use gguf_scan::{
    GgufScanReport, ModelCheck, ModelCheckState, ScanCheck, ScanCheckId, ScanFinding, ScanOutcome, check_gguf_model,
    scan_gguf_control_tokens,
};
pub use hyperv_guest::{
    AF_HYPERV, ALLOWLISTED_VSOCK_PORTS, FIRECRACKER_IDLE_RECLAIM_MIB, GUEST_MEMORY_MAX_MIB,
    GUEST_MEMORY_MIB, GUEST_MEMORY_MIN_MIB, HV_GUID_VSOCK_SUFFIX, HV_PROTOCOL_RAW, HyperVError,
    HyperVGuestConfig, HyperVGuestSupervisor, HyperVPreflightReport, SockAddrHv, StartupCheck,
    VSOCK_PORT_DOOR, VSOCK_PORT_PAY, VSOCK_PORT_RELAY, VSOCK_PORT_RUNNER, VSOCK_PORT_SENDER,
    VSOCK_PORT_TOR, VmState, VmStatus, WinGuid, build_firecracker_balloon_patch_json,
    build_firecracker_balloon_put_json, build_hcs_compute_system_json,
    build_hcs_memory_modify_json, check_hyperv_preflight, validate_socks5_greeting,
    vsock_port_to_hv_guid, zkapi_supported_on_platform,
};
#[cfg(unix)]
pub use hyperv_guest::send_firecracker_balloon_patch;
pub use linux_sandbox::{
    LandlockEnforcement, LinuxSandboxCapabilities, LinuxSandboxError, LinuxSandboxPolicy,
    STANDARD_READ_ONLY_SYSTEM_PATHS, SandboxNetworkPolicy, apply_landlock_to_current_process,
    build_bwrap_args, configure_command_landlock, locate_bwrap_binary,
    probe_linux_sandbox_capabilities, wrap_command_with_bwrap,
};
pub use local_models_studio::{
    ArtifactFileEntry, ArtifactFormat, ArtifactProvenance, BoundedRemoteRangeReader, CheckOutcome,
    CompatibilityVerdict, ConnectedAppModelSpec, DEFAULT_SMOKE_TIMEOUT_SECS, DistributionTrustStatus,
    EstimatedMemoryRange, EvaluationCheckResult, EvaluationRun, ExecutionProfile, FOLLOWUP_RANGE_BYTES,
    HF_GATED_NOTICE, HF_PRIVACY_NOTICE, HfGgufCandidate, HfInspectConfig, HfMlxInspection,
    HfRepoInspection, HfSearchHit, HfSearchResponse, INITIAL_RANGE_BYTES, MAX_REMOTE_INSPECT_BYTES,
    MAX_REMOTE_RANGE_REQUESTS, MlxSnapshotMetadata, ModelArtifact, PINNED_VERIFIED_BADGE,
    PinnedArtifactStore, PinnedArtifactStoreData, REMOTE_INSPECT_TIMEOUT_SECS, RangeFetcher,
    RangeInspectStats, RangeResponse, RemoteRangeError, SmokeCheckRequest, StudioError,
    all_required_files_hashed, classify_gguf_compatibility, classify_mlx_compatibility,
    detect_split_gguf_shard, estimate_gguf_memory_range, estimate_mlx_memory_range,
    inspect_hf_gguf_repo, inspect_hf_mlx_repo, inspect_local_gguf_file, inspect_local_mlx_dir,
    inspect_remote_gguf_with_fetcher, is_apple_silicon_host, is_strict_loopback_endpoint,
    normalize_hf_repo_id, parse_content_range_header, run_loopback_smoke_check,
    search_hf_gguf_repos, search_hf_mlx_repos,
};
pub use local_models_workflows::{
    ApprovedOwnedDevice, CloudEscalationBundle, CompareProfilesRequest, CompareSideResult,
    CompareTargetInput, ContextInspectorInput, ContextInspectorSnapshot, EscalationBuildRequest,
    ExtendedEvalRequest, ExtendedEvalSummary, LocalModelRecipeBundle, MobileMeshPinnedModel,
    MobileStagedApprovalSummary, OfflineReadinessInput, OfflineReadinessReport, OwnedDeviceScope,
    PersonalPromptCheck, PlatformIsolationLevel, PlatformIsolationPosture, ProfileComparisonReport,
    ReadinessCheckItem, StagedApplyOutcome, StagedDiffManifest, StagedFileChangeKind,
    StagedFileDiff, StagedWorkspaceSession, apply_staged_diff, build_context_inspector_snapshot,
    build_owned_device_scope_from_regents_account, build_staged_diff_manifest,
    check_offline_readiness, compare_two_profiles, create_staged_workspace,
    detect_platform_isolation_posture, export_model_recipe_bundle,
    export_pinned_models_for_mobile_companion, import_model_recipe_bundle,
    narrow_owned_device_scope, prepare_cloud_escalation_bundle, run_extended_evaluation,
};
pub use local_ai_power::{
    AppleSiliconLoraPlan, CompactionTurnInput, ContextBudgetReport, ContextBudgetRequest,
    DataRecipeBuildReport, DataRecipeFormat, DataRecipeRequest, LeanLocalPruneOutcome,
    LoadedAgentsFile, LoadedSkillReceipt, LocalGroundingRequest, LocalGroundingResult,
    MAX_AGENTS_MD_BYTES, MAX_SKILL_THREAD_BYTES, QuantParetoRank, RecipeConversationInput,
    RecipeTurnInput, SkillCatalogEntry, ToolHealOutcome, TraceWarning, build_compaction_prompt,
    build_training_dataset, discover_skill_catalog, estimate_apple_silicon_lora_plan,
    estimate_local_context_budget, extract_declared_tool_names, extract_explicit_skill_mentions,
    fallback_extractive_compaction, heal_local_completion_tool_calls,
    prune_request_for_lean_local, rank_gguf_candidates_pareto, resolve_local_grounding,
    strip_leaked_tool_markup,
};
pub use local_ai_wave2::{
    AdoptableWeightCandidate, AgentSessionImportReport, EncryptedKvSlotReceipt, LoraJobStore,
    LoraMetricsPoint, LoraPromotionDecision, LoraTrainingJob, LoraTrainingJobSpec,
    LocalRoutineSpec, LocalRoutineStore, PrefixCacheDiagnostic, RepetitionGuardResult,
    RoutineExecutionPlan, SpeculativeQualificationReport, SpeculativeValidation,
    adopt_local_weight_zero_copy, analyze_prefix_boundary, apply_thinking_budget_to_request,
    build_cut_thought_continuation, build_mlx_lora_argv, detect_and_trim_repetition_loop,
    dispatch_local_ai_mcp_tool, evaluate_lora_promotion, evaluate_speculative_benchmark,
    guard_completion_json_loops, import_external_agent_sessions, local_ai_mcp_tool_definitions,
    parse_mlx_lora_metric_line, plan_routine_execution, qualify_speculative_loopback,
    restore_encrypted_kv_slot, save_encrypted_kv_slot, scan_adoptable_local_weights,
    validate_speculative_pair,
};
pub use model_matrix::{
    AllowedModelMatrix, BUNDLED_ALLOWED_MATRIX_JSON, BUNDLED_RECOMMENDED_MATRIX_JSON,
    DEFAULT_MODEL_MATRIX_BASE_URL, EvaluatedMatrixModel, MODEL_MATRIX_SIGN_DOMAIN,
    MachineMatrixResolution, MachineSpecQuery, MachineTierSpec, MatrixCapabilities,
    MatrixModelEntry, ModelMatrixRefreshResult, ModelMatrixStore, RecommendedModelMatrix,
    RecommendedTierEntry, backend_wire_name, current_platform_name, detect_host_machine_spec,
    refresh_model_matrix_ota, resolve_machine_model_matrix, validate_matrix_pair,
    verify_signed_matrix_bytes,
};
pub use mcp_firewall::{
    MCPAuditEntry, MCPAuditLogger, MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy,
    McpSemanticRisk, evaluate_mcp_semantic_risk,
};
pub use memory_governor::{
    AcquireHeavyPlan, AuxiliaryRuntimeKind, DEFAULT_AUXILIARY_IDLE_TIMEOUT,
    DEFAULT_DECISION_IDLE_TIMEOUT, DEFAULT_HEAVY_IDLE_TIMEOUT,
    DEFAULT_SIDECAR_PROVER_IDLE_TIMEOUT, DEFAULT_WEBVIEW_HIBERNATE_DELAY, HeavyModelKind,
    LoadedHeavySlotInfo, MemoryGovernor, MemoryGovernorSnapshot, MemoryPressureLevel,
    autofit_context_tokens, classify_linux_cgroup_events, classify_linux_meminfo,
    classify_linux_psi, max_memory_pressure, moe_offload_override_arg, probe_linux_memory_pressure,
};
pub use models::{
    AdapterSpec, AdapterStatus, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, DeleteModelOutcome,
    DownloadOutcome, DownloadResumeToken, DrafterSpec, GpuBackend, InstalledModelStatus,
    ModelDownloadProgress, ModelError, ModelFileSpec, ModelRole, ModelUpdateInfo,
    PARALLEL_DOWNLOAD_STREAMS, PARALLEL_DOWNLOAD_THRESHOLD_BYTES, RewordingModelSpec,
    RewordingModelStatus, RewordingTier, UserModelOverride, UserModelOverridesReport,
    UserOverrideDiagnostic, VerifiedFileRecord, VerifiedInstallReceipt, check_model_updates,
    default_cpu_backend, default_models_dir, default_user_overrides_path, delete_model_files,
    delete_model_preserving_shared_sidecars, detect_gpu_backend, detect_linux_gpu_from_paths,
    detect_linux_vram_bytes, detect_linux_vram_bytes_in, detect_system_memory_gib, download_files,
    download_files_verified_with_cancel, download_files_with_cancel, download_model_files,
    download_model_files_from_base, find_curated_model, inspect_adapter_on_disk,
    inspect_model_on_disk, inspect_rewording_model, is_safe_model_id, load_curated_catalog,
    load_user_model_overrides, local_weight_search_roots, parse_curated_catalog_json, pinned_gguf_fingerprints,
    parse_user_model_overrides_toml, partial_downloaded_bytes, scan_all_installed_models,
    recommended_for_hardware, reuse_cached_model_file, rewording_model, rewording_model_for_tier,
    scan_installed_models, verify_adapter, verify_and_mint_install_receipt, verify_rewording_model,
};
pub use neural_pii::{
    DEVELOPER_ALLOW_LIST, NeuralDetectionError, NeuralPiiManager, NeuralPiiStatus,
    NeuralPiiStatusSnapshot, NeuralSpan, NeuralSpanDetector, TRACKED_LABELS, alias_kind,
};
pub use orbio::{
    AMBIGUOUS_CHARGE_NOTICE, DEFAULT_ORBIO_CLIENT_ID, DEFAULT_ORBIO_SCOPES,
    ORBIO_ALLOWED_REDIRECT_URIS, ORBIO_ANTHROPIC_BASE, ORBIO_API_ORIGIN, ORBIO_API_V1_BASE,
    ORBIO_INCOGNITO_PACKAGE_VERSION, ORBIO_INCOGNITO_TARBALL_SHA512, ORBIO_ISSUER,
    ORBIO_LOOPBACK_CALLBACK_PORT, ORBIO_LOOPBACK_REDIRECT_URI, ORBIO_MAC_DEV_REDIRECT_URI,
    ORBIO_MAC_REDIRECT_URI, ORBIO_SCOPE_INFRA, ORBIO_SCOPE_SOCIAL, ORBIO_SCOPE_TOOLS,
    OrbioAccountKeyInfo, OrbioConnectionState, OrbioConnectionStatus, OrbioError,
    OrbioEvidenceScope, OrbioGatewayModel, OrbioInfraCallRequest, OrbioInfraCallResult,
    OrbioInfraToolSpec, OrbioPendingOAuth, OrbioPrivateModel, OrbioPrivateTextRequest,
    OrbioPrivateTextResult, OrbioProgressStage, OrbioServingProvider, OrbioSuiteStatus,
    OrbioToolCallRequest, OrbioToolCallResult, OrbioToolSpec, OrbioVerificationOutcome,
    OrbioVerificationReceipt,
    broker::{OrbioBrokerClass, OrbioBrokerTraceEntry, OrbioNetworkBroker, WorkerHttpRequest, WorkerHttpResponse},
    oauth::OrbioOAuthManager,
    policy::{trust_scope_for, validate_incognito_openai_compat_request, verify_worker_evidence_payload},
    service::OrbioService,
};
pub use prime::{
    PRIME_ALLOWED_HEADERS, PRIME_API_BASE, PRIME_API_ORIGIN, PRIME_DEFAULT_CONTEXT_WINDOW,
    PRIME_DEFAULT_MAX_OUTPUT_TOKENS, PRIME_LOCAL_SPEND_CAP_DISCLAIMER, PrimeCatalogModel,
    PrimeHostClass, is_allowed_prime_url, parse_prime_models,
};
pub use privacy_guardrails::{
    CleanBucketSuggestion, GuardrailAction, GuardrailFinding, GuardrailInput, GuardrailReport,
    GuardrailSeverity, LinkabilityRisk, OfflinePrivacySchedule, OfflineScheduleLeg,
    OwnDepositSignal, OwnExitSignal, PersonaAddress, PoolBucketCount,
    evaluate_privacy_guardrails, format_asset_amount, plan_offline_privacy_schedule,
    suggest_clean_bucket,
};
pub use privacy_shield::{
    NeuralPIIFailurePolicy, PrivacyShield, PrivacyShieldError, PrivacyShieldPolicy, RedactionMap,
    RequestProtection, SecretFinding, StreamingUnscrubber,
};
pub use projects::{
    PROJECT_LOCAL_NOTES_LIMIT, ProjectProfile, ProjectRoutePreference, effective_door_model,
    merged_private_terms_raw,
};
pub use rag::{
    LocalFolderRagIndex, MarkdownNoteMetadata, RagCitation, RagError, RagFolderSummary, RagHit,
    RagIndexSize, RagWatcher, cosine_similarity_i8, extract_safe_query_terms, is_allowed_rag_file,
    quantize_f32_to_i8,
};
pub use regents_account::{
    DEFAULT_REGENTS_API_BASE, DEFAULT_REGENTS_LINK_TTL_SECS, DEFAULT_V1_SCOPES,
    DeviceLinkPollStatus, LinkedPrivyWallet, LinkedRegentsDevice, PendingDeviceLink,
    REGENTS_LINK_SIGN_DOMAIN, RegentsAccountError, RegentsAccountManager,
    RegentsAccountStatusDto, RegentsAccountSummary, assert_profile_allows_regents_account,
    canonical_link_poll_message, compute_pkce_s256_challenge, generate_pkce_pair,
    verify_link_poll_signature,
};
pub use scrub_engine::{GitHookInstallResult, ScrubEngine, ScrubError, ScrubSecretHit, ScrubTextResult};
pub use secrets_broker::{
    KeySetting as SecretsBrokerKeySetting, SecretsBroker, SecretsBrokerApprovalSnapshot,
    SecretsBrokerAuditEntry, SecretsBrokerKnownHost, SecretsBrokerPolicy,
};
pub use security_profile::{
    DoorRoute, ModelTransferSource, NetworkPolicyVerdict, PlatformKind, SecurityProfile,
    check_model_transfer_allowed, check_provisioning_allowed, evaluate_network_policy_verdict,
    evaluate_network_policy_verdict_with_grants,
};
pub use sidecar_integrity::{
    SidecarIntegrityError, env_override_binary, locate_bundled_manifest, resolve_sidecar_path,
    verify_sidecar_against_manifest, verify_sidecar_before_spawn,
};
pub use spend_guard::{
    AppSpendSummary, CloudSpendProviderBreakdown, CloudSpendSummary, CorruptLedgerState,
    PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy,
    SpendQuote, SpendReceipt, SpendReceiptStatus, SpendRejection, SpendSnapshot,
    export_spend_receipts_csv, export_spend_receipts_json, format_diem, format_micro_usd,
    parse_usd_to_micro, summarize_spend_receipts,
};
pub use state::{
    ActivityEntryDto, CURRENT_ANON_FUNDS_TERMS_VERSION, CURRENT_WALLET_TERMS_VERSION,
    ChatTurnRequest,
    ChatTurnResponse, CloakConfig, ConnectedAppDto, ConnectedAppPolicy, ConnectedAppRecord,
    CreatedAppResponse, DEFAULT_DOOR_PORT, DoorConnectionCheck, FirewallRulePatch, FreeMemory,
    ProofFreshness, ResponseEffort, ScrubPreviewResult, SmartPrivatePreset, SpendPolicyDto,
    SpendPolicyPatch, VenicePays, VeniceTopUpGuard, constant_time_eq, generate_app_api_key,
    hash_api_key, sha256,
};
pub use storage::{
    FINANCIAL_STATE_REL_PATHS, NON_FINANCIAL_DATA_REL_PATHS, ProcessJobObject, SecretBacking,
    SecretBackingStatus, SecretStore, StorageError, append_owner_only_line, command_line,
    configure_child_death_signal, default_config_dir, default_data_dir, default_runtime_dir,
    file_stamp, make_owner_only_dir, purge_non_financial_app_data, set_owner_only_file_permissions,
    spawn_managed_child, user_home_dir, with_file_lock, worker_sandbox_posture_summary,
    write_owner_only_atomically,
};
pub use ai_profile::{
    AiProfileCategory, AiProfileData, AiProfileEntry, AiProfileEntryStatus, AiProfileError,
    AiProfileStore, MAX_PROFILE_IMPORT_BYTES,
};
pub use cloud_usage::{
    ActivityRangeFilter, CloudActivityEvent, CloudCostEstimate, CloudCostSource,
    CloudCreditGlance, CloudFundingKind, CloudSpendAnalytics, CloudUsageReceipt, CloudUsageStatus,
    ModelPricingSpec, NormalizedTokenUsage, ProviderSpendBreakdown, StandardUsageAccountant,
    UsageAccountant, VeniceAccountStatus, VeniceModelRateLimit,
    build_cloud_spend_analytics, compute_tray_credit_glance, csv_formula_safe,
    estimate_approx_tokens, estimate_cloud_cost, format_cloud_activity_csv,
    format_cloud_activity_json,
};
pub use provider_catalog::{
    CATALOG_SIGNING_PUBKEYS_ED25519, CATALOG_SIGN_DOMAIN, CATALOG_TRUST_GENERATION, CatalogError,
    CatalogModelEntry, CatalogPricing, CatalogStore, MAX_CATALOG_BYTES,
    RETIRED_ZERO_SEED_PUBKEY_ED25519, SignedCatalog, catalog_signing_message,
    compare_catalog_revisions, is_production_accepted_pubkey, verify_catalog_bytes,
    verify_catalog_signature,
};
pub use provider_registry::{
    AccountLinkage, BUNDLED_PROVIDER_CATALOG_JSON, BundledPrivacyTaxonomy, COMPILED_ALLOWED_ORIGINS,
    CancellationSemantics, CloudPrivacyTag, DiscoveryMode, EndpointCapabilities,
    EvaluatedPrivacyTaxonomy, EvaluatedProviderMode, EvaluatedProviderTaxonomy, ExecutionLocation,
    PaymentVisibility, PlaintextAccess, PlatformSupport, PrivacyFactMatrix, PrivacyTagMeta,
    ProtocolFamily, ProviderAuthType, ProviderDefinition, ProviderId, ProviderOverlayEntry,
    ProviderPrivacyModeSpec, ProviderRegistry, ProviderTaxonomySpec, RegistryError,
    RetentionPolicyKind, RetentionPolicyRecord, RuntimePrivacyContext, SignedCatalogOverlay,
    TorSupportPolicy, VerificationStatus, provider_matches_tags,
};
pub use task_grant::{
    CostStatus, DataReleaseSummary, EscalationPolicy, EvidenceRequirement, EvidenceStatus,
    ExecutionReceipt, GrantCaller, GrantDecision, GrantEvaluationRequest, GrantNetworkPolicy,
    OperationJournal, OperationRecord, OperationState, ReceiptVisibilityPolicy,
    RetentionRequirement, ShieldedAuthorityScope, ShieldedGrantLedger, ShieldedReservation,
    ShieldedReservationReceipt, ShieldedReservationStatus, ShieldedSpendRequest, TaskGrant,
    TaskOperation, may_emit_to_public_payment_stream,
};
pub use firewall_demo::{SecretFirewallDemoResult, run_secret_firewall_demo};
pub use knowledge_history::{
    KnowledgeHistoryError, KnowledgeHistoryStore, KnowledgeSnapshot, KnowledgeSnapshotKind,
    KnowledgeSnapshotMeta, MAX_KNOWLEDGE_SNAPSHOTS,
};
pub use permissions::{
    ContextPermissionScope, PermissionAuditEntry, PermissionCenter, PermissionCheckOutcome,
    PermissionDuration, PermissionGrant,
};
pub use private_inbox::{
    PrivateInboxError, PrivateInboxItem, PrivateInboxSource, PrivateInboxStatus,
    PrivateInboxStore, is_refused_secret_file, safe_library_slug,
};
pub use surplus::{
    SURPLUS_ALLOWED_REQUEST_HEADERS, SURPLUS_API_HOST, SURPLUS_API_ORIGIN, SURPLUS_BASE_CHAIN_ID,
    SURPLUS_BASE_NETWORK, SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX, SURPLUS_BASE_USDC,
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD,
    SURPLUS_MAX_TIMEOUT_SECONDS, SURPLUS_MIN_TIMEOUT_SECONDS, SURPLUS_PERMIT2_CONTRACT,
    SURPLUS_ROUTE_PROBE_MAX_MICRO_USD, SURPLUS_ROUTE_PROBE_MAX_TOKENS, SURPLUS_UPTO_PERMIT2_PROXY,
    SURPLUS_USDC_TOKEN_NAME, SURPLUS_USDC_TOKEN_VERSION, SurplusCatalogModel, SurplusChatPolicy,
    SurplusEip3009Transfer, SurplusError, SurplusPaymentGuard, SurplusPaymentGuardResolution,
    SurplusPaymentResponse, SurplusPaymentScheme, SurplusPermit2Status, SurplusPermit2Transfer,
    SurplusPrivacyLevel, SurplusProviderCatalog, SurplusRouteObjective, SurplusRouteProbeResult,
    SurplusTurnReceipt, SurplusUpstreamProvider, SurplusX402Terms, base_permit2_domain_separator,
    base_usdc_domain_separator, build_surplus_chat_headers, build_surplus_model_id,
    decimal_uint256_from_bytes, eip3009_signing_digest, encode_exact_payment_signature_header,
    encode_permit2_payment_signature_header, filter_surplus_request_headers,
    is_allowed_surplus_url, parse_decimal_uint256_be, permit2_signing_digest, recover_eth_signer,
    sign_eip3009_exact, sign_permit2_upto, surplus_chat_completions_path,
    validate_permit2_approval_cap, permit2_witness_transfer_digest, sign_base_permit2_digest,
};
pub use opengradient::{
    OG_AMBIGUOUS_CHARGE_NOTICE, OG_BASE_CHAIN_ID, OG_BASE_MAINNET_RPC, OG_BASE_NETWORK,
    OG_BASE_OPG_ADDRESS, OG_CLI_AUTH_URL, OG_DEFAULT_DEVELOPER_RELAY_URL,
    OG_REGISTRY_CHAIN_ID, OG_REGISTRY_RPC_URL, OG_TEE_REGISTRY_ADDRESS, OG_UPSTREAM_DISCLOSURE,
    OpenGradientAuthKind, OpenGradientChatResult, OpenGradientError, OpenGradientMode,
    OpenGradientModelInfo, OpenGradientOpgWalletStatus, OpenGradientProofReceipt,
    OpenGradientSettlementMode, OpenGradientSuiteStatus, OpenGradientTeeSummary,
    service::{OpenGradientService, OpenGradientSettings},
};
pub use taskmarket::{
    ACCEPT_HONEST_EFFECT, ActionKind, ActionPolicy, AdapterKind, AdmissionContext,
    AdmissionDecision, AdvisoryDisclosureReview, ArtifactLeakScan, BUNDLED_CLI_ALLOWLIST, BaseTorTransferReceipt,
    BriefSafetyReport, BundledCliAdapter, CLEAN_ROOM_HONEST_BOUNDARY, CallerAuth, CheckReport,
    CheckResult, CheckStatus, CleanRoomAbstractInput, CleanRoomAbstractResult, CleanRoomAliasEntry,
    CleanRoomDeabstractFile, CleanRoomDeabstractInput, CleanRoomDeabstractResult,
    CleanRoomDictionary, CleanRoomFileSlice, CleanRoomSummary, CombinedLegalDocument,
    CompanionTaskmarketActionOutcome, CompanionTaskmarketStatus, CompanionTaskmarketTask,
    CompanionTaskmarketTasksPage, ComputeArbiterDecision, ComputeArbiterInput, ComputePolicy,
    ComputeWorkloadTier, CorpusOverlapHit, DEFAULT_LORA_FLYWHEEL_THRESHOLD,
    DEFAULT_MODEL_SEEDING_UPLOAD_BPS,
    DISCLOSURE_ADVISORY_DISCLAIMER, DeadEndRecord, DeviceGrant, DeviceGrantPatch, DirectApiAdapter,
    DraftTaskAttachmentInput, DraftTaskRequestInput, ECONOMY_AUTO_MODEL_ID, EconomyDecisionKind,
    EconomyRouteDecision, EconomyRouteInput, EligibilityAssessment, EscrowDecisionAuthority,
    EventFeedState, EventsPage, EvmSecp256k1Signer, FeeAllowance, FinancialCertainty,
    HEADER_CALLER_ADDRESS, HEADER_CALLER_SIGNATURE, HEADER_IDEMPOTENCY_KEY, HEADER_LEGAL_RECEIPT,
    HEADER_PAYMENT_RECEIPT, HEADER_PAYMENT_RESPONSE, HEADER_PAYMENT_SIGNATURE,
    HOLDOUT_EXECUTION_BOUNDARY, HoldoutCheckItem, HoldoutCheckResult, HoldoutCheckSpec,
    HoldoutEvalReport, HoldoutSuiteSummary, IntentStatusRecord, IsolatedWorkspace,
    LOCAL_DISCLOSURE_ADVISORY_DISCLAIMER, LegalBundleInfo, LegalChallenge, LegalDocumentSection,
    LegalPolicyLink, LegalStatusSummary, LoraFlywheelCandidate, LoraFlywheelPrepReport,
    MAX_REMOTE_INLINE_BYTES, ManifestResponse, MarketEvent, MetadataScrubReport,
    ModelRecommendation, ModelTrackRecord, NetworkGateStatus, OpKind, OpPhase, OutcomeTrack,
    PUBLIC_TASK_VISIBILITY_WARNING, PaymentChallenge, PaymentRail, PaymentSigner,
    PendingActionKind, PlaybookMemorySearchResult, PrepareOpRequest, PrivateHoldoutSuite,
    ProjectAuthority, PromoteAdapterRequest, PromotedCategoryAdapter, QuarantinedSubmissionFile,
    QuarantinedSubmissionReport, RECONCILING_USER_MESSAGE, RECORDING_PENDING_USER_MESSAGE,
    RecordDeadEndInput, RecordOutcomeRequest, RelayBasePermitReceipt, RichTaskDetail,
    RichTaskSummary, ScopedEventCursor, ScoutMatchAlert, SettlementTermsSummary,
    SignedPaymentCredential, StagedArtifact, TASKMARKET_BASE_CHAIN_ID,
    TASKMARKET_BASE_SEPOLIA_USDC, TASKMARKET_BASE_USDC, TASKMARKET_DEFAULT_BASE_URL,
    TASKMARKET_NETWORKS, TASKMARKET_PROD_BASE_URL, TASKMARKET_TEMPO_CHAIN_ID,
    TASKMARKET_TEMPO_OUSD, TASKMARKET_TEMPO_TEST_CHAIN_ID, TASKMARKET_TEST_CHAIN_ID,
    TASKMARKET_TESTNET_BASE_URL, TaskCheckSpec, TaskFilter, TaskMarginBudget, TaskMarginCheck,
    TaskPlaybookEntry, TaskRequestDraft, TaskmarketAdapter, TaskmarketApiError,
    TaskmarketCapabilities, TaskmarketConfig, TaskmarketConfigPatch, TaskmarketController,
    TaskmarketError, TaskmarketErrorClass, TaskmarketGrant, TaskmarketJournal,
    TaskmarketMcpContext, TaskmarketNetworkSpec, TaskmarketOperation, TaskmarketSnapshot,
    TaskmarketWalletStatus, UNTRUSTED_SUBMISSION_WARNING, UploadUrlRequest, UploadUrlResponse,
    VALID_ARTIFACT_ROLES, VerificationLevel, WalletBalanceSummary, WalletIdentity, WithdrawalPin,
    WorkerTaskContext, WriteOutcome, apply_clean_room_reintegration, assess_eligibility,
    bind_clean_room_ids, bind_holdout_suite_task_id, build_create_task_body,
    build_isolated_http_client, build_isolated_tor_proxy_url, build_presigned_put_headers,
    canonical_base_url_for_chain, canonical_read_auth_message, canonical_set_withdrawal_v2_message,
    canonical_submit_from_keys_message, canonical_upload_sign_message, check_task_margin_budget,
    classify_economy_turn, collect_private_corpus_from_data_dir,
    companion_resolve_taskmarket_approval, companion_taskmarket_control,
    companion_taskmarket_status, companion_taskmarket_task_action, compile_clean_room_abstraction,
    create_isolated_workspace_in, deabstract_submission_in, default_payment_token_contract,
    detect_lora_flywheel_candidates, detect_private_corpus_overlap, dismiss_scout_alert,
    dispatch_taskmarket_mcp_tool, dispatch_taskmarket_mcp_tool_with_context,
    eip3009_transfer_digest, encode_signed_eip1559_tx, evaluate_admission,
    evaluate_compute_arbitration, evaluate_holdout_suite, extract_economy_route_input,
    extract_overlap_probe_query, fetch_wallet_balance, fetch_wallet_balance_with_unix,
    invert_clean_room_text, is_canonical_taskmarket_url, is_economy_auto_model,
    is_loopback_http_url, is_safe_mcp_staging_path, keccak256_0x_bytes, list_clean_room_summaries,
    list_holdout_suite_summaries, load_clean_room_dictionary, load_dead_ends,
    load_promoted_adapters, load_scout_alerts, load_sealed_holdout_suite, network_spec_for_chain,
    normalize_artifact_role, parse_advisory_disclosure_reply, parse_rich_task_detail,
    parse_rich_task_list, parse_rich_task_summary, prepare_category_lora_flywheel,
    promote_category_specialist_adapter, recommend_model_for_task,
    recommend_model_for_task_with_flywheel, recommend_model_for_task_with_pins, record_dead_end,
    record_task_cloud_spend, record_verified_scout_alert, register_task_margin_budget,
    relay_base_usdc_permit_over_tor, replace_with_boundaries, rollback_category_specialist_adapter,
    run_local_disclosure_review, run_narrow_checks, save_sealed_holdout_suite,
    scan_artifact_for_leaks, scan_brief_for_prompt_injection, scan_for_disclosure,
    scan_submission_bytes_for_safety, scrub_deliverable_metadata, search_playbooks_and_dead_ends,
    send_base_transfer_over_tor, send_base_transfer_over_tor_sponsored, sha256_hex_bytes,
    shared_spend_ledger_path, stage_and_check_artifact, stage_and_check_artifact_bytes,
    stage_and_check_artifact_bytes_with_options, strip_code_comments, task_terms_digest,
    taskmarket_agent_config_snippet, taskmarket_mcp_tool_definitions,
    validate_actor_payment_match, validate_network_gate, validate_network_gate_with_unix,
    verify_approval_freshness, verify_withdrawal_destination,
};
pub use siwa_identity::{
    DEFAULT_REGENTS_SERVICE_URL, DEFAULT_REQUEST_LIFETIME_SECS, DEFAULT_SIWA_AUDIENCE,
    DEFAULT_SIWA_BROKER_URL, DEFAULT_SIWA_CHAIN_ID, SiwaActionExecutionResult, SiwaActionGrant,
    SiwaAgentRecord, SiwaAgentStatus, SiwaCustodyKind, SiwaEndpointConfig, SiwaError,
    SiwaGrantDecision, SiwaIdentityManager, SiwaPairingRecord, SiwaServiceAction,
    SiwaSigningAuditEntry, build_rfc9421_signed_headers, derive_eip55_address as derive_siwa_eip55_address,
    eip191_digest, enforce_network_profile, recover_eip191_address, sign_eip191,
};
pub use tor::{
    CoverConfig, CoverTrafficPolicy, DEFAULT_BOOTSTRAP_TIMEOUT, TorBootstrapProgress, TorError,
    TorManager, TorState, TorStatus, build_tor_args, locate_tor_binary, parse_tor_bootstrap_line,
};
#[cfg(unix)]
pub use tor::{build_tor_args_with_unix_socket, default_tor_unix_socket_path};
pub use tor_relay::{GuestSocket, TorRelay};
pub use trust_bundle::{
    AttestationSummary as TrustAttestationSummary, BuildPosture as TrustBuildPosture,
    FormalSpecItem, FormalVerificationCatalog, MAX_RECEIPT_FILE_BYTES, PINNED_TAURI_UPDATER_PUBKEY,
    RECEIPT_SCHEMA_VERSION, REDACTION_POLICY, ReceiptBundle, ReceiptBundleCheck,
    ReceiptEntry as TrustReceiptEntry, ReceiptId, ReceiptTime, ReceiptUsageTotals,
    SignatureSummary as TrustSignatureSummary, UsageSummary as TrustUsageSummary,
    formal_verification_catalog, mac_pretty_json, read_capped, regents_account_trust_line,
    sha256_file_hex, sha256_hex, verify_minisign_signature, verify_receipt_bundle_bytes,
    verify_receipt_bundle_file,
};
pub use vault::{
    VaultEntry, VaultEnvelope, VaultError, VaultPayload, WalletKind, WalletRecoveryVault,
    additional_authenticated_data, derive_evm_address_from_key, is_valid_evm_address,
};
