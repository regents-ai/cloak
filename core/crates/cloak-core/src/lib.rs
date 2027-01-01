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

pub mod agent_home;
pub mod agent_task;
pub mod agents;
pub mod ai_profile;
pub mod antseed_mcp;
pub mod antseed_runtime;
pub mod antseed_x402;
pub mod x402_exact;
pub mod app_platform;
pub mod approval_contract;
pub mod arkhai;
pub mod attachments;
pub mod benchmarks;
#[cfg(all(feature = "hkv-lab", debug_assertions))]
pub mod hkv_lab;
pub mod blackthorn;
pub mod boundless;
pub mod bridge;
pub mod cloud_usage;
pub mod coinbase_cli;
pub mod colony_crypto;
pub mod colony_e2e;
pub mod colony_runtime;
pub mod colony_transport;
pub mod confined_worker;
pub mod control;
pub mod conversation_export;
pub mod credentials;
pub mod darkbloom_host;
pub mod darkbloom_mcp;
pub mod diagnostics;
pub mod dolphin;
pub mod encrypted_kv_cache;
pub mod external_mcp;
pub mod fireworks;
pub mod firewall;
pub mod firewall_demo;
pub mod gguf;
pub mod gguf_scan;
pub mod gnosis_vpn;
pub mod gray;
pub mod hardware_policy;
pub mod hermes;
pub mod hyperv_guest;
#[cfg(windows)]
mod hyperv_boot_files;
pub mod imd;
pub mod integration_kit;
pub use integration_kit::{
    ApprovalBindingDraft, BoundedHttpError, DEFAULT_EVM_RPC_MAX_BYTES, DirectHttpOptions,
    EvmRpcClient, EvmRpcError, IntegrationHttp, JsonParams, McpArgs, McpErr, McpProp, McpPropKind,
    McpToolSpec, TYPED_STORE_MAX_BYTES, TxReceiptOutcome, TypedStore, abi_encode_dynamic_bytes,
    action_graph_node, addr_to_word, blocked_action_graph_node, build_mcp_tools,
    checked_micro_usd_from_f64,
    classify_tx_receipt_status, current_policy_epoch_and_hash, decode_abi_string, decode_hex_bytes,
    decode_hex_fixed, encode_call_words, encode_erc20_allowance, encode_erc20_approve,
    encode_erc20_balance_of, encode_hex_0x, evm_selector, evm_tx_explorer_url,
    extract_rpc_result_str, extract_rpc_u128,
    extract_single_rpc_str, guard_mcp_text, is_tx_hash_hex, mcp_caller_label, mcp_has_tor,
    mcp_reject_remote, mcp_resolve_tor_proxy, mcp_to_json, mint_pending_approval_binding,
    parse_hex_u128, parse_hex_u64, strip_0x, u128_to_word, u256_be_to_decimal, u64_to_word,
    verify_rpc_chain_id_map, word_to_addr, word_to_bool, word_to_u64,
};
pub mod jcs;
pub mod job_record;
pub mod knowledge_history;
pub mod linux_sandbox;
pub mod local_ai_power;
pub mod local_ai_wave2;
pub mod local_models_studio;
pub mod local_models_workflows;
pub mod malibu;
pub mod mcp_firewall;
pub mod memory_governor;
pub mod model_matrix;
pub mod models;
pub mod monerium;
pub mod neural_pii;
pub mod notebooks;
pub mod observation_receipt;
pub mod opengradient;
pub mod openrouter_credits;
pub mod orbio;
pub mod paranoid;
pub mod pearl;
pub mod permissions;
pub mod pin_updates;
pub mod predict;
pub mod prime;
pub mod privacy_guardrails;
pub mod privacy_shield;
// Keep optional private rail metadata out of the production Swift archive.
#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
pub mod private_funds_policy;
pub mod private_inbox;
pub mod projects;
pub mod poidh;
pub mod pqc_audit;
pub mod provider_catalog;
pub mod provider_registry;
pub mod rag;
pub mod regents_account;
pub mod regents_mcp;
pub mod regents_work;
pub mod remote_mcp;
pub mod route_eligibility;
pub mod library_archive;
pub mod science;
pub mod scrub_engine;
pub mod seal;
pub mod seal_exec;
pub mod secrets_broker;
pub mod security_profile;
pub mod sidecar_integrity;
pub mod shared_wallet;
pub mod siwa_identity;
pub mod skycloak;
pub mod spend_guard;
pub mod starfish;
pub mod starfish_journal;
pub mod starfish_live;
pub mod starfish_proposal;
pub mod starfish_view;
pub mod state;
pub mod storage;
pub mod surplus;
pub mod tacit_pay;
pub mod task_grant;
pub mod net_transport;
pub mod taskmarket;
pub(crate) mod taskmarket_tempo;
pub use reqwest::Client as HttpClient;
pub use net_transport::{
    PinnedHostAddrs, PinnedHttpClientOptions, SafePinnedDnsResolver, TorSocksResolver,
    is_always_blocked_metadata_host, is_explicit_loopback_host, is_non_public_ip,
    resolve_and_pin_host_addrs, validate_resolved_socket_addrs,
};
pub mod tor;
pub mod tor_relay;
pub mod trust_bundle;
pub mod ui_settings_spec;
pub mod vault;
pub mod visa;
pub mod voice;
pub mod wallet_access;
pub mod wallet_mcp;
pub(crate) mod work_http;
pub use work_http::{build_https_download_client, build_strict_loopback_client};
pub mod yukon;
pub mod yukon_ops;
#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
pub mod aztec;
pub mod zama;

