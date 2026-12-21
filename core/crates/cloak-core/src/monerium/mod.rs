//! Shared cross-platform Monerium API v2 rail for Cloak Private.
//!
//! Bridges SEPA Instant IBAN <-> EURe (Gnosis, Base, Ethereum, Polygon) <->
//! Safe v1.4.1 / Cloak Private Funds with local ERC-7730 clear-signing,
//! zero-key-exposure OAuth 2.0 PKCE + EIP-4361 SIWE linking, durable pre-broadcast
//! anti-double-send journaling, live `PolicyEpochStore` + `ApprovalBindingV3`
//! revalidation, and local-only read/draft MCP tools (`cloak_monerium_*`).

pub mod client;
pub mod journal;
pub mod mcp;
pub mod policy;
pub mod types;

pub use client::{
    MONERIUM_CLOAK_REDIRECT_URI, MONERIUM_CONFIG_SCHEMA_VERSION, MONERIUM_LOOPBACK_CALLBACK_PORT,
    MONERIUM_LOOPBACK_REDIRECT_URI, MONERIUM_PRODUCTION_CLIENT_ID_ENV,
    MONERIUM_SANDBOX_CLIENT_ID_ENV, MoneriumCallPosture, MoneriumClient, MoneriumConfig,
    MoneriumOAuthStart, MoneriumSessionStatus, MoneriumSyncSnapshot, StartOAuthRequest,
    SubmitRedeemOrderRequest, default_monerium_config_path, env_or_bundled_monerium_client_id,
    load_monerium_config_read_only, resolved_monerium_client_id, save_monerium_client_id,
    save_monerium_use_tor, validate_monerium_client_id,
};
pub use journal::{
    BeginMoneriumExecutionInput, DEFAULT_PRODUCTION_DAILY_LIMIT_CENTS,
    DEFAULT_SANDBOX_DAILY_LIMIT_CENTS, MONERIUM_MAX_DRAFTS, MONERIUM_MAX_INTENTS,
    MONERIUM_MAX_ORDERS, MoneriumAccountingLedger, MoneriumDailySpendSummary, MoneriumJournal,
    MoneriumOrderDraft, MoneriumOrderIntent, MoneriumOrderPhase, MoneriumPreparedOrder,
    MoneriumProposalStatus, PrepareRedeemOrderInput, begin_verified_monerium_execution,
    cancel_prepared_monerium_execution, claim_verified_monerium_execution,
    clear_monerium_display_history, collect_monerium_pending_proposals,
    default_monerium_accounting_path, default_monerium_journal_path, dismiss_monerium_draft,
    finalize_monerium_execution, is_ambiguous_http_status, load_monerium_accounting_read_only,
    load_monerium_journal_read_only, prepare_monerium_redeem_order,
    reconcile_monerium_interrupted_on_startup, record_monerium_sync_snapshot,
    reserve_verified_monerium_execution, update_monerium_daily_limit,
};
pub use mcp::{
    MONERIUM_MCP_PROPOSE_TOOLS, MONERIUM_MCP_READ_TOOLS, dispatch_monerium_mcp_tool,
    monerium_mcp_tool_definitions,
};
pub use policy::{
    MONERIUM_API_V2_ACCEPT, MONERIUM_MAX_RESPONSE_BYTES, MoneriumEgressDecision,
    evaluate_monerium_egress, validate_monerium_api_url,
};
pub use types::{
    ClearSignPreviewInput, MONERIUM_OWNERSHIP_MESSAGE, MONERIUM_PRODUCTION_API_BASE,
    MONERIUM_SANDBOX_API_BASE, MoneriumAccountKind, MoneriumAuthContext, MoneriumBalance,
    MoneriumChain, MoneriumClearSignField, MoneriumClearSignPreview, MoneriumCounterpart,
    MoneriumCounterpartDetails, MoneriumCounterpartIdentifier, MoneriumEnvironment, MoneriumError,
    MoneriumIban, MoneriumOrder, MoneriumOrderKind, MoneriumOrderState, MoneriumProfileSummary,
    MoneriumRecipientKind, MoneriumRiskFlag, MoneriumRiskSeverity, MoneriumSiweChallenge,
    build_clear_sign_preview, build_counterpart_details_json, build_eip4361_siwe_message,
    build_place_order_message, eip191_message_digest_bytes, eip191_message_digest_hex,
    format_eur_cents, format_iban_display, parse_eur_to_cents, resolve_recipient_country,
    validate_and_normalize_iban, validate_evm_address, verify_eoa_eip191_signature,
};
