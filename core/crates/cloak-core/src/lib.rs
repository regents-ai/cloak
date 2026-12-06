//! Regents Cloak shared cross-platform Rust core.
//!
//! Provides 1:1 security, policy, wire-format, and privacy parity with Regents Cloak
//! `v0.6.4` across Windows, macOS, and Linux:
//! - [`security_profile`]: `SecurityProfile` (`localOnly`, `anonCloud`, `privateCloud`) and `DoorRoute`
//! - [`firewall`]: `FirewallPreset`, `FirewallLevel`, `FirewallSettingsSnapshot`, monotonicity invariants
//! - [`privacy_shield`]: Deterministic secret tripwire, zero-width smuggling stripper, reversible `RedactionMap`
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

pub mod agent_task;
pub mod agents;
pub mod attachments;
pub mod bridge;
pub mod control;
pub mod credentials;
pub mod diagnostics;
pub mod firewall;
pub mod hyperv_guest;
#[cfg(windows)]
mod hyperv_boot_files;
pub mod linux_sandbox;
pub mod mcp_firewall;
pub mod models;
pub mod permissions;
pub mod portable_profile;
pub mod privacy_shield;
pub mod private_inbox;
pub mod projects;
pub mod rag;
pub mod library_archive;
pub mod scrub_engine;
pub mod security_profile;
pub mod spend_guard;
pub mod state;
pub mod storage;
pub mod surplus;
pub mod tor;
pub mod tor_relay;
pub mod trust_bundle;
pub mod vault;