pub use agent_home::{
    AgentHomeError, AgentHomeMcpContext, AuthorityCheckRequest, AuthorityDecision, CapabilityScope,
    DurableJob, ExecutionReceiptPayload, ExecutionReceiptRecord, Grant, HandoffArtifactRecord,
    HandoffCommitOutcome, JobJournal, JobState, NetworkRequirement, OperationDescriptor,
    PolicyDimensions, PolicyEpochStore, PolicySnapshot, Principal, PrincipalKind,
    ProjectContextPack, ProjectContextPackStore, Proposal, ProposalStatus, Resource, ResourceKind,
    ReversibilityClass, RiskTier, StagedHandoffPreview, VerifiedHandoffReadResult,
    VerifiedReceiptEntry, agent_home_mcp_tool_definitions, current_runtime_session_id,
    dispatch_agent_home_mcp_tool, evaluate_authority, local_ai_operation_descriptors,
};
pub use agent_task::{
    AgentStep, PiEvent, RUNNER_MAX_FRAME_BYTES, RunnerExit, RunnerRequest, RunnerStop, TaskEnd,
    TaskLines, run_task,
};
pub use approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalRevalidationError,
    ApprovalSignatureScheme, ApprovalStage, ExecutionRevalidationInput,
    NormalizedApprovalSignature, V3_REQUIRED_OPERATION_IDS, normalize_approval_signature_encoding,
    requires_approval_binding_v3, verify_approval_binding_for_execution,
};
pub use gnosis_vpn::{
    GnosisVpnActionKind, GnosisVpnActionOutcome, GnosisVpnActionRequest, GnosisVpnApprovalReview,
    GnosisVpnBinaryReport, GnosisVpnBinaryRole, GnosisVpnDaemonSnapshot, GnosisVpnDestination,
    GnosisVpnError, GnosisVpnFundingSummary, GnosisVpnJournal, GnosisVpnPostureDecision,
    GnosisVpnPostureInput, GnosisVpnProposal, GnosisVpnReachability, GnosisVpnTeardownOutcome,
    GnosisVpnWorkspaceSnapshot, collect_gnosis_vpn_pending_proposals,
    dispatch_gnosis_vpn_mcp_tool, gnosis_vpn_mcp_tool_definitions,
};
pub use coinbase_cli::{
    COINBASE_MCP_PROPOSE_TOOLS, COINBASE_MCP_READ_TOOLS, CoinbaseActionKind,
    CoinbaseAgentControls, CoinbaseAuthState, CoinbaseBalanceRow, CoinbaseOrderPreview,
    CoinbasePosture, CoinbaseProposal, CoinbaseProposalStatus, CoinbaseSpendLimitRow,
    CoinbaseWorkspaceSnapshot, coinbase_mcp_tool_definitions, collect_coinbase_pending_proposals,
    dispatch_coinbase_mcp_tool,
};
pub use zama::{
    ZAMA_MAINNET_AUDITED, ZAMA_MCP_PROPOSE_TOOLS, ZAMA_MCP_READ_TOOLS, ZamaAgentBalanceGrant,
    ZamaAgentProposal, ZamaApprovalIntent, ZamaCuratedAsset, ZamaDecryptionGrant,
    ZamaDecryptionScope, ZamaDeploymentSnapshot, ZamaDisclosureSummary, ZamaEgressDecision,
    ZamaEndpointRole, ZamaError, ZamaGrantStatus, ZamaJournal, ZamaNetwork, ZamaOperationKind,
    ZamaOperationPhase, ZamaOperationRecord, ZamaOperatorGrant, ZamaProposalStatus,
    ZamaTokenObserverPolicy, ZamaWrapperVerificationStatus, dispatch_zama_mcp_tool,
    evaluate_zama_egress, reviewed_zama_deployment, zama_mcp_tool_definitions,
};
pub use agents::{
    AgentAutoWirer, AgentError, ContextMcpWireOutcome, DetectedCodingTool, HarnessLaunchMode,
    HarnessLaunchPlan, LocalToolDetector, PrimeModelCompat, PrimeModelProfile,
    SubagentDelegationConfig, SubagentDelegationOutcome, SubagentDelegationStatus, TargetShell,
    ToolSpec, WireOutcome, WiringMode, build_harness_launch_plan,
};
pub use imd::{
    ImdMcpContext, REMOTE_MCP_IMD_PROPOSE_TOOLS, REMOTE_MCP_IMD_READ_TOOLS,
    dispatch_imd_mcp_tool, imd_mcp_tool_definitions,
};
pub use antseed_mcp::{
    ANTSEED_MCP_PROPOSE_TOOLS, ANTSEED_MCP_READ_TOOLS, AntseedAgentJournal, AntseedAgentProposal,
    AntseedJobAllowanceRecord, AntseedOperationalHealthSnapshot, antseed_mcp_tool_definitions,
    collect_antseed_pending_proposals, dispatch_antseed_mcp_tool,
};
pub use visa::{
    VISA_MCP_PROPOSE_TOOLS, VISA_MCP_READ_TOOLS, VisaProposal, collect_visa_pending_proposals,
    dispatch_visa_mcp_tool, visa_mcp_tool_definitions,
};
pub use app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DEFAULT_JOURNAL_MAX_BYTES, DisclosureGuardVerdict, DomainGrant,
    DomainMcpCallContext, DomainMcpDescriptor, EgressDecision, EgressTransport, MAX_GUARD_FINDINGS,
    MalibuHostJournal, MalibuHostProposal, OwnerOnlyJournal, PendingProposalItem,
    PendingProposalStatus, PendingProposalsSnapshot, SavedRecordDrift, TwoStepApprovalDigests,
    all_domain_mcp_tool_definitions, collect_pending_proposals, compute_posture_hash,
    dispatch_domain_mcp_tool_sync, domain_catalog_json, domain_mcp_registry,
    domain_needs_private_corpus, evaluate_egress_policy, evaluate_egress_policy_with_proxy,
    find_domain_for_tool, guard_untrusted_text, is_registered_remote_safe_tool,
    malibu_mcp_tool_definitions, mint_two_step_jcs_digests, read_bounded_json,
    reconcile_saved_record_digest, reject_symlink_path, sanitize_shell_comment,
    validate_remote_domain_mcp_call,
};
pub use malibu::{
    MALIBU_API_BASE, MALIBU_API_ORIGIN, MALIBU_DEFAULT_MODEL, MALIBU_GITHUB_KEY_START_URL,
    MALIBU_HOST_PORTAL_URL, MALIBU_MODEL_STATS_URL, MALIBU_MODELS_URL, MALIBU_STATUS_URL,
    MalibuAgentRoutePlan, MalibuDisclosureFacts, MalibuFreeAccess, MalibuHarnessRecipe,
    MalibuMergedModel, MalibuPoolCounts, MalibuPoolSnapshot, MalibuRoutePlanInput,
    build_malibu_agent_route_plan, check_malibu_model_ready, evaluate_disclosures_for_model,
    fetch_malibu_pool_snapshot, load_cached_malibu_pool_snapshot, parse_malibu_pool_snapshot,
    save_cached_malibu_pool_snapshot, validate_explicit_malibu_model_id,
};
pub use remote_mcp::{
    CLOAK_SESSION_AFFINITY_HEADER, CLOAK_TASK_ID_HEADER, REMOTE_MCP_ARKHAI_PROPOSE_TOOLS,
    REMOTE_MCP_ARKHAI_READ_TOOLS, REMOTE_MCP_CONTEXT_TOOLS,
    REMOTE_MCP_NOTEBOOK_PROPOSE_TOOLS, REMOTE_MCP_NOTEBOOK_READ_TOOLS,
    REMOTE_MCP_SCIENCE_PROPOSE_TOOLS, REMOTE_MCP_SCIENCE_READ_TOOLS,
    REMOTE_MCP_TASKMARKET_PROPOSE_TOOLS, REMOTE_MCP_TASKMARKET_READ_TOOLS, REMOTE_MCP_TOKEN_PREFIX,
    RemoteMcpCreateOutcome, RemoteMcpLeaseOptions, RemoteMcpLeaseSummary, RemoteMcpStatus,
    RemoteMcpValidated, create_remote_mcp_lease, forward_mcp_jsonrpc_http, is_https_url,
    is_remote_mcp_safe_tool, record_remote_mcp_call, redact_remote_mcp_json_secrets_strict,
    remote_mcp_status, revoke_remote_mcp_lease, validate_remote_mcp_token,
};
pub use arkhai::*;
pub use notebooks::{
    HUB_EXCLUDED_PATTERNS, HubConflictChoice, HubDisclosurePreview, HubExclusiveEditorLock,
    HubSyncPrecondition, MARIMO_SANDBOX_HONESTY_NOTICE, MAX_HUB_EXTERNAL_JWT_TTL_SECS,
    MarimoExportFormat, MarimoHubConfig, MarimoServerLaunchSpec, NotebookAgentPolicyPreset,
    NotebookCell, NotebookCellType, NotebookConsumerOrigin, NotebookDocument,
    NotebookExecutionRecord, NotebookExportOutcome, NotebookFileGrant, NotebookFormat,
    NotebookLibrarySnapshot, NotebookMcpContext, NotebookNetworkPolicy, NotebookPermission,
    NotebookProvenance, NotebookPublishProposal, NotebookPublishStatus, NotebookRuntimeKind,
    NotebookRuntimePackManifest, NotebookService, NotebookTemplateInfo, NotebookTemplateKind,
    NotebookTrustLevel, PINNED_MARIMO_VERSION, PINNED_PYTHON_VERSION, ProposedCellEdit,
    WasmCompatibilityReport, build_hub_disclosure_preview, build_pep723_header,
    check_wasm_compatibility, clear_hub_token, compute_capability_fingerprint, configure_hub,
    dispatch_notebook_mcp_tool_with_context, dispatch_notebooks_action, ensure_hub_egress_allowed,
    evaluate_hub_sync_precondition, import_ipynb_bytes, import_python_script_bytes,
    is_hub_excluded_path, load_hub_config, notebook_mcp_tool_definitions,
    notebook_template_catalog, render_marimo_source, trust_allows_runtime,
    validate_self_hosted_hub_url,
};
pub use science::{
    BioAdapter, BioLaunchListing, BioResearchRequest, BiosResearchMode, BiosResearchResult,
    COMPILED_SCIENCE_CONTRACTS, CachedReadOnlyBioAdapter, ContractManifestEntry, DisclosurePreview,
    EvidenceState, FileVisibility, LEGACY_OPENLABS_HOST, LEGAL_OWNERSHIP_WARNING, LabFileEntry,
    LabFileRevision, LabProvenanceRecord, LabRoleAssignment, LegalRightsNotice,
    LiteratureQueryKind, MAX_REMOTE_SCIENCE_INLINE_BYTES, MOLECULE_LOCAL_CONFIDENTIAL_LABEL,
    MOLECULE_PRIVATE_ENCRYPTED_LABEL, MOLECULE_PRIVATE_UNENCRYPTED_LABEL, MOLECULE_PUBLIC_LABEL,
    MoleculeEnvelope, MoleculeLab, MoleculeRole, MoleculeTokenizationInspection, OPENLABS_HOST,
    OPENLABS_ORIGIN, OnchainIpState, OpenLabsPostDraft, OpenLabsProject,
    RIGHTS_INTERPRETATION_NOT_COMPUTED, ScienceActionPolicy, ScienceController, ScienceError,
    ScienceIdentityKind, ScienceIdentityStatus, ScienceMcpContext, ScienceNetworkGate,
    ScienceOpJournal, ScienceOpKind, ScienceOpPhase, ScienceOperation, ScienceOutcomeTrack,
    SciencePaymentBinding, SciencePrivacyProfile, ScienceRuntimeConfig, ScienceWorkspaceSnapshot,
    StagedSciencePayload, UnverifiedProtocolEnvelope, authorize_science_payment_quote,
    baseline_lab_files, baseline_launch_listings, baseline_molecule_labs,
    baseline_openlabs_catalog, baseline_tokenization_inspections,
    build_research_disclosure_preview, dispatch_science_action,
    dispatch_science_mcp_tool_with_context, is_legacy_openlabs_url, is_safe_bio_browser_url,
    openlabs_draft_needs_destination_review, openlabs_op_is_verified, reject_any_symlink_in_path,
    sanitize_mcp_json,
    science_mcp_tool_definitions, stage_science_payload,
    to_eip55_checksum as science_eip55_checksum, validate_openlabs_browser_url,
    validate_scientific_safety_request, verify_manifest_contract,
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
    wire_hermes_context_mcp, wired_hermes_api_key, wired_hermes_api_key_for_profile,
};
pub use attachments::{
    PdfPages, extract_docx_text, extract_odt_text, extract_rtf_text, inspect_image_attachment,
    read_pdf_pages,
};
pub use benchmarks::{
    BENCH_HUB_URL, BENCH_MAX_CANONICAL_PAYLOAD_BYTES, BENCH_SCHEMA, BENCH_SIGNING_DOMAIN_PREFIX,
    BENCH_TRUST_BOUNDARIES_URL, BenchAttribution, BenchEnvelope, BenchError, BenchHardware,
    BenchMetrics, BenchModel, BenchPayload, BenchProgress, BenchRunConfig, BenchRuntime,
    BenchSignature, BenchStore, BenchSubmissionReceipt, BenchSuite, BenchSuiteKind,
    BenchTurnSummary, BenchVerification, DEFAULT_BENCH_API_URL, MAX_NON_STREAMING_RESPONSE_BYTES,
    SPEED_MEM_DIGEST_INPUT, SPEED_MEM_PROMPT, SPEED_MEM_SUITE_ID, SPEED_MEM_SUITE_VERSION,
    StoredBenchReceipt, TOOL_CALL_CASES, TOOL_CALL_DIGEST_INPUT, TOOL_CALL_SUITE_ID,
    TOOL_CALL_SUITE_VERSION, ToolCallBenchCase, ToolCallInvocation, ToolCallResponse,
    canonical_payload_json, chat_completions_url, check_string_safety, check_submission_allowed,
    chip_family_from, ensure_signing_key_public_b64, extract_server_error_message,
    finalize_mock_run, is_strict_loopback_bench_url, load_or_create_signing_key,
    load_or_create_signing_key_at, machine_slug_for, parse_stream_turn, run_benchmark, run_benchmark_with_progress,
    score_tool_call_response, sign_payload, sign_payload_at_key_path, sign_payload_with_key,
    submission_endpoint_url, submit_envelope, submit_envelope_with_agent, suite_request_bodies,
    validate_payload, validate_strict_json_object, verify_envelope,
};
pub use dolphin::{
    DOLPHIN_API_BASE, DOLPHIN_DEFAULT_MODEL, DOLPHIN_METRICS_MODELS_URL, DOLPHIN_METRICS_STATS_URL,
    DolphinModelMetric, DolphinPoolStats, format_dolphin_pool_detail, parse_dolphin_models_metrics,
    parse_dolphin_pool_stats,
};
pub use fireworks::{
    FIREWORKS_CONSOLE_URL, FIREWORKS_DEFAULT_MODEL, FIREWORKS_DEFAULT_US_MODEL,
    FIREWORKS_GLOBAL_API_BASE, FIREWORKS_TRUST_CENTER_URL, FIREWORKS_US_API_BASE,
    FIREWORKS_ZDR_POLICY_URL, FireworksResidency, is_fireworks_first_party_model,
    resolve_fireworks_model_for_residency,
};
pub use gray::{
    GRAY_ACTIVITY_CONSOLE_URL, GRAY_ANTHROPIC_BASE, GRAY_API_BASE, GRAY_API_ORIGIN,
    GRAY_BRAND_MARK_SVG_PATH, GRAY_CATALOG_URL, GRAY_CONSOLE_ORIGIN, GRAY_CREDITS_CONSOLE_URL,
    GRAY_DEFAULT_MODEL, GRAY_DOCS_URL, GRAY_GCREDIT_CONTRACT, GRAY_GEMINI_BASE,
    GRAY_INCIDENTS_CONSOLE_URL, GRAY_INCIDENTS_URL, GRAY_KEY_URL, GRAY_KEYS_CONSOLE_URL,
    GRAY_LANE_VERIFY_URL, GRAY_LANE_VERIFY_VERSION, GRAY_MEGAETH_CHAIN_ID,
    GRAY_MEGAETH_USDM_ADDRESS, GRAY_MODELS_CONSOLE_URL, GRAY_MODELS_URL, GRAY_PROVIDE_SETUP_URL,
    GRAY_PROVIDER_GUIDE_URL, GRAY_PROVIDER_STANDARD_URL, GrayAcceptedClient, GrayAgentRoutePlan,
    GrayCatalogModel, GrayCatalogSnapshot, GrayChatAdmissionRequest, GrayClauseCheck,
    GrayDisclosureFacts, GrayEndpointMetadata, GrayEndpointProbeResult,
    GrayEndpointValidationInput, GrayEndpointValidationReport, GrayHarnessRecipe,
    GrayIncidentSummary, GrayKeyStatus, GrayMatchedSelfRoute, GrayModelPricing,
    GrayOfferAvailability, GrayProviderAuthHeader, GrayProviderOffer, GrayProviderProtocol,
    GrayRoutePlanInput, GrayRoutingHeaderConfig, GrayRoutingMode, build_gray_agent_route_plan,
    contains_gray_secret, fetch_gray_catalog_snapshot, fetch_gray_key_status, find_routes_for_ref,
    is_gray_v1_model_chat_compatible, is_valid_gray_ref_hex, load_cached_gray_catalog_snapshot,
    max_supplier_microusd_per_million, parse_gray_catalog_snapshot, probe_gray_provider_endpoint,
    save_cached_gray_catalog_snapshot, validate_gray_chat_admission,
    validate_gray_provider_endpoint,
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
pub use external_mcp::{
    EXTERNAL_MCP_DEFAULT_TIMEOUT_SECS, EXTERNAL_MCP_MAX_PAYLOAD_BYTES,
    EXTERNAL_MCP_MAX_SERVERS, EXTERNAL_MCP_MAX_STORE_BYTES, EXTERNAL_MCP_SECRETS_FILE,
    EXTERNAL_MCP_STORE_FILE, EXTERNAL_MCP_TOOL_PREFIX, ExternalMcpCallResult, ExternalMcpClient,
    ExternalMcpError, ExternalMcpImportedEntry, ExternalMcpPolicyDecision, ExternalMcpPolicyMode,
    ExternalMcpPosture, ExternalMcpPostureDecision, ExternalMcpSecretMap, ExternalMcpServerConfig,
    ExternalMcpToolInfo, ExternalMcpTraceStep, ExternalMcpTransport, MCP_PROTOCOL_VERSION,
    PopularMcpTemplate,
    build_scrubbed_stdio_env, evaluate_external_mcp_posture, format_external_mcp_tool_name,
    is_blocked_stdio_env_key, load_external_mcp_configs_readonly,
    load_external_mcp_secrets_readonly, mutate_external_mcp_configs, parse_external_mcp_tool_name,
    parse_mcp_json_import, popular_mcp_catalog, remove_external_mcp_secrets, sanitize_server_id,
    save_external_mcp_secrets, validate_external_mcp_url, validate_server_config_for_save,
    validate_stdio_command,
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
    CompatibilityVerdict, ConnectedAppModelSpec, ContainerFormat, DEFAULT_SMOKE_TIMEOUT_SECS,
    DistributionTrustStatus, EstimatedMemoryRange, EvaluationCheckResult, EvaluationRun,
    ExecutionProfile, FOLLOWUP_RANGE_BYTES, HF_GATED_NOTICE, HF_PRIVACY_NOTICE, HfGgufCandidate,
    HfInspectConfig, HfMlxInspection, HfRepoInspection, HfSearchHit, HfSearchResponse,
    INITIAL_RANGE_BYTES, MAX_REMOTE_INSPECT_BYTES, MAX_REMOTE_RANGE_REQUESTS, MeasurementValidity,
    MlxSnapshotMetadata, ModelArtifact, PINNED_VERIFIED_BADGE, PhaseTimestampSummary,
    PinnedArtifactStore, PinnedArtifactStoreData, PrefixCacheMode, REMOTE_INSPECT_TIMEOUT_SECS,
    RangeFetcher, RangeInspectStats, RangeResponse, RemoteRangeError, SmokeCheckRequest,
    SpeculativeCapability, SpeculativeMode, SpeculativePrecedenceInput, StudioError, TensorEncoding, VerifierPolicy,
    all_required_files_hashed, classify_gguf_compatibility, classify_mlx_compatibility,
    detect_split_gguf_shard, estimate_gguf_memory_range, estimate_mlx_memory_range,
    inspect_hf_gguf_repo, inspect_hf_mlx_repo, inspect_local_gguf_file, inspect_local_mlx_dir,
    inspect_remote_gguf_with_fetcher, is_apple_silicon_host, is_auxiliary_gguf_path,
    is_mmproj_gguf_path, is_runnable_gguf_weight_path, is_strict_loopback_endpoint,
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
    validate_lookup_city_temp_tool_call,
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
    prune_request_for_lean_local, rank_gguf_candidates_pareto, render_mlx_lora_config_yaml,
    resolve_local_grounding, strip_leaked_tool_markup,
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
    lora_job_config_path, parse_mlx_lora_metric_line, plan_routine_execution,
    qualify_speculative_loopback, restore_encrypted_kv_slot, save_encrypted_kv_slot,
    scan_adoptable_local_weights, validate_speculative_pair,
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
    AcquireAuxiliaryPlan, AcquireHeavyPlan, AcquireWorkLeasePlan, ActiveWorkLeaseInfo,
    AdmissionDenied, AuxiliaryRuntimeKind, CancellationPhase, DEFAULT_AUXILIARY_IDLE_TIMEOUT,
    DEFAULT_DECISION_IDLE_TIMEOUT, DEFAULT_HEAVY_IDLE_TIMEOUT,
    DEFAULT_SIDECAR_PROVER_IDLE_TIMEOUT, DEFAULT_WEBVIEW_HIBERNATE_DELAY,
    EvictedAuxiliaryReservation, EvictedModelReservation, HeavyModelKind, LeasePriority,
    LoadedHeavySlotInfo, MemoryGovernor, MemoryGovernorSnapshot, MemoryPressureLevel,
    Preemptibility, WorkLeaseKind, WorkPreemptionTarget, autofit_context_tokens,
    classify_linux_cgroup_events, classify_linux_meminfo, classify_linux_psi, max_memory_pressure,
    moe_offload_override_arg, physical_usable_budget_bytes, probe_linux_memory_pressure,
};
pub use models::{
    AdapterSpec, AdapterStatus, CatalogCategory, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL,
    DeleteModelOutcome, DownloadOutcome, DownloadResumeToken, DrafterSpec, GLIMMER_Q4_MIN_RAM_GIB,
    GpuBackend, InstalledModelStatus, MIN_FRONTIER_LLAMA_BUILD, MISTRAL_5_NEMOCHONK_MXFP4,
    MISTRAL_5_NEMOCHONK_UD_Q4, MUSE_GLIMMER_15, MUSE_GLIMMER_15_COMPACT,
    MUSE_GLIMMER_15_ORA_2_5BPW, MUSE_GLIMMER_15_ORA_3_1BPW, MUSE_GLIMMER_15_Q4_XL,
    MUSE_GLIMMER_15_UNCENSORED_IQ4_XS, MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
    ModelDownloadProgress, ModelError, ModelEvictionOwnershipRegistry, ModelFileSpec,
    ModelOwnerKind, ModelRole, ModelUpdateInfo, NEMOCHONK_MIN_RAM_GIB,
    PARALLEL_DOWNLOAD_STREAMS, PARALLEL_DOWNLOAD_THRESHOLD_BYTES, QWEN4_35B_BASEQUANT_V1,
    QWEN4_BASEQUANT_MIN_RAM_GIB, RewordingModelSpec,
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
pub use monerium::{
    BeginMoneriumExecutionInput, ClearSignPreviewInput, DEFAULT_PRODUCTION_DAILY_LIMIT_CENTS,
    DEFAULT_SANDBOX_DAILY_LIMIT_CENTS, MONERIUM_API_V2_ACCEPT, MONERIUM_CLOAK_REDIRECT_URI,
    MONERIUM_CONFIG_SCHEMA_VERSION, MONERIUM_LOOPBACK_CALLBACK_PORT, MONERIUM_LOOPBACK_REDIRECT_URI,
    MONERIUM_MCP_PROPOSE_TOOLS, MONERIUM_MCP_READ_TOOLS, MONERIUM_OWNERSHIP_MESSAGE,
    MONERIUM_PRODUCTION_API_BASE, MONERIUM_PRODUCTION_CLIENT_ID_ENV, MONERIUM_SANDBOX_API_BASE,
    MONERIUM_SANDBOX_CLIENT_ID_ENV, MoneriumAccountKind, MoneriumAccountingLedger,
    MoneriumAuthContext, MoneriumBalance, MoneriumCallPosture, MoneriumChain,
    MoneriumClearSignField, MoneriumClearSignPreview, MoneriumClient, MoneriumConfig,
    MoneriumCounterpart, MoneriumCounterpartDetails, MoneriumCounterpartIdentifier,
    MoneriumDailySpendSummary, MoneriumEgressDecision, MoneriumEnvironment, MoneriumError,
    MoneriumIban, MoneriumJournal, MoneriumOAuthStart, MoneriumOrder, MoneriumOrderDraft,
    MoneriumOrderIntent, MoneriumOrderKind, MoneriumOrderPhase, MoneriumOrderState,
    MoneriumPreparedOrder, MoneriumProfileSummary, MoneriumProposalStatus, MoneriumRecipientKind,
    MoneriumRiskFlag, MoneriumRiskSeverity, MoneriumSessionStatus, MoneriumSiweChallenge,
    MoneriumSyncSnapshot, PrepareRedeemOrderInput, StartOAuthRequest, SubmitRedeemOrderRequest,
    begin_verified_monerium_execution, build_clear_sign_preview, build_counterpart_details_json,
    build_eip4361_siwe_message, build_place_order_message, clear_monerium_display_history,
    collect_monerium_pending_proposals, default_monerium_accounting_path,
    default_monerium_config_path, default_monerium_journal_path, dismiss_monerium_draft,
    dispatch_monerium_mcp_tool, eip191_message_digest_bytes, eip191_message_digest_hex,
    env_or_bundled_monerium_client_id, evaluate_monerium_egress, finalize_monerium_execution,
    format_eur_cents, format_iban_display, is_ambiguous_http_status,
    load_monerium_accounting_read_only, load_monerium_config_read_only,
    load_monerium_journal_read_only, monerium_mcp_tool_definitions, parse_eur_to_cents,
    prepare_monerium_redeem_order, reconcile_monerium_interrupted_on_startup,
    record_monerium_sync_snapshot, resolve_recipient_country, resolved_monerium_client_id,
    save_monerium_client_id, save_monerium_use_tor, update_monerium_daily_limit,
    validate_and_normalize_iban, validate_evm_address, validate_monerium_api_url,
    validate_monerium_client_id, verify_eoa_eip191_signature,
};
pub use neural_pii::{
    DEVELOPER_ALLOW_LIST, NeuralDetectionError, NeuralPiiManager, NeuralPiiStatus,
    NeuralPiiStatusSnapshot, NeuralSpan, NeuralSpanDetector, TRACKED_LABELS, alias_kind,
};
pub use observation_receipt::{
    AttributionCohortPolicy, BoundedUsageRecord, DEFAULT_COVERAGE_CAVEAT,
    DEFAULT_RETENTION_CAVEAT, DEFAULT_SCRUBBING_LIMITATION_NOTE, HardwareProbeEvidence,
    OBSERVATION_RECEIPT_SCHEMA_VERSION, ObservationReceiptV2, RecordingCoverage,
    SanitizedMediaExportReport, ScrubbingObservation, UsageProvenance, VerifiedExecutionEvidence,
};
pub use orbio::{
    AMBIGUOUS_CHARGE_NOTICE, DEFAULT_ORBIO_CLIENT_ID, DEFAULT_ORBIO_SCOPES,
    ORBIO_ALLOWED_REDIRECT_URIS, ORBIO_ANTHROPIC_BASE, ORBIO_API_ORIGIN, ORBIO_API_V1_BASE,
    ORBIO_INCOGNITO_PACKAGE_VERSION, ORBIO_INCOGNITO_TARBALL_SHA512, ORBIO_ISSUER,
    ORBIO_LOOPBACK_CALLBACK_PORT, ORBIO_LOOPBACK_REDIRECT_URI, ORBIO_MAC_DEV_REDIRECT_URI,
    ORBIO_MAC_REDIRECT_URI, ORBIO_SCOPE_INFRA, ORBIO_SCOPE_SOCIAL, ORBIO_SCOPE_TOOLS,
    OrbioAccountKeyInfo, OrbioConnectionState, OrbioConnectionStatus, OrbioError,
    OrbioEvidenceScope, OrbioGatewayModel, OrbioGatewayPricing, OrbioInfraCallRequest,
    OrbioInfraCallResult, OrbioInfraToolSpec, OrbioPendingOAuth, OrbioPrivateModel,
    OrbioPrivateTextRequest, OrbioPrivateTextResult, OrbioProgressStage, OrbioServingProvider,
    OrbioSuiteStatus, OrbioToolCallRequest, OrbioToolCallResult, OrbioToolSpec,
    OrbioVerificationOutcome, OrbioVerificationReceipt,
    broker::{OrbioBrokerClass, OrbioBrokerTraceEntry, OrbioNetworkBroker, WorkerHttpRequest, WorkerHttpResponse},
    oauth::OrbioOAuthManager,
    policy::{trust_scope_for, validate_incognito_openai_compat_request, verify_worker_evidence_payload},
    service::{
        OrbioService, estimate_gateway_max_cost_micro_usd, parse_gateway_max_mtok_pricing,
        parse_gateway_models, validate_gateway_request_against_model,
    },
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
pub use pin_updates::{
    AcceptedMeasurementLogEntry, MeasurementEntry, PinBundleMetadata, PinUpdateError,
    PinUpdateState, validate_and_apply_pin_update,
};
pub use route_eligibility::{
    AttestationScope, PlaintextBoundary, RetentionBasis, RetryPhase, RouteCandidate,
    RouteEligibilityDecision, RouteRequirements, evaluate_route_eligibility, select_failover_route,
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
pub use regents_mcp::{
    REGENTS_MCP_PROPOSE_TOOLS, REGENTS_MCP_READ_TOOLS, RegentsLeakScan, RegentsMcpContext,
    RegentsMcpProposal, collect_regents_pending_proposals, dispatch_regents_mcp_tool,
    regents_mcp_tool_definitions, regents_proposals_path,
};
pub use scrub_engine::{GitHookInstallResult, ScrubEngine, ScrubError, ScrubSecretHit, ScrubTextResult};
pub use secrets_broker::{
    KeySetting as SecretsBrokerKeySetting, SecretsBroker, SecretsBrokerApprovalSnapshot,
    SecretsBrokerAuditEntry, SecretsBrokerKnownHost, SecretsBrokerPolicy,
};
pub use blackthorn::{
    BLACKTHORN_CLI_DOWNLOAD_BASE, BLACKTHORN_CVM_DOCS_URL, BLACKTHORN_CVM_MAX_CONTEXT_TOKENS,
    BLACKTHORN_DEFAULT_CVM_MODEL, BLACKTHORN_DEFAULT_MODEL, BLACKTHORN_DEFAULT_PORT,
    BLACKTHORN_DIRECT_CVM_BASE_URL, BLACKTHORN_DOCS_URL, BLACKTHORN_GATEWAY_ATTESTATION_URL,
    BLACKTHORN_HOST, BLACKTHORN_MAX_CONTEXT_TOKENS, BLACKTHORN_MCP_READ_TOOLS, BLACKTHORN_MCP_TOOLS,
    BLACKTHORN_PINNED_MPC_PARTIES, BLACKTHORN_POLICY_URL, BLACKTHORN_PORTAL_URL,
    BLACKTHORN_TRANSPARENCY_REPO_URL, BlackthornAttestationBundle, BlackthornBridgeProbe,
    BlackthornCliInfo, BlackthornCliVerifyReport, BlackthornConfig, BlackthornConnectionMode,
    BlackthornError, BlackthornGatewayAttestationSummary, BlackthornMcpDispatchContext,
    BlackthornModelSpec, BlackthornPersistedState, BlackthornPolicySummary, BlackthornReceiptRecord,
    BlackthornSpendLedger, BlackthornSpendSummary, BlackthornTransparencyStatement,
    BlackthornVerifyCheck, VerifiedSigstoreBundle, apply_blackthorn_connection_mode,
    blackthorn_active_spend_summary, blackthorn_bridge_base_url, blackthorn_cli_platform_asset,
    blackthorn_mcp_tool_definitions, clear_blackthorn_receipts_preserving_spend,
    compute_policy_sha256, detect_blackthorn_cli, detect_blackthorn_cli_in,
    dispatch_blackthorn_mcp_tool, enforce_blackthorn_network_allowed,
    evaluate_blackthorn_readiness, fetch_and_verify_blackthorn_attestation,
    has_stored_blackthorn_api_key, install_blackthorn_cli, is_blackthorn_cvm_model,
    is_blackthorn_sealed_model, is_full_sigstore_bundle, known_blackthorn_models,
    load_blackthorn_state, managed_blackthorn_cli_path, mutate_blackthorn_state,
    parse_blackthorn_cli_verify_json, parse_blackthorn_cli_verify_report, parse_gateway_policy,
    probe_blackthorn_bridge, probe_blackthorn_direct_cvm, record_blackthorn_cvm_probe,
    record_blackthorn_receipt, run_blackthorn_cli_verify, run_blackthorn_cli_verify_in,
    sanitize_blackthorn_chat_body, sanitize_blackthorn_chat_body_for_mode, save_blackthorn_state,
    validate_blackthorn_bridge_url, validate_blackthorn_direct_cvm_url, validate_blackthorn_port,
    validate_blackthorn_url_for_mode, verify_policy_against_transparency, verify_sigstore_bundle,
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
    NoopSpendSink, PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger,
    SpendPolicy, SpendQuote, SpendReceipt, SpendReceiptStatus, SpendRejection, SpendSink,
    SpendSnapshot, export_spend_receipts_csv, export_spend_receipts_json, format_diem,
    format_micro_usd, parse_usd_to_micro, summarize_spend_receipts,
};
pub use state::{
    ActivityEntryDto, CURRENT_ANON_FUNDS_TERMS_VERSION, CURRENT_WALLET_TERMS_VERSION,
    ChatTurnRequest,
    ChatTurnResponse, CloakConfig, ConnectedAppDto, ConnectedAppPolicy, ConnectedAppRecord,
    CreatedAppResponse, DEFAULT_DOOR_PORT, DoorConnectionCheck, FirewallRulePatch, FreeMemory,
    ParanoidSavedPosture, ProofFreshness, ResponseEffort, ScrubPreviewResult, SmartPrivatePreset,
    SpendPolicyDto, SpendPolicyPatch, VenicePays, VeniceTopUpGuard, constant_time_eq,
    generate_app_api_key, hash_api_key, sha256,
};
pub use storage::{
    FINANCIAL_STATE_REL_PATHS, NON_FINANCIAL_DATA_REL_PATHS, PathKeyedCache, ProcessJobObject,
    SecretBacking, SecretBackingStatus, SecretStore, StorageError, append_owner_only_line,
    command_line, configure_child_death_signal, default_config_dir, default_data_dir,
    default_runtime_dir, file_stamp, make_owner_only_dir, purge_non_financial_app_data,
    set_owner_only_file_permissions, spawn_managed_child, user_home_dir, with_file_lock,
    worker_sandbox_posture_summary, write_owner_only_atomically,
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
    IntegrationDescriptor, IntegrationSphere, ModelStyleTag,
    PaymentVisibility, PlaintextAccess, PlatformSupport, PrivacyFactMatrix, PrivacyTagMeta,
    ProtocolFamily, ProviderAuthType, ProviderDefinition, ProviderId, ProviderOverlayEntry,
    ProviderPrivacyModeSpec, ProviderRegistry, ProviderTaxonomySpec, RegistryError,
    RetentionPolicyKind, RetentionPolicyRecord, RuntimePrivacyContext, SignedCatalogOverlay,
    TorSupportPolicy, VerificationStatus, provider_matches_gallery_filters, provider_matches_tags,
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
    BOUNDLESS_X402_API_HOST, BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH,
    BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD, SURPLUS_ALLOWED_REQUEST_HEADERS, SURPLUS_API_HOST,
    SURPLUS_API_ORIGIN, SURPLUS_BASE_CHAIN_ID, SURPLUS_BASE_NETWORK,
    SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX, SURPLUS_BASE_USDC, SURPLUS_CATALOG_MAX_AGE_SECS,
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD,
    SURPLUS_MAX_TIMEOUT_SECONDS, SURPLUS_MIN_TIMEOUT_SECONDS, SURPLUS_PERMIT2_CONTRACT,
    SURPLUS_ROUTE_PROBE_MAX_MICRO_USD, SURPLUS_ROUTE_PROBE_MAX_TOKENS, SURPLUS_UPTO_PERMIT2_PROXY,
    SURPLUS_USDC_TOKEN_NAME, SURPLUS_USDC_TOKEN_VERSION, SurplusCatalogModel, SurplusChatPolicy,
    SurplusEip3009Transfer, SurplusError, SurplusPaymentGuard, SurplusPaymentGuardResolution,
    SurplusPaymentResponse, SurplusPaymentScheme, SurplusPermit2Status, SurplusPermit2Transfer,
    SurplusPrivacyLevel, SurplusProviderCatalog, SurplusRouteObjective, SurplusRouteProbeResult,
    SurplusTurnReceipt, SurplusUpstreamProvider, SurplusX402Terms, base_permit2_domain_separator,
    base_usdc_domain_separator, build_boundless_x402_headers, build_surplus_chat_headers,
    build_surplus_model_id, decimal_uint256_from_bytes, eip3009_signing_digest,
    encode_exact_payment_signature_header, encode_permit2_payment_signature_header,
    filter_surplus_request_headers, is_allowed_boundless_x402_url, is_allowed_surplus_url,
    parse_decimal_uint256_be, permit2_signing_digest, permit2_witness_transfer_digest,
    recover_eth_signer, sign_base_permit2_digest, sign_eip3009_exact, sign_permit2_upto,
    surplus_chat_completions_path, validate_permit2_approval_cap,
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
    FINISH_UPLOAD_MAX_SIZE_BYTES, FinishUploadRequest, FinishUploadResponse, FinishUploadStatus,
    HEADER_CALLER_ADDRESS, HEADER_CALLER_SIGNATURE, HEADER_IDEMPOTENCY_KEY, HEADER_LEGAL_RECEIPT,
    HEADER_PAYMENT_RECEIPT, HEADER_PAYMENT_RESPONSE, HEADER_PAYMENT_SIGNATURE,
    HireRefundStatus, HireUndeliveredStake, HireUndeliveredState, IndexerGapCheck,
    ActionBlocker, ActionBlockerSeverity, ActionGraphInput, ActionGraphReport, GoalReadiness,
    HOLDOUT_EXECUTION_BOUNDARY, HoldoutCheckItem, HoldoutCheckResult, HoldoutCheckSpec,
    HoldoutEvalReport, HoldoutSuiteSummary, IntentStatusRecord, IsolatedWorkspace,
    LOCAL_DISCLOSURE_ADVISORY_DISCLAIMER, LegalBundleInfo, LegalChallenge, LegalDocumentSection,
    LegalPolicyLink, LegalStatusSummary, LoraFlywheelCandidate, LoraFlywheelPrepReport,
    MAX_REMOTE_INLINE_BYTES, ManifestResponse, MarketEvent, MetadataScrubReport,
    ModelRecommendation, ModelTrackRecord, NetworkGateStatus, NormalizedActionQueueEntry,
    OpKind, OpPhase, OutcomeTrack,
    PUBLIC_TASK_VISIBILITY_WARNING, PaymentChallenge, PaymentRail, PaymentSigner,
    PendingActionKind, PlaybookMemorySearchResult, PrepareOpRequest, PrivateHoldoutSuite,
    ProjectAuthority, PromoteAdapterRequest, PromotedCategoryAdapter, QuarantinedSubmissionFile,
    QuarantinedSubmissionReport, RECONCILING_USER_MESSAGE, RECORDING_PENDING_USER_MESSAGE,
    RecordDeadEndInput, RecordOutcomeRequest, RelayBasePermitReceipt, RichTaskDetail,
    RichTaskSummary, ScopedEventCursor, ScoutMatchAlert, SettlementTermsSummary,
    SignedPaymentCredential, StagedArtifact, SwarmChainSwitches, TASKMARKET_BASE_CHAIN_ID,
    TASKMARKET_BASE_SEPOLIA_USDC, TASKMARKET_BASE_USDC, TASKMARKET_DEFAULT_BASE_URL,
    TASKMARKET_NETWORKS, TASKMARKET_PROD_BASE_URL, TASKMARKET_TEMPO_CHAIN_ID,
    TASKMARKET_TEMPO_OUSD, TASKMARKET_TEMPO_TEST_CHAIN_ID, TASKMARKET_TEST_CHAIN_ID,
    TASKMARKET_TESTNET_BASE_URL, TaskCheckSpec, TaskFilter, TaskMarginBudget, TaskMarginCheck,
    TaskPlaybookEntry, TaskRequestDraft, TaskmarketAdapter, TaskmarketApiError,
    TaskmarketCapabilities, TaskmarketConfig, TaskmarketConfigPatch, TaskmarketController,
    TaskmarketError, TaskmarketErrorClass, TaskmarketGrant, TaskmarketHealthSummary,
    TaskmarketJournal, TaskmarketMcpContext, TaskmarketNetworkSpec, TaskmarketOperation,
    TaskmarketSnapshot,
    TaskmarketWalletStatus, UNTRUSTED_SUBMISSION_WARNING, UploadUrlRequest, UploadUrlResponse,
    VALID_ARTIFACT_ROLES, VerificationLevel, WalletBalanceSummary, WalletIdentity, WithdrawalPin,
    WorkerTaskContext, WriteOutcome, apply_clean_room_reintegration, assess_eligibility,
    assess_eligibility_with_unlock, bind_clean_room_ids, bind_holdout_suite_task_id, build_create_task_body,
    build_isolated_http_client, build_isolated_tor_proxy_url, build_presigned_put_headers,
    canonical_base_url_for_chain, canonical_read_auth_message, canonical_set_withdrawal_v2_message,
    canonical_submit_from_keys_message, canonical_upload_sign_message, check_task_margin_budget,
    classify_economy_turn, collect_private_corpus_from_data_dir,
    companion_resolve_taskmarket_approval, companion_resolve_taskmarket_approval_with_runtime, companion_taskmarket_control,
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
    normalize_action_queue, normalize_artifact_role, parse_advisory_disclosure_reply,
    parse_hire_undelivered, parse_rich_task_detail, parse_rich_task_detail_with_unlock,
    parse_rich_task_list, parse_rich_task_summary, parse_rich_task_summary_with_unlock,
    parse_taskmarket_health, prepare_category_lora_flywheel,
    promote_category_specialist_adapter, recommend_model_for_task,
    recommend_model_for_task_with_flywheel, recommend_model_for_task_with_pins, record_dead_end,
    record_task_cloud_spend, record_verified_scout_alert, register_task_margin_budget,
    relay_base_usdc_permit_over_tor, replace_with_boundaries, reserve_task_margin_budget,
    rollback_category_specialist_adapter, run_local_disclosure_review, run_narrow_checks,
    save_sealed_holdout_suite, scan_artifact_for_leaks, scan_brief_for_prompt_injection,
    scan_for_disclosure, scan_submission_bytes_for_safety, scrub_deliverable_metadata,
    search_playbooks_and_dead_ends, send_base_transfer_over_tor,
    send_base_transfer_over_tor_sponsored, settle_task_margin_reservation, sha256_hex_bytes,
    shared_spend_ledger_path, stage_and_check_artifact, stage_and_check_artifact_bytes,
    stage_and_check_artifact_bytes_with_options, strip_code_comments, task_terms_digest,
    taskmarket_agent_config_snippet, taskmarket_mcp_tool_definitions, unwrap_task_obj,
    validate_actor_payment_match, validate_network_gate, validate_network_gate_with_unix,
    verify_approval_freshness, verify_withdrawal_destination,
};
pub use siwa_identity::{
    DEFAULT_REGENTS_SERVICE_URL, DEFAULT_REQUEST_LIFETIME_SECS, DEFAULT_SIWA_AUDIENCE,
    DEFAULT_SIWA_BROKER_URL, DEFAULT_SIWA_CHAIN_ID, SiwaActionExecutionResult, SiwaActionGrant,
    SiwaAgentRecord, SiwaAgentStatus, SiwaCustodyKind, SiwaEndpointConfig, SiwaError,
    SiwaGrantDecision, SiwaGrantProposal, SiwaGrantProposalStatus, SiwaIdentityManager,
    SiwaPairingRecord, SiwaServiceAction, SiwaSigningAuditEntry, build_rfc9421_signed_headers,
    derive_eip55_address as derive_siwa_eip55_address, eip191_digest, enforce_network_profile,
    recover_eip191_address, sign_eip191,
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
    FormalSpecItem, FormalStatusLegend, FormalVerificationCatalog, MAX_RECEIPT_FILE_BYTES,
    ObservationBoundsSummary as TrustObservationBoundsSummary, PINNED_TAURI_UPDATER_PUBKEY,
    PhalaSummary as TrustPhalaSummary, RECEIPT_SCHEMA_VERSION, REDACTION_POLICY, ReceiptBundle,
    ReceiptBundleCheck, ReceiptEntry as TrustReceiptEntry, ReceiptId, ReceiptTime,
    ReceiptUsageTotals, SignatureSummary as TrustSignatureSummary, UsageSummary as TrustUsageSummary,
    formal_verification_catalog, mac_pretty_json, read_capped, regents_account_trust_line,
    sha256_file_hex, sha256_hex, verify_minisign_signature,
    verify_minisign_signature_with_trusted_comment, verify_receipt_bundle_bytes,
    verify_receipt_bundle_file,
};
pub use paranoid::*;
pub use pearl::{
    PEARL_API_KEY_PREFIX, PEARL_CATALOG_TTL_SECS, PEARL_CODING_AGENTS, PEARL_DASHBOARD_URL,
    PEARL_EU_BASE_URL, PEARL_GLOBAL_BASE_URL, PEARL_MAX_RECEIPTS, PEARL_MCP_READ_TOOLS,
    PEARL_MCP_TOOLS, PearlCapability, PearlCatalogCommitResult, PearlCatalogSnapshot,
    PearlConnectionProfile, PearlDailySpendLedger, PearlEgressPreview, PearlError,
    PearlMcpDispatchContext, PearlModelRecord, PearlPersistedState, PearlReceiptInput,
    PearlReservationGuard, PearlResidency, PearlSpendCapDecision, PearlSpendSummary,
    PearlTelemetrySummary, PearlTurnReservation, PearlTurnSettlement, PearlUsageReceipt,
    SchemaValidationError, SchemaValidationResult, StorePromptsPosture, ToolApprovalDecision,
    ToolCallGateResult, ToolRiskTier, build_cache_stable_chat_request,
    canonicalize_and_gate_tool_call, check_pearl_spend_cap, clear_pearl_cached_catalog,
    clear_pearl_receipts_preserving_spend, commit_pearl_catalog_if_matching,
    dispatch_pearl_mcp_tool, enforce_pearl_profile, estimate_pearl_turn_micro_usd,
    evaluate_pearl_readiness, has_stored_pearl_api_key, key_fingerprint_prefix, load_pearl_state,
    map_http_status_error, mutate_pearl_state, parse_models_response, pearl_active_spend_summary,
    pearl_mcp_tool_definitions, pearl_reserve_turn, pearl_reset_session_spend, pearl_settle_turn,
    pearl_state_path, pearl_utc_day, preview_pearl_egress, record_pearl_receipt_durable,
    resolve_model_strict, sanitize_pearl_chat_body, save_pearl_state, summarize_pearl_telemetry,
    validate_custom_base_url, validate_json_against_schema,
    validate_pearl_endpoint_for_residency, validate_pearl_request_capabilities,
    validate_vision_image_data_uri,
};
pub use poidh::{
    OnChainBounty, OnChainBountyStage, OnChainVoteTracker, PoidhCanonicalId,
    PoidhChainVerification, PoidhClaimMedia, PoidhContractDescriptor, PoidhError, PoidhEthUsdQuote,
    PoidhExpectedSnapshot, PoidhFeedFilter, PoidhFeedItem, PoidhFeedResult, PoidhFeedSort,
    PoidhMcpContext, PoidhNetwork, PoidhOpRecord, PoidhOpStatus, PoidhPendingWithdrawal,
    PoidhPinProofRequest, PoidhPinnedClaimArtifact, PoidhPinningProvider, PoidhPinningStatus,
    PoidhProofPreflightReport, PoidhProofUrlReport, PoidhRpcPolicy, PoidhShieldTransferReceipt,
    PoidhVerificationStatus, REMOTE_MCP_POIDH_PROPOSE_TOOLS, REMOTE_MCP_POIDH_READ_TOOLS,
    clear_poidh_pinning_config, dismiss_prepared_poidh_op, dispatch_poidh_mcp_tool,
    evaluate_poidh_egress, fetch_poidh_account, fetch_poidh_bounties_feed,
    fetch_poidh_bounty_detail, fetch_poidh_claim_media, pin_scrubbed_proof_for_claim,
    poidh_mcp_tool_definitions, poidh_pinning_status, poidh_v3_contract_registry,
    preflight_proof_bytes, preflight_proof_file, prepare_poidh_tx_proposal, query_eth_usd_price,
    query_pending_withdrawals, save_poidh_pinning_config, shield_step1_transfer_base_eth_tor,
    validate_proof_url, validate_resolved_media_addrs, verify_bounty_on_chain,
};
pub use pqc_audit::{
    PQC_AUDIT_SCHEMA_VERSION, PqcAuditError, PqcAuditMode, PqcAuditReport, PqcAuditSummary,
    PqcCookbookEntry, PqcFinding, PqcStatus, PqcTlsProbeRequest, PqcTlsProbeResult,
    ValidatedTlsProbeTarget, catalog_attribution, evaluate_tls_probe_gate, list_cookbooks,
    lookup_cookbook, probe_tls_endpoint, scan_machine, scan_repo,
};
pub use vault::{
    VaultEntry, VaultEnvelope, VaultError, VaultIdentityEntry, VaultPayload, WalletKind, WalletRecoveryVault,
    additional_authenticated_data, derive_evm_address_from_key, is_valid_evm_address,
};
