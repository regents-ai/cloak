//! Regents Cloak shared cross-platform Rust core.
//!
//! Provides 1:1 security, policy, wire-format, and privacy parity with Regents Cloak
//! `v0.6.3` across Windows, macOS, and Linux:
//! - [`security_profile`]: `SecurityProfile` (`localOnly`, `anonCloud`, `privateCloud`) and `DoorRoute`
//! - [`firewall`]: `FirewallPreset`, `FirewallLevel`, `FirewallSettingsSnapshot`, monotonicity invariants
//! - [`privacy_shield`]: Deterministic secret tripwire, zero-width smuggling stripper, reversible `RedactionMap`
//! - [`mcp_firewall`]: Newline-delimited JSON-RPC 2.0 stdio MCP Privacy Firewall (`-32001`/`-32002`/`-32003`)
//! - [`scrub_engine`]: File/stdin/staged-diff secret scanner, scrubber, and Git pre-commit hook helper
//! - [`spend_guard`]: Exact micro-USD `SpendPolicy`, `SpendLedger`, and fail-closed corrupt-ledger quarantine
//! - [`vault`]: Portable `.cloakvault` (PBKDF2-HMAC-SHA512 600k + ChaCha20-Poly1305 + versioned AAD)
//! - [`storage`]: Cross-platform owner-only atomic writes (`0700`/`0600` on Unix, DPAPI + DACL on Windows)
//! - [`agents`]: 12-tool `LocalToolDetector` (+ WSL2 probe) and reversible `AgentAutoWirer`
//! - [`state`]: Persisted `CloakConfig` and shared `camelCase` IPC DTOs
//! - [`rag`]: SQLite FTS5 local folder RAG index, Obsidian metadata parser, and live folder watcher
//! - [`credentials`]: Encrypted at-rest provider credentials & secp256k1 wallet store with `.cloakvault` export/import

pub mod agents;
pub mod credentials;
pub mod firewall;
pub mod mcp_firewall;
pub mod privacy_shield;
pub mod rag;
pub mod scrub_engine;
pub mod security_profile;
pub mod spend_guard;
pub mod state;
pub mod storage;
pub mod vault;

pub use agents::{
    AgentAutoWirer, AgentError, DetectedCodingTool, LocalToolDetector, TargetShell, ToolSpec,
    WireOutcome, WiringMode,
};
pub use credentials::{
    CredentialError, EncryptedCredentialStore, StoredWallet, VaultExportSummary,
    VaultImportSummary, VaultInspectSummary, VaultWalletSummary, derive_eip55_address,
    generate_secp256k1_evm_keypair, to_eip55_checksum,
};
pub use firewall::{
    FirewallLevel, FirewallPreset, FirewallRewriteMode, FirewallSettingsSnapshot,
};
pub use mcp_firewall::{
    MCPAuditEntry, MCPAuditLogger, MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy,
};
pub use privacy_shield::{
    NeuralPIIFailurePolicy, PrivacyShield, PrivacyShieldError, PrivacyShieldPolicy, RedactionMap,
    RequestProtection, SecretFinding, StreamingUnscrubber,
};
pub use rag::{
    LocalFolderRagIndex, MarkdownNoteMetadata, RagCitation, RagError, RagFolderSummary, RagHit,
    RagWatcher, extract_safe_query_terms, is_allowed_rag_file,
};
pub use scrub_engine::{GitHookInstallResult, ScrubEngine, ScrubError, ScrubSecretHit, ScrubTextResult};
pub use security_profile::{DoorRoute, PlatformKind, SecurityProfile};
pub use spend_guard::{
    AppSpendSummary, CorruptLedgerState, PaymentNetworkId, SpendDecision, SpendLedger, SpendPolicy,
    SpendQuote, SpendReceipt, SpendReceiptStatus, SpendRejection, SpendSnapshot, format_micro_usd,
    parse_usd_to_micro,
};
pub use state::{
    ActivityEntryDto, AppStateSnapshot, ChatTurnRequest, ChatTurnResponse, CloakConfig,
    ConnectedAppDto, ConnectedAppPolicy, ConnectedAppRecord, CreatedAppResponse,
    DEFAULT_DOOR_PORT, DoorConnectionCheck, FirewallRulePatch, ScrubPreviewResult, SpendPolicyDto,
    SpendPolicyPatch, constant_time_eq, generate_app_api_key, hash_api_key,
};
pub use storage::{
    SecretStore, StorageError, append_owner_only_line, default_data_dir, make_owner_only_dir,
    set_owner_only_file_permissions, user_home_dir, write_owner_only_atomically,
};
pub use vault::{
    VaultEntry, VaultEnvelope, VaultError, VaultPayload, WalletKind, WalletRecoveryVault,
    additional_authenticated_data, is_valid_evm_address,
};
