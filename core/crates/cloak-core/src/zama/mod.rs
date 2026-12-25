//! Shared cross-platform Zama Confidential Tokens (`Private → Zama`) domain.
//!
//! Sepolia-only preview unless explicitly built with `CLOAK_ZAMA_MAINNET_AUDITED`
//! (compile-locked OFF in production releases).

pub mod journal;
pub mod mcp;
pub mod policy;
pub mod registry;
pub mod signer;

pub use journal::{
    ZAMA_MAX_OPERATIONS, ZAMA_MAX_PROPOSALS, ZamaAccessGrantRequest, ZamaAgentBalanceGrant,
    ZamaAgentProposal, ZamaApprovalIntent, ZamaAuthorizeOutcome, ZamaExecuteRequest, ZamaJournal,
    ZamaOperationKind, ZamaOperationPhase, ZamaOperationRecord, ZamaProposalStatus,
    ZamaStageSignedOpRequest, advance_unwrap_to_ready_to_finish, complete_unwrap_finalization,
    default_zama_journal_path, execute_verified_zama_action, has_verified_valid_wrapper,
    load_zama_journal_read_only, manage_zama_access_grant, mark_interrupted_ops_for_reconcile,
    mark_zama_operation_broadcast, mint_zama_approval_binding, persist_verified_wrapper,
    prepare_zama_approval_review, reconcile_zama_operation_receipt, record_zama_operation,
    stage_zama_signed_operation, update_zama_proposal_status, verify_zama_approval_for_execution,
};
pub use mcp::{
    ZAMA_MCP_PROPOSE_TOOLS, ZAMA_MCP_READ_TOOLS, dispatch_zama_mcp_tool, zama_mcp_tool_definitions,
};
pub use policy::{
    ZAMA_BLOCKED_TELEMETRY_HEADER_PREFIX, ZAMA_MAINNET_AUDITED, ZamaBrokerHttpOutcome,
    ZamaBrokerHttpRequest, ZamaEgressDecision, ZamaEndpointRole, ZamaError, ZamaNetwork,
    evaluate_zama_egress, execute_zama_broker_http, is_blocked_zama_telemetry_header,
    validate_evm_address, validate_positive_atomic_u128, validate_tx_hash,
    validate_zama_broker_url_for_role, validate_zama_endpoint_url, zama_eth_rpc_call,
};
pub use registry::{
    MAINNET_ACL_CONTRACT_ADDRESS, MAINNET_DECRYPTION_VERIFYING_CONTRACT, MAINNET_USDC_ADDRESS,
    MAINNET_WRAPPER_REGISTRY_ADDRESS, SEPOLIA_ACL_CONTRACT_ADDRESS,
    SEPOLIA_DECRYPTION_VERIFYING_CONTRACT, SEPOLIA_USDC_ADDRESS, SEPOLIA_WRAPPER_REGISTRY_ADDRESS,
    ZamaCuratedAsset, ZamaDecryptionGrant, ZamaDecryptionScope, ZamaDeploymentSnapshot,
    ZamaDisclosureSummary, ZamaGrantStatus, ZamaOperatorGrant, ZamaTokenObserverPolicy,
    ZamaWrapperVerificationStatus, build_zama_disclosure_summary, reviewed_zama_deployment,
    verify_wrapper_registry_lookup,
};
pub use signer::{
    ZAMA_WALLET_DIR, ZAMA_WALLET_KEY_AAD, ZAMA_WALLET_KEY_FILE, ZamaPreparedTxBundleBinding,
    ZamaPreparedTxSpec, ZamaSignEip1559Request, ZamaSignedTxOutcome, ZamaSignedTypedDataOutcome,
    ZamaSigningPosture, ZamaUserDecryptSignRequest, ZamaVaultExport,
    compute_zama_prepared_tx_bundle_digest, compute_zama_user_decrypt_eip712_digest,
    encode_exact_erc20_approve_calldata, encode_zama_acl_delegate_calldata,
    encode_zama_acl_revoke_calldata, encode_zama_set_operator_calldata,
    export_zama_wallet_entries_in, sign_zama_eip1559_tx,
    sign_zama_eip1559_tx_bundled, sign_zama_user_decrypt_eip712,
    sign_zama_user_decrypt_eip712_verified, zama_wallet_key_rel_path,
};
