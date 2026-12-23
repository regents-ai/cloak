//! Shared cross-platform Aztec Private, `zk.money` v6 + Oxide, guided action graph,
//! real cryptographic Revolut zkTLS verification, and `cloak_aztec_status` MCP domain.
//!
//! Security invariants:
//! - Mainnet L2 signing is compile-locked OFF unless explicitly audited (`AZTEC_MAINNET_AUDITED`).
//! - All L1/zk.money/Oxide RPC traffic uses `TorSocksResolver::build_http_client` (`no_proxy()`,
//!   `redirect::Policy::none()`) — never raw `reqwest::Client::new()`.
//! - `local_proof_verified` is set `true` ONLY after real cryptographic verification succeeds in
//!   `zktls_verifier` (AWS Nitro COSE_Sign1/X.509 P-384 chain pinned to AWS Nitro Root G1,
//!   secp256k1/P-256/Ed25519 notary attestation, or RSA/Ed25519 DKIM signature).

pub mod action_graph;
pub mod handoff;
pub mod mcp;
pub mod zkmoney;
pub mod zktls_verifier;

pub use action_graph::{
    AZTEC_MAINNET_AUDITED, AztecActionGraph, AztecActionGraphInput, AztecActionId, AztecActionNode,
    AztecActionState, AztecNetwork, AztecPersistedStatusSummary, AztecWorkspacePhase,
    default_aztec_status_path, load_aztec_status_read_only, save_aztec_status_summary,
};
pub use handoff::{
    AztecCompanionSummary, AztecFiatCurrency, AztecHandoffError, AztecHandoffJournal,
    AztecHandoffQRCodec, AztecHandoffQRPointer, AztecTargetAsset, AztecZkTlsAction,
    AztecZkTlsApprovalIntent, AztecZkTlsCreateRequest, AztecZkTlsHandoffListResponse,
    AztecZkTlsHandoffSession, AztecZkTlsProofSubmission, AztecZkTlsPublicSignals, AztecZkTlsScheme,
    AztecZkTlsStatus, MAX_AZTEC_NULLIFIERS_PER_NET, MAX_AZTEC_SESSIONS, ZERO_AZTEC_FINGERPRINT,
    approve_aztec_handoff_in_journal, contains_revolut_banking_pii,
    create_aztec_handoff_in_journal, decline_aztec_handoff_in_journal, default_aztec_handoff_path,
    load_aztec_handoff_journal_read_only, mint_aztec_handoff_approval_binding,
    record_aztec_handoff_settlement, submit_aztec_handoff_proof_in_journal,
    validate_revolut_revtag, verify_aztec_handoff_approval,
};
pub use mcp::{
    AZTEC_MCP_PROPOSE_TOOLS, AZTEC_MCP_READ_TOOLS, aztec_mcp_tool_definitions,
    dispatch_aztec_mcp_tool,
};
pub use zkmoney::{
    AztecBrokerHttpOutcome, ZkMoneyFundingAsset, ZkMoneyFundingQuote, ZkMoneyHandleLookup,
    ZkMoneyInspectedLink, ZkMoneyOxideVerification, ZkMoneyPaylinkInspection,
    ZkMoneyPaymentRequest, ZkMoneyProfile, compose_wire_namehash, decode_paylink_fragment,
    V3RequestLinkInput, decode_request_fragment, display_zkmoney_handle, encode_v3_request_link, ens_namehash,
    execute_aztec_broker_http, inspect_zkmoney_url, is_handle_send_compatible,
    is_target_network_compatible, normalize_zkmoney_tag, resolve_zkmoney_handle_tor,
    sanitize_zkmoney_note, verify_oxide_enclave_and_portal_tor,
};
pub use zktls_verifier::{
    AWS_NITRO_ROOT_CA_G1_SHA256, VerifiedZkTlsProof, ZkTlsVerifyConfig, ZkTlsVerifyError,
    ZkTlsVerifyInput, compute_zktls_session_binding_digest, verify_zktls_proof,
};