pub use agent_task::{
    AgentStep, PiEvent, RUNNER_MAX_FRAME_BYTES, RunnerExit, RunnerRequest, RunnerStop, TaskEnd,
    TaskLines, run_task,
};
pub use agents::{
    AgentAutoWirer, AgentError, DetectedCodingTool, LocalToolDetector, TargetShell, ToolSpec,
    WireOutcome, WiringMode,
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
    CredentialError, EncryptedCredentialStore, StoredWallet, VaultExportSummary,
    VaultImportSummary, VaultInspectSummary, VaultWalletSummary, WalletSigningKey,
    derive_eip55_address,
    generate_secp256k1_evm_keypair, to_eip55_checksum,
};
pub use diagnostics::{redact_and_truncate_line, redact_diagnostic_text};
pub use firewall::{
    FirewallLevel, FirewallPreset, FirewallRewriteMode, FirewallSettingsSnapshot,
};
pub use hyperv_guest::{
    AF_HYPERV, ALLOWLISTED_VSOCK_PORTS, GUEST_MEMORY_MIB, HV_GUID_VSOCK_SUFFIX, HV_PROTOCOL_RAW,
    HyperVError, HyperVGuestConfig, HyperVGuestSupervisor, HyperVPreflightReport, SockAddrHv,
    StartupCheck, VSOCK_PORT_DOOR, VSOCK_PORT_PAY, VSOCK_PORT_RELAY, VSOCK_PORT_RUNNER,
    VSOCK_PORT_SENDER, VSOCK_PORT_TOR, VmState, VmStatus, WinGuid, build_hcs_compute_system_json,
    check_hyperv_preflight, validate_socks5_greeting, vsock_port_to_hv_guid,
};
pub use linux_sandbox::{
    LandlockEnforcement, LinuxSandboxCapabilities, LinuxSandboxError, LinuxSandboxPolicy,
    STANDARD_READ_ONLY_SYSTEM_PATHS, SandboxNetworkPolicy, apply_landlock_to_current_process,
    build_bwrap_args, configure_command_landlock, locate_bwrap_binary,
    probe_linux_sandbox_capabilities, wrap_command_with_bwrap,
};
pub use mcp_firewall::{
    MCPAuditEntry, MCPAuditLogger, MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy,
};
pub use models::{
    AdapterSpec, AdapterStatus, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, GpuBackend,
    InstalledModelStatus, ModelDownloadProgress, ModelError, ModelFileSpec, ModelRole,
    RewordingModelSpec, RewordingModelStatus, default_cpu_backend, default_models_dir,
    delete_model_files, detect_gpu_backend, detect_linux_gpu_from_paths, detect_linux_vram_bytes,
    detect_linux_vram_bytes_in, detect_system_memory_gib, download_files, download_model_files,
    download_model_files_from_base, find_curated_model, inspect_adapter_on_disk,
    inspect_model_on_disk, inspect_rewording_model, is_safe_model_id, load_curated_catalog,
    parse_curated_catalog_json, rewording_model, scan_installed_models, verify_adapter,
    verify_rewording_model,
};
pub use privacy_shield::{
    NeuralPIIFailurePolicy, PrivacyShield, PrivacyShieldError, PrivacyShieldPolicy, RedactionMap,
    RequestProtection, SecretFinding, StreamingUnscrubber,
};
pub use library_archive::{
    Collection as LibraryArchiveCollection, IntelligenceBundle, OpenedArchive, open_archive_bytes,
    save_archive, seal_intelligence_archive,
};
pub use permissions::{
    AgentPermissionScope, MAX_PERMISSION_AUDIT_EVENTS, NewPermissionGrant, PermissionAuditEvent,
    PermissionAuditVerdict, PermissionCenter, PermissionCheckResult, PermissionDuration,
    PermissionGrant,
};
pub use portable_profile::{
    AI_PROFILE_MAX_QUOTE_LENGTH, AI_PROFILE_MAX_TEXT_LENGTH, AIProfileCategory, AIProfileItem,
    AIProfileProvenance, AIProfileReviewState, AIProfileSourceKind, ImportedConversation,
    LOCAL_MEMORY_NOTES_LIMIT, LOCAL_MEMORY_USER_LIMIT, LocalMemoryContents, LocalMemoryStore,
    PortableAIProfile, PortableAIProfileStore, ProfileError, parse_conversation_export_json,
};
pub use private_inbox::{
    PRIVATE_INBOX_MAX_BODY_LENGTH, PRIVATE_INBOX_MAX_TITLE_LENGTH, PrivateInboxError,
    PrivateInboxItem, PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore,
};
pub use projects::{
    PROJECT_LOCAL_NOTES_LIMIT, ProjectProfile, ProjectRoutePreference, effective_door_model,
    merged_private_terms_raw,
};
pub use rag::{
    LocalFolderRagIndex, MarkdownNoteMetadata, RagCitation, RagError, RagFolderSummary, RagHit,
    RagIndexSize, RagWatcher, extract_safe_query_terms, is_allowed_rag_file,
};
pub use scrub_engine::{GitHookInstallResult, ScrubEngine, ScrubError, ScrubSecretHit, ScrubTextResult};
pub use security_profile::{DoorRoute, PlatformKind, SecurityProfile};
pub use spend_guard::{
    AppSpendSummary, CloudSpendProviderBreakdown, CloudSpendSummary, CorruptLedgerState,
    PaymentNetworkId, SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy,
    SpendQuote, SpendReceipt, SpendReceiptStatus, SpendRejection, SpendSnapshot,
    export_spend_receipts_csv, export_spend_receipts_json, format_diem, format_micro_usd,
    parse_usd_to_micro, summarize_spend_receipts,
};
pub use state::{
    ActivityEntryDto, CURRENT_WALLET_TERMS_VERSION, ChatTurnRequest,
    ChatTurnResponse, CloakConfig, ConnectedAppDto, ConnectedAppPolicy, ConnectedAppRecord,
    CreatedAppResponse, DEFAULT_DOOR_PORT, DoorConnectionCheck, FirewallRulePatch, FreeMemory,
    ProofFreshness, ResponseEffort, ScrubPreviewResult, SmartPrivatePreset, SpendPolicyDto,
    SpendPolicyPatch, VenicePays, constant_time_eq, generate_app_api_key, hash_api_key, sha256,
};
pub use storage::{
    ProcessJobObject, SecretBacking, SecretStore, StorageError, append_owner_only_line,
    command_line, configure_child_death_signal, default_config_dir, default_data_dir,
    default_runtime_dir, make_owner_only_dir, set_owner_only_file_permissions, user_home_dir,
    write_owner_only_atomically,
};
pub use surplus::{
    SURPLUS_ALLOWED_REQUEST_HEADERS, SURPLUS_API_HOST, SURPLUS_API_ORIGIN, SURPLUS_BASE_CHAIN_ID,
    SURPLUS_BASE_NETWORK, SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX, SURPLUS_BASE_USDC,
    SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD,
    SURPLUS_MAX_TIMEOUT_SECONDS, SURPLUS_MIN_TIMEOUT_SECONDS, SURPLUS_PERMIT2_CONTRACT,
    SURPLUS_UPTO_PERMIT2_PROXY, SURPLUS_USDC_TOKEN_NAME, SURPLUS_USDC_TOKEN_VERSION,
    SurplusChatPolicy, SurplusEip3009Transfer, SurplusError, SurplusPaymentGuard,
    SurplusPaymentGuardResolution, SurplusPaymentResponse, SurplusPaymentScheme,
    SurplusPermit2Transfer, SurplusPrivacyLevel, SurplusProviderCatalog, SurplusRouteObjective,
    SurplusTurnReceipt, SurplusUpstreamProvider, SurplusX402Terms, base_permit2_domain_separator,
    base_usdc_domain_separator, build_surplus_model_id, decimal_uint256_from_bytes,
    eip3009_signing_digest, encode_exact_payment_signature_header,
    encode_permit2_payment_signature_header, filter_surplus_request_headers,
    is_allowed_surplus_url, parse_decimal_uint256_be, permit2_signing_digest, recover_eth_signer,
    sign_eip3009_exact, sign_permit2_upto, validate_permit2_approval_cap,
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
    FormalSpecItem, FormalVerificationCatalog, MAX_RECEIPT_FILE_BYTES, RECEIPT_SCHEMA_VERSION,
    REDACTION_POLICY, ReceiptBundle, ReceiptBundleCheck, ReceiptEntry as TrustReceiptEntry,
    ReceiptId, ReceiptTime, ReceiptUsageTotals, SignatureSummary as TrustSignatureSummary,
    UsageSummary as TrustUsageSummary, formal_verification_catalog, mac_pretty_json, read_capped,
    sha256_file_hex, sha256_hex, verify_receipt_bundle_bytes, verify_receipt_bundle_file,
};
pub use vault::{
    VaultEntry, VaultEnvelope, VaultError, VaultPayload, WalletKind, WalletRecoveryVault,
    additional_authenticated_data, is_valid_evm_address,
};
