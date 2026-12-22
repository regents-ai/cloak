//! Restart-safe owner-only journal, two-phase unwrap recovery, agent balance disclosure grants,
//! and genuine two-phase `ApprovalBindingV3` review -> execution verification for Zama.
//!
//! SECURITY INVARIANTS:
//! - Decrypted confidential balances are NEVER written to this plaintext JSON journal.
//! - `ApprovalBindingV3` is minted at review time against the live `PolicyEpochStore` (never a
//!   synthetic epoch fallback) and revalidated at execution time against live state.
//! - Onchain operations (`Submitted`, `WaitingForFinalization`, `Complete`) and onchain permission
//!   changes (`grant_operator`, `revoke_operator`, `grant_decryption`, `revoke_decryption`)
//!   REQUIRE a real 32-byte `tx_hash`; Cloak never records unbroadcast local state as live onchain.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::agent_home::{PolicyEpochStore, PolicySnapshot};
use crate::app_platform::{OwnerOnlyJournal, compute_posture_hash, mint_two_step_jcs_digests};
use crate::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::zama::policy::{
    ZamaError, ZamaNetwork, evaluate_zama_egress, validate_evm_address,
    validate_positive_atomic_u128, validate_tx_hash,
};
use crate::zama::registry::{
    ZamaDecryptionGrant, ZamaDecryptionScope, ZamaDisclosureSummary, ZamaGrantStatus,
    ZamaOperatorGrant, ZamaTokenObserverPolicy, ZamaWrapperVerificationStatus,
    verify_wrapper_registry_lookup,
};

pub const ZAMA_JOURNAL_SCHEMA_VERSION: u32 = 1;
pub const ZAMA_MAX_OPERATIONS: usize = 200;
pub const ZAMA_MAX_PROPOSALS: usize = 64;
pub const ZAMA_MAX_GRANTS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaOperationKind {
    MakeConfidential,
    ConfidentialTransfer,
    ConvertToPublic,
    GrantDecryption,
    RevokeDecryption,
    SetOperator,
    RevokeOperator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaOperationPhase {
    Preparing,
    AwaitingApproval,
    Submitted,
    Confirming,
    WaitingForFinalization,
    ReadyToFinish,
    Complete,
    Failed,
    Cancelled,
    Expired,
}

impl ZamaOperationPhase {
    pub const fn is_in_flight(self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::AwaitingApproval
                | Self::Submitted
                | Self::Confirming
                | Self::WaitingForFinalization
                | Self::ReadyToFinish
        )
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing",
            Self::AwaitingApproval => "Awaiting approval",
            Self::Submitted => "Submitted",
            Self::Confirming => "Confirming",
            Self::WaitingForFinalization => "Waiting for finalization",
            Self::ReadyToFinish => "Ready to finish",
            Self::Complete => "Complete",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Expired => "Expired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaOperationRecord {
    pub op_id: String,
    pub network: ZamaNetwork,
    pub kind: ZamaOperationKind,
    pub phase: ZamaOperationPhase,
    pub asset_symbol: String,
    pub wrapper_address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underlying_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    /// Populated only for public wrap/unwrap transitions; never stores decrypted confidential balances.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_transition_amount_atomic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unwrap_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burnt_amount_handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalize_tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_binding_digest: Option<String>,
    #[serde(default)]
    pub needs_reconcile_on_reopen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaProposalStatus {
    PendingOwnerApproval,
    Approved,
    Dismissed,
    Expired,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaAgentProposal {
    pub proposal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_label: Option<String>,
    pub network: ZamaNetwork,
    pub asset_symbol: String,
    pub wrapper_address: String,
    pub recipient: String,
    pub amount_atomic: String,
    pub max_fee_wei: String,
    pub max_cost_micro_usd: u64,
    pub proposed_by: String,
    pub rationale: String,
    pub status: ZamaProposalStatus,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub step_a_digest: String,
    pub step_b_digest: String,
    pub disclosure: ZamaDisclosureSummary,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaAgentBalanceGrant {
    pub grant_id: String,
    pub caller_label: String,
    pub network: ZamaNetwork,
    pub wrapper_address: String,
    pub granted_at: String,
    pub expires_at: String,
    #[serde(default)]
    pub revoked: bool,
}

impl ZamaAgentBalanceGrant {
    pub fn is_active_at(&self, now: DateTime<Utc>) -> bool {
        if self.revoked {
            return false;
        }
        DateTime::parse_from_rfc3339(&self.expires_at)
            .map(|exp| exp.with_timezone(&Utc) > now)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaVerifiedWrapperCache {
    pub network: ZamaNetwork,
    pub underlying_address: String,
    pub wrapper_address: String,
    pub verification_status: ZamaWrapperVerificationStatus,
    pub observer_policy: ZamaTokenObserverPolicy,
    pub checked_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaJournal {
    pub schema_version: u32,
    #[serde(default)]
    pub verified_wrappers: Vec<ZamaVerifiedWrapperCache>,
    #[serde(default)]
    pub decryption_grants: Vec<ZamaDecryptionGrant>,
    #[serde(default)]
    pub operator_grants: Vec<ZamaOperatorGrant>,
    #[serde(default)]
    pub agent_balance_grants: Vec<ZamaAgentBalanceGrant>,
    #[serde(default)]
    pub operations: Vec<ZamaOperationRecord>,
    #[serde(default)]
    pub proposals: Vec<ZamaAgentProposal>,
}

impl Default for ZamaJournal {
    fn default() -> Self {
        Self {
            schema_version: ZAMA_JOURNAL_SCHEMA_VERSION,
            verified_wrappers: Vec::new(),
            decryption_grants: Vec::new(),
            operator_grants: Vec::new(),
            agent_balance_grants: Vec::new(),
            operations: Vec::new(),
            proposals: Vec::new(),
        }
    }
}

pub fn default_zama_journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join("zama").join("journal.json")
}

pub fn load_zama_journal_read_only(data_dir: &Path) -> Result<ZamaJournal, ZamaError> {
    OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir))
        .load_read_only()
        .map_err(|e| ZamaError::JournalIo(e.to_string()))
}

pub fn has_verified_valid_wrapper(
    journal: &ZamaJournal,
    network: ZamaNetwork,
    wrapper_address: &str,
) -> bool {
    journal.verified_wrappers.iter().any(|w| {
        w.network == network
            && w.wrapper_address.eq_ignore_ascii_case(wrapper_address)
            && w.verification_status == ZamaWrapperVerificationStatus::VerifiedValid
    })
}

pub fn mark_interrupted_ops_for_reconcile(journal: &mut ZamaJournal, now: DateTime<Utc>) -> usize {
    let mut marked = 0usize;
    let now_str = now.to_rfc3339();
    for op in &mut journal.operations {
        if matches!(
            op.phase,
            ZamaOperationPhase::Submitted
                | ZamaOperationPhase::Confirming
                | ZamaOperationPhase::WaitingForFinalization
        ) {
            op.needs_reconcile_on_reopen = true;
            op.updated_at = now_str.clone();
            marked += 1;
        }
    }
    marked
}

pub fn record_zama_operation(
    data_dir: &Path,
    record: ZamaOperationRecord,
) -> Result<ZamaOperationRecord, ZamaError> {
    let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir));
    journal
        .mutate(|j| {
            if let Some(ref req_id) = record.unwrap_request_id
                && j.operations.iter().any(|existing| {
                    existing.op_id != record.op_id
                        && existing.unwrap_request_id.as_deref() == Some(req_id.as_str())
                        && existing.phase.is_in_flight()
                })
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("duplicate in-flight unwrap request '{req_id}'"),
                ));
            }
            if let Some(existing) = j.operations.iter_mut().find(|o| o.op_id == record.op_id) {
                *existing = record.clone();
            } else {
                j.operations.insert(0, record.clone());
                j.operations.truncate(ZAMA_MAX_OPERATIONS);
            }
            Ok(record)
        })
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                ZamaError::DuplicateInFlightOperation(e.to_string())
            } else {
                ZamaError::JournalIo(e.to_string())
            }
        })
}

fn mutate_zama_journal<R>(
    data_dir: &Path,
    f: impl FnOnce(&mut ZamaJournal) -> std::io::Result<R>,
) -> Result<R, ZamaError> {
    OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir))
        .mutate(f)
        .map_err(|e| ZamaError::JournalIo(e.to_string()))
}

fn mutate_zama_op(
    data_dir: &Path,
    op_id: &str,
    f: impl FnOnce(&mut ZamaOperationRecord) -> std::io::Result<()>,
) -> Result<ZamaOperationRecord, ZamaError> {
    mutate_zama_journal(data_dir, |j| {
        let Some(op) = j.operations.iter_mut().find(|o| o.op_id == op_id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("unknown Zama operation '{op_id}'"),
            ));
        };
        f(op)?;
        Ok(op.clone())
    })
}

pub fn advance_unwrap_to_ready_to_finish(
    data_dir: &Path,
    op_id: &str,
    burnt_amount_handle: &str,
    now: DateTime<Utc>,
) -> Result<ZamaOperationRecord, ZamaError> {
    mutate_zama_op(data_dir, op_id, |op| {
        if op.kind != ZamaOperationKind::ConvertToPublic {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "only ConvertToPublic operations support unwrap finalization",
            ));
        }
        if op.phase != ZamaOperationPhase::Complete {
            op.phase = ZamaOperationPhase::ReadyToFinish;
            op.burnt_amount_handle = Some(burnt_amount_handle.to_string());
            op.needs_reconcile_on_reopen = false;
            op.updated_at = now.to_rfc3339();
        }
        Ok(())
    })
}

/// Completes a two-phase Convert-to-Public operation. Requires a valid 32-byte `finalize_tx_hash`
/// unless `already_finalized_onchain == true` (verified from relayer/chain reconciliation).
pub fn complete_unwrap_finalization(
    data_dir: &Path,
    op_id: &str,
    finalize_tx_hash: Option<&str>,
    already_finalized_onchain: bool,
    approval_binding_digest: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ZamaOperationRecord, ZamaError> {
    let validated_hash = match finalize_tx_hash {
        Some(raw) => Some(validate_tx_hash(raw, "finalizeTxHash")?),
        None if already_finalized_onchain => None,
        None => {
            return Err(ZamaError::OnchainTxHashRequired {
                action: "finalizeUnwrap",
            });
        }
    };
    mutate_zama_op(data_dir, op_id, |op| {
        op.phase = ZamaOperationPhase::Complete;
        op.needs_reconcile_on_reopen = false;
        if let Some(h) = validated_hash {
            op.finalize_tx_hash = Some(h);
        }
        if let Some(digest) = approval_binding_digest {
            op.approval_binding_digest = Some(digest.to_string());
        }
        if already_finalized_onchain {
            op.note = Some("Confirmed already finalized onchain during reconciliation.".into());
        }
        op.updated_at = now.to_rfc3339();
        Ok(())
    })
}

/// Reconciles an on-chain receipt poll against a recorded Zama operation without ever regressing
/// terminal phases or step-2 unwrap states.
pub fn reconcile_zama_operation_receipt(
    data_dir: &Path,
    op_id: &str,
    tx_hash: &str,
    receipt_succeeded: Option<bool>,
    block_number: Option<u64>,
    now: DateTime<Utc>,
) -> Result<ZamaOperationRecord, ZamaError> {
    let checked_hash = validate_tx_hash(tx_hash, "txHash")?;
    mutate_zama_op(data_dir, op_id, |op| {
        let matches_primary = op
            .tx_hash
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&checked_hash));
        let matches_finalize = op
            .finalize_tx_hash
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&checked_hash));
        if !matches_primary && !matches_finalize {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "receipt txHash does not match recorded operation hash",
            ));
        }
        if matches!(
            op.phase,
            ZamaOperationPhase::Complete
                | ZamaOperationPhase::Failed
                | ZamaOperationPhase::Cancelled
                | ZamaOperationPhase::Expired
        ) {
            return Ok(());
        }
        if op.kind == ZamaOperationKind::ConvertToPublic
            && !matches_finalize
            && matches!(
                op.phase,
                ZamaOperationPhase::WaitingForFinalization | ZamaOperationPhase::ReadyToFinish
            )
        {
            if receipt_succeeded == Some(true) {
                op.needs_reconcile_on_reopen = false;
                op.updated_at = now.to_rfc3339();
            }
            return Ok(());
        }
        let block_label = block_number
            .map(|b| format!(" (block #{b})"))
            .unwrap_or_default();
        match receipt_succeeded {
            None => {
                if op.phase == ZamaOperationPhase::Submitted {
                    op.phase = ZamaOperationPhase::Confirming;
                }
                op.needs_reconcile_on_reopen = true;
                op.note = Some("Transaction still pending onchain confirmation.".into());
            }
            Some(false) => {
                op.phase = ZamaOperationPhase::Failed;
                op.needs_reconcile_on_reopen = false;
                op.error_message = Some(format!("Transaction reverted onchain{block_label}."));
                op.note = Some(format!("Reverted onchain{block_label}."));
            }
            Some(true) => {
                op.needs_reconcile_on_reopen = false;
                op.error_message = None;
                if op.kind == ZamaOperationKind::ConvertToPublic && !matches_finalize {
                    op.phase = ZamaOperationPhase::WaitingForFinalization;
                    op.note = Some(format!(
                        "Unwrap confirmed onchain{block_label}; awaiting Zama relayer finalization proof."
                    ));
                } else {
                    op.phase = ZamaOperationPhase::Complete;
                    op.note = Some(format!("Confirmed onchain{block_label}."));
                }
            }
        }
        op.updated_at = now.to_rfc3339();
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Genuine Two-Phase ApprovalBindingV3 (Review Mint -> Execution Revalidation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaApprovalIntent {
    pub network: ZamaNetwork,
    pub kind: ZamaOperationKind,
    pub stage: ApprovalStage,
    pub wrapper_address: String,
    pub recipient_or_target: String,
    pub plaintext_amount_atomic: String,
    pub max_fee_wei: String,
    pub max_cost_micro_usd: u64,
    pub currency: String,
    pub prepared_tx_digest: String,
}

impl ZamaApprovalIntent {
    pub fn canonical_intent_digest(&self) -> Result<String, ZamaError> {
        let wrapper = validate_evm_address(&self.wrapper_address, "wrapperAddress")?;
        let target = validate_evm_address(&self.recipient_or_target, "recipientOrTarget")?;
        if !matches!(
            self.kind,
            ZamaOperationKind::GrantDecryption
                | ZamaOperationKind::RevokeDecryption
                | ZamaOperationKind::SetOperator
                | ZamaOperationKind::RevokeOperator
        ) {
            let _ = validate_positive_atomic_u128(&self.plaintext_amount_atomic, "amountAtomic")?;
        }
        let prepared = self.prepared_tx_digest.trim();
        if !prepared.starts_with("sha256:")
            || prepared.len() != 71
            || !prepared[7..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ZamaError::ApprovalRevalidationFailed {
                code: "invalid_prepared_tx_digest".into(),
                message:
                    "preparedTxDigest must be a valid sha256:<64-hex> prepared transaction digest"
                        .into(),
            });
        }
        sha256_prefixed_jcs(&json!({
            "currency": self.currency.trim().to_ascii_uppercase(),
            "kind": self.kind,
            "maxFeeWei": self.max_fee_wei.trim(),
            "network": self.network.as_str(),
            "plaintextAmountAtomic": self.plaintext_amount_atomic.trim(),
            "preparedTxDigest": prepared,
            "recipientOrTarget": target.to_ascii_lowercase(),
            "schema": "cloak.zama.intent.v1",
            "stage": self.stage,
            "wrapperAddress": wrapper.to_ascii_lowercase(),
        }))
        .map_err(|e| ZamaError::ApprovalRevalidationFailed {
            code: "jcs_canonicalization_failed".into(),
            message: e.to_string(),
        })
    }

    pub fn destination_key(&self) -> String {
        format!(
            "zama:{}:{}",
            self.network.as_str(),
            self.wrapper_address.trim().to_ascii_lowercase()
        )
    }

    pub fn operation_kind_key(&self) -> &'static str {
        match self.kind {
            ZamaOperationKind::MakeConfidential => "zama.make_confidential",
            ZamaOperationKind::ConfidentialTransfer => "zama.confidential_transfer",
            ZamaOperationKind::ConvertToPublic => "zama.convert_to_public",
            ZamaOperationKind::GrantDecryption => "zama.grant_decryption",
            ZamaOperationKind::RevokeDecryption => "zama.revoke_decryption",
            ZamaOperationKind::SetOperator => "zama.set_operator",
            ZamaOperationKind::RevokeOperator => "zama.revoke_operator",
        }
    }
}

pub fn mint_zama_approval_binding(
    intent: &ZamaApprovalIntent,
    live_policy: &PolicySnapshot,
    approving_principal_id: Uuid,
    approving_device_id: &str,
    ttl_seconds: i64,
    now: DateTime<Utc>,
) -> Result<ApprovalBindingV3, ZamaError> {
    if approving_principal_id.is_nil() {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "missing_approving_principal".into(),
            message: "approvingPrincipalId must be a non-nil owner principal UUID".into(),
        });
    }
    let digest = intent.canonical_intent_digest()?;
    let ttl = ttl_seconds.clamp(30, 900);
    Ok(ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: Uuid::new_v4(),
        operation_kind: intent.operation_kind_key().into(),
        stage: intent.stage,
        destination: intent.destination_key(),
        artifact_or_args_sha256: digest,
        max_cost_micro_usd: intent.max_cost_micro_usd,
        currency: intent.currency.trim().to_ascii_uppercase(),
        expires_at_rfc3339: (now + Duration::seconds(ttl)).to_rfc3339(),
        policy_epoch: live_policy.policy_epoch,
        posture_hash: live_policy.posture_hash.clone(),
        challenge_nonce: Uuid::new_v4().to_string(),
        approving_principal_id,
        approving_device_id: approving_device_id.to_string(),
    })
}

pub fn verify_zama_approval_for_execution(
    binding: &ApprovalBindingV3,
    live_intent: &ZamaApprovalIntent,
    live_policy: &PolicySnapshot,
    actual_cost_micro_usd: u64,
    now: DateTime<Utc>,
) -> Result<(), ZamaError> {
    if binding.approving_principal_id.is_nil() {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "missing_approving_principal".into(),
            message: "ApprovalBindingV3 approvingPrincipalId cannot be nil".into(),
        });
    }
    let live_digest = live_intent.canonical_intent_digest()?;
    let dest = live_intent.destination_key();
    let input = ExecutionRevalidationInput {
        live_policy,
        expected_operation_kind: live_intent.operation_kind_key(),
        expected_stage: live_intent.stage,
        expected_destination: &dest,
        live_artifact_or_args_sha256: &live_digest,
        actual_cost_micro_usd,
        expected_currency: &live_intent.currency,
        now,
    };
    verify_approval_binding_for_execution(binding, &input).map_err(|e| {
        ZamaError::ApprovalRevalidationFailed {
            code: e.code().to_string(),
            message: e.to_string(),
        }
    })
}

fn require_live_policy_snapshot(
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, ZamaError> {
    PolicyEpochStore::open(data_dir)
        .current(now)
        .map_err(|e| ZamaError::ApprovalRevalidationFailed {
            code: "policy_epoch_store_error".into(),
            message: e.to_string(),
        })?
        .ok_or_else(|| ZamaError::ApprovalRevalidationFailed {
            code: "policy_epoch_uninitialized".into(),
            message: "Live PolicyEpochStore is uninitialized — sync security posture before authorizing Zama actions.".into(),
        })
}

fn validate_pending_proposal_for_intent(
    journal: &ZamaJournal,
    prop_id: &str,
    intent: &ZamaApprovalIntent,
    live_policy: &PolicySnapshot,
    now: DateTime<Utc>,
) -> Result<(), ZamaError> {
    let Some(prop) = journal.proposals.iter().find(|p| p.proposal_id == prop_id) else {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "proposal_not_found".into(),
            message: format!("Unknown Zama agent proposal '{prop_id}'."),
        });
    };
    if prop.status != ZamaProposalStatus::PendingOwnerApproval {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "proposal_not_pending".into(),
            message: "Proposal is no longer pending owner approval.".into(),
        });
    }
    let expired = DateTime::parse_from_rfc3339(&prop.expires_at)
        .map(|exp| exp.with_timezone(&Utc) <= now)
        .unwrap_or(true);
    if expired {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "proposal_expired".into(),
            message: "Proposal expired — ask the agent to prepare a fresh proposal.".into(),
        });
    }
    if prop.policy_epoch > 0 && prop.policy_epoch != live_policy.policy_epoch {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "policy_epoch_drift".into(),
            message: "Security policy epoch changed since proposal preparation.".into(),
        });
    }
    if prop.network != intent.network
        || !prop
            .wrapper_address
            .eq_ignore_ascii_case(&intent.wrapper_address)
        || !prop
            .recipient
            .eq_ignore_ascii_case(&intent.recipient_or_target)
        || prop.amount_atomic.trim() != intent.plaintext_amount_atomic.trim()
    {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "proposal_intent_mismatch".into(),
            message: "Execution intent does not match the prepared agent proposal.".into(),
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_zama_action_preconditions(
    data_dir: &Path,
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
    has_user_relayer_api_key: bool,
    intent: &ZamaApprovalIntent,
    source_proposal_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, ZamaError> {
    let egress = evaluate_zama_egress(
        profile,
        offline_enforced,
        prefer_tor,
        tor_socks_proxy,
        intent.network,
        has_user_relayer_api_key,
    );
    if !egress.allowed {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: egress.code,
            message: egress
                .reason
                .unwrap_or_else(|| "Zama action blocked by live security posture.".into()),
        });
    }
    let journal = load_zama_journal_read_only(data_dir)?;
    if !has_verified_valid_wrapper(&journal, intent.network, &intent.wrapper_address) {
        return Err(ZamaError::WrapperRevokedOrInvalid);
    }
    let live_policy = require_live_policy_snapshot(data_dir, now)?;
    if let Some(prop_id) = source_proposal_id {
        validate_pending_proposal_for_intent(&journal, prop_id, intent, &live_policy, now)?;
    }
    Ok(live_policy)
}

/// Phase 1 (Review time): validates live egress, `VerifiedValid` wrapper status, initialized
/// live `PolicyEpochStore`, and any `source_proposal_id`, then mints an `ApprovalBindingV3`.
#[allow(clippy::too_many_arguments)]
pub fn prepare_zama_approval_review(
    data_dir: &Path,
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
    has_user_relayer_api_key: bool,
    intent: &ZamaApprovalIntent,
    source_proposal_id: Option<&str>,
    approving_principal_id: Uuid,
    approving_device_id: &str,
    ttl_seconds: i64,
    now: DateTime<Utc>,
) -> Result<ApprovalBindingV3, ZamaError> {
    let live_policy = validate_zama_action_preconditions(
        data_dir,
        profile,
        offline_enforced,
        prefer_tor,
        tor_socks_proxy,
        has_user_relayer_api_key,
        intent,
        source_proposal_id,
        now,
    )?;
    mint_zama_approval_binding(
        intent,
        &live_policy,
        approving_principal_id,
        approving_device_id,
        ttl_seconds,
        now,
    )
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaExecuteRequest {
    pub binding: ApprovalBindingV3,
    pub intent: ZamaApprovalIntent,
    pub asset_symbol: String,
    #[serde(default)]
    pub underlying_token: Option<String>,
    #[serde(default)]
    pub unwrap_request_id: Option<String>,
    #[serde(default)]
    pub burnt_amount_handle: Option<String>,
    #[serde(default)]
    pub existing_op_id: Option<String>,
    #[serde(default)]
    pub source_proposal_id: Option<String>,
    /// Real signed/broadcast 32-byte transaction hash; REQUIRED to record Submitted/Complete state.
    pub broadcast_tx_hash: String,
    pub actual_cost_micro_usd: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaAuthorizeOutcome {
    pub approval_binding_digest: String,
    pub operation: ZamaOperationRecord,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaStageSignedOpRequest {
    pub network: ZamaNetwork,
    pub kind: ZamaOperationKind,
    pub stage: ApprovalStage,
    pub asset_symbol: String,
    pub wrapper_address: String,
    #[serde(default)]
    pub underlying_token: Option<String>,
    pub recipient: String,
    pub plaintext_amount_atomic: String,
    pub tx_hash: String,
    #[serde(default)]
    pub unwrap_request_id: Option<String>,
    #[serde(default)]
    pub burnt_amount_handle: Option<String>,
    #[serde(default)]
    pub existing_op_id: Option<String>,
    pub approval_binding_digest: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// Persists an in-flight `ZamaOperationRecord` with deterministic `signed.txHash` and
/// `needs_reconcile_on_reopen = true` BEFORE `broadcastRawTransaction`, ensuring crash-safe
/// recovery even if broadcast, step-2 confirmation, or post-broadcast networking fails.
pub fn stage_zama_signed_operation(
    data_dir: &Path,
    req: ZamaStageSignedOpRequest,
    now: DateTime<Utc>,
) -> Result<ZamaOperationRecord, ZamaError> {
    let tx_hash = validate_tx_hash(&req.tx_hash, "txHash")?;
    let wrapper = validate_evm_address(&req.wrapper_address, "wrapperAddress")?;
    let recipient = validate_evm_address(&req.recipient, "recipient")?;
    if let Some(ref op_id) = req.existing_op_id {
        return mutate_zama_op(data_dir, op_id, |op| {
            if req.stage == ApprovalStage::FinalPublish {
                op.finalize_tx_hash = Some(tx_hash.clone());
            } else {
                op.tx_hash = Some(tx_hash.clone());
            }
            op.approval_binding_digest = Some(req.approval_binding_digest.clone());
            op.needs_reconcile_on_reopen = true;
            op.note = req
                .note
                .clone()
                .or_else(|| Some("Signed transaction staged before broadcast.".into()));
            op.updated_at = now.to_rfc3339();
            Ok(())
        });
    }
    let now_str = now.to_rfc3339();
    let record = ZamaOperationRecord {
        op_id: format!("zop_{}", Uuid::new_v4().simple()),
        network: req.network,
        kind: req.kind,
        phase: ZamaOperationPhase::Confirming,
        asset_symbol: req.asset_symbol,
        wrapper_address: wrapper,
        underlying_token: req.underlying_token,
        recipient: Some(recipient),
        public_transition_amount_atomic: if req.kind == ZamaOperationKind::ConfidentialTransfer {
            None
        } else {
            Some(req.plaintext_amount_atomic)
        },
        tx_hash: Some(tx_hash),
        unwrap_request_id: req.unwrap_request_id,
        burnt_amount_handle: req.burnt_amount_handle,
        finalize_tx_hash: None,
        approval_binding_digest: Some(req.approval_binding_digest),
        needs_reconcile_on_reopen: true,
        note: req
            .note
            .or_else(|| Some("Signed transaction staged before broadcast.".into())),
        error_message: None,
        created_at: now_str.clone(),
        updated_at: now_str,
    };
    record_zama_operation(data_dir, record)
}

/// Transitions a previously staged signed operation after RPC broadcast succeeds without
/// re-checking post-broadcast approval TTL or live Tor posture.
pub fn mark_zama_operation_broadcast(
    data_dir: &Path,
    op_id: &str,
    tx_hash: &str,
    stage: ApprovalStage,
    source_proposal_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ZamaOperationRecord, ZamaError> {
    let validated_hash = validate_tx_hash(tx_hash, "txHash")?;
    let op = mutate_zama_op(data_dir, op_id, |op| {
        if stage == ApprovalStage::FinalPublish {
            op.finalize_tx_hash = Some(validated_hash.clone());
            op.phase = ZamaOperationPhase::Confirming;
            op.note = Some("Broadcast unwrap finalization; awaiting onchain confirmation.".into());
        } else {
            op.tx_hash = Some(validated_hash.clone());
            op.phase = if op.kind == ZamaOperationKind::ConvertToPublic {
                ZamaOperationPhase::WaitingForFinalization
            } else {
                ZamaOperationPhase::Submitted
            };
            op.note = Some("Broadcast with verified ApprovalBindingV3.".into());
        }
        op.needs_reconcile_on_reopen = true;
        op.error_message = None;
        op.updated_at = now.to_rfc3339();
        Ok(())
    })?;
    if let Some(prop_id) = source_proposal_id {
        let _ = update_zama_proposal_status(data_dir, prop_id, ZamaProposalStatus::Approved);
    }
    Ok(op)
}

/// Phase 2 (Execution time): re-reads live `PolicyEpochStore`, verifies a previously-minted
/// `ApprovalBindingV3` against live policy + verified wrapper + real `broadcast_tx_hash`, and
/// records the live onchain operation in `ZamaJournal`.
#[allow(clippy::too_many_arguments)]
pub fn execute_verified_zama_action(
    data_dir: &Path,
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
    has_user_relayer_api_key: bool,
    req: ZamaExecuteRequest,
    now: DateTime<Utc>,
) -> Result<ZamaAuthorizeOutcome, ZamaError> {
    let tx_hash = validate_tx_hash(&req.broadcast_tx_hash, "broadcastTxHash")?;
    let live_policy = validate_zama_action_preconditions(
        data_dir,
        profile,
        offline_enforced,
        prefer_tor,
        tor_socks_proxy,
        has_user_relayer_api_key,
        &req.intent,
        req.source_proposal_id.as_deref(),
        now,
    )?;
    verify_zama_approval_for_execution(
        &req.binding,
        &req.intent,
        &live_policy,
        req.actual_cost_micro_usd,
        now,
    )?;
    let binding_digest =
        req.binding
            .canonical_sha256()
            .map_err(|e| ZamaError::ApprovalRevalidationFailed {
                code: "jcs_error".into(),
                message: e.to_string(),
            })?;

    let operation = if req.intent.stage == ApprovalStage::FinalPublish
        && let Some(ref op_id) = req.existing_op_id
    {
        complete_unwrap_finalization(
            data_dir,
            op_id,
            Some(&tx_hash),
            false,
            Some(&binding_digest),
            now,
        )?
    } else {
        let phase = if req.intent.kind == ZamaOperationKind::ConvertToPublic {
            ZamaOperationPhase::WaitingForFinalization
        } else {
            ZamaOperationPhase::Submitted
        };
        let now_str = now.to_rfc3339();
        let record = ZamaOperationRecord {
            op_id: format!("zop_{}", Uuid::new_v4().simple()),
            network: req.intent.network,
            kind: req.intent.kind,
            phase,
            asset_symbol: req.asset_symbol,
            wrapper_address: req.intent.wrapper_address.clone(),
            underlying_token: req.underlying_token,
            recipient: Some(req.intent.recipient_or_target.clone()),
            public_transition_amount_atomic: if req.intent.kind
                == ZamaOperationKind::ConfidentialTransfer
            {
                None
            } else {
                Some(req.intent.plaintext_amount_atomic.clone())
            },
            tx_hash: Some(tx_hash),
            unwrap_request_id: req.unwrap_request_id,
            burnt_amount_handle: req.burnt_amount_handle,
            finalize_tx_hash: None,
            approval_binding_digest: Some(binding_digest.clone()),
            needs_reconcile_on_reopen: false,
            note: Some("Broadcast with verified ApprovalBindingV3.".into()),
            error_message: None,
            created_at: now_str.clone(),
            updated_at: now_str,
        };
        record_zama_operation(data_dir, record)?
    };
    if let Some(ref prop_id) = req.source_proposal_id {
        let _ = update_zama_proposal_status(data_dir, prop_id, ZamaProposalStatus::Approved);
    }
    Ok(ZamaAuthorizeOutcome {
        approval_binding_digest: binding_digest,
        operation,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_zama_agent_proposal(
    network: ZamaNetwork,
    asset_symbol: &str,
    wrapper_address: &str,
    recipient: &str,
    amount_atomic: &str,
    max_fee_wei: &str,
    max_cost_micro_usd: u64,
    proposed_by: &str,
    rationale: &str,
    profile: SecurityProfile,
    offline_enforced: bool,
    policy_epoch: u64,
    disclosure: ZamaDisclosureSummary,
    ttl_seconds: i64,
    now: DateTime<Utc>,
) -> Result<ZamaAgentProposal, ZamaError> {
    let wrapper = validate_evm_address(wrapper_address, "wrapperAddress")?;
    let target = validate_evm_address(recipient, "recipient")?;
    let _ = validate_positive_atomic_u128(amount_atomic, "amountAtomic")?;
    let _ = validate_positive_atomic_u128(max_fee_wei, "maxFeeWei")?;
    let posture_hash = compute_posture_hash(profile, offline_enforced, policy_epoch);
    let plan_payload = json!({
        "assetSymbol": asset_symbol,
        "network": network.as_str(),
        "recipient": target.to_ascii_lowercase(),
        "wrapperAddress": wrapper.to_ascii_lowercase(),
    });
    let funding_envelope = json!({
        "amountAtomic": amount_atomic.trim(),
        "maxCostMicroUsd": max_cost_micro_usd,
        "maxFeeWei": max_fee_wei.trim(),
    });
    let digests = mint_two_step_jcs_digests(
        "zama",
        "confidential_transfer",
        policy_epoch,
        &posture_hash,
        &plan_payload,
        &funding_envelope,
    )
    .map_err(|e| ZamaError::ApprovalRevalidationFailed {
        code: "proposal_digest_failed".into(),
        message: e.to_string(),
    })?;
    let ttl = ttl_seconds.clamp(60, 3_600);
    Ok(ZamaAgentProposal {
        proposal_id: format!("zama_prop_{}", Uuid::new_v4().simple()),
        batch_id: None,
        batch_label: None,
        network,
        asset_symbol: asset_symbol.trim().to_string(),
        wrapper_address: wrapper,
        recipient: target,
        amount_atomic: amount_atomic.trim().to_string(),
        max_fee_wei: max_fee_wei.trim().to_string(),
        max_cost_micro_usd,
        proposed_by: proposed_by.trim().to_string(),
        rationale: rationale.trim().to_string(),
        status: ZamaProposalStatus::PendingOwnerApproval,
        policy_epoch,
        posture_hash,
        step_a_digest: digests.step_a_digest,
        step_b_digest: digests.step_b_digest,
        disclosure,
        created_at: now.to_rfc3339(),
        expires_at: (now + Duration::seconds(ttl)).to_rfc3339(),
    })
}

pub fn persist_verified_wrapper(
    data_dir: &Path,
    network: ZamaNetwork,
    underlying_token: &str,
    registry_is_valid: bool,
    returned_wrapper: Option<&str>,
    observer_policy: Option<ZamaTokenObserverPolicy>,
    now: DateTime<Utc>,
) -> Result<
    (
        ZamaWrapperVerificationStatus,
        Option<String>,
        ZamaTokenObserverPolicy,
        String,
    ),
    ZamaError,
> {
    let (status, wrapper) =
        verify_wrapper_registry_lookup(underlying_token, registry_is_valid, returned_wrapper)?;
    let checked_at = now.to_rfc3339();
    let observer = observer_policy.unwrap_or_else(|| ZamaTokenObserverPolicy::Unknown {
        reason: "Observer contract probe unavailable or unsupported.".into(),
        holder_revocable: false,
    });
    if let Some(ref wrapper_addr) = wrapper {
        let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir));
        let entry = ZamaVerifiedWrapperCache {
            network,
            underlying_address: underlying_token.to_string(),
            wrapper_address: wrapper_addr.clone(),
            verification_status: status,
            observer_policy: observer.clone(),
            checked_at: checked_at.clone(),
        };
        journal
            .mutate(|j| {
                if let Some(existing) = j.verified_wrappers.iter_mut().find(|w| {
                    w.network == network
                        && w.underlying_address.eq_ignore_ascii_case(underlying_token)
                }) {
                    *existing = entry;
                } else {
                    j.verified_wrappers.push(entry);
                }
                Ok(())
            })
            .map_err(|e| ZamaError::JournalIo(e.to_string()))?;
    }
    Ok((status, wrapper, observer, checked_at))
}

pub fn update_zama_proposal_status(
    data_dir: &Path,
    proposal_id: &str,
    status: ZamaProposalStatus,
) -> Result<ZamaAgentProposal, ZamaError> {
    let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir));
    journal
        .mutate(|j| {
            let Some(prop) = j
                .proposals
                .iter_mut()
                .find(|x| x.proposal_id == proposal_id)
            else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "proposal not found",
                ));
            };
            prop.status = status;
            Ok(prop.clone())
        })
        .map_err(|e| ZamaError::JournalIo(e.to_string()))
}

pub fn dismiss_zama_proposal_batch(data_dir: &Path, batch_id: &str) -> Result<usize, ZamaError> {
    let trimmed = batch_id.trim();
    if trimmed.is_empty() {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: "invalid_batch_id".into(),
            message: "batchId must be non-empty".into(),
        });
    }
    let journal = OwnerOnlyJournal::<ZamaJournal>::new(default_zama_journal_path(data_dir));
    journal
        .mutate(|j| {
            let mut count = 0usize;
            for prop in &mut j.proposals {
                if prop.batch_id.as_deref() == Some(trimmed)
                    && prop.status == ZamaProposalStatus::PendingOwnerApproval
                {
                    prop.status = ZamaProposalStatus::Dismissed;
                    count += 1;
                }
            }
            Ok(count)
        })
        .map_err(|e| ZamaError::JournalIo(e.to_string()))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaAccessGrantRequest {
    pub action: String,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub target_address: Option<String>,
    #[serde(default)]
    pub wrapper_address: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub grant_id: Option<String>,
    #[serde(default)]
    pub expires_at_unix: Option<i64>,
    #[serde(default)]
    pub allow_wildcard: bool,
    #[serde(default)]
    pub allow_unbounded_expiry: bool,
    /// Required for onchain permission mutations (`grant_operator`, `revoke_operator`,
    /// `grant_decryption`, `revoke_decryption`). Never mark onchain state changed without it.
    #[serde(default)]
    pub broadcast_tx_hash: Option<String>,
}

fn push_zama_grant<T: Serialize + Clone>(
    data_dir: &Path,
    grant: T,
    select: impl FnOnce(&mut ZamaJournal) -> &mut Vec<T>,
) -> Result<serde_json::Value, ZamaError> {
    let saved = mutate_zama_journal(data_dir, |j| {
        let list = select(j);
        list.insert(0, grant.clone());
        list.truncate(ZAMA_MAX_GRANTS);
        Ok(grant)
    })?;
    serde_json::to_value(saved).map_err(|e| ZamaError::JournalIo(e.to_string()))
}

fn revoke_zama_grant(
    data_dir: &Path,
    revoke_fn: impl FnOnce(&mut ZamaJournal) -> bool,
) -> Result<serde_json::Value, ZamaError> {
    let revoked = mutate_zama_journal(data_dir, |j| Ok(revoke_fn(j)))?;
    Ok(json!({ "revoked": revoked }))
}

/// Manages local agent balance grants directly, while requiring a real `broadcast_tx_hash` for
/// any onchain ERC-7984 operator or delegated-decryption change so Cloak never fakes revocation.
pub fn manage_zama_access_grant(
    data_dir: &Path,
    req: ZamaAccessGrantRequest,
    now: DateTime<Utc>,
) -> Result<serde_json::Value, ZamaError> {
    let require_onchain_tx = |action: &'static str| -> Result<String, ZamaError> {
        let raw = req
            .broadcast_tx_hash
            .as_deref()
            .ok_or(ZamaError::OnchainTxHashRequired { action })?;
        validate_tx_hash(raw, "broadcastTxHash")
    };
    let grant_id = req.grant_id.as_deref().unwrap_or("");
    match req.action.as_str() {
        "grant_decryption" => {
            let _tx = require_onchain_tx("grant_decryption")?;
            let delegate = validate_evm_address(
                req.target_address.as_deref().unwrap_or(""),
                "delegateAddress",
            )?;
            if req.expires_at_unix.is_none() && !req.allow_unbounded_expiry {
                return Err(ZamaError::ExpiryRequiredByDefault);
            }
            let scope = if let Some(w) = req
                .wrapper_address
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                ZamaDecryptionScope::ContractScoped {
                    wrapper_address: validate_evm_address(w, "wrapperAddress")?,
                }
            } else if req.allow_wildcard {
                ZamaDecryptionScope::WildcardAllContracts
            } else {
                return Err(ZamaError::WildcardOptInRequired);
            };
            let grant = ZamaDecryptionGrant {
                grant_id: format!("zdec_{}", Uuid::new_v4().simple()),
                delegate_address: delegate,
                label: req.label.unwrap_or_else(|| "Authorized viewer".into()),
                scope,
                expires_at_unix: req.expires_at_unix,
                status: ZamaGrantStatus::Active,
                holder_revocable: true,
            };
            push_zama_grant(data_dir, grant, |j| &mut j.decryption_grants)
        }
        "revoke_decryption" => {
            let _tx = require_onchain_tx("revoke_decryption")?;
            revoke_zama_grant(data_dir, |j| {
                j.decryption_grants
                    .iter_mut()
                    .find(|x| x.grant_id == grant_id)
                    .map(|g| g.status = ZamaGrantStatus::Revoked)
                    .is_some()
            })
        }
        "grant_operator" => {
            let _tx = require_onchain_tx("grant_operator")?;
            let operator = validate_evm_address(
                req.target_address.as_deref().unwrap_or(""),
                "operatorAddress",
            )?;
            let wrapper = validate_evm_address(
                req.wrapper_address.as_deref().unwrap_or(""),
                "wrapperAddress",
            )?;
            let valid_until = req
                .expires_at_unix
                .ok_or(ZamaError::ExpiryRequiredByDefault)?;
            let grant = ZamaOperatorGrant {
                grant_id: format!("zop_{}", Uuid::new_v4().simple()),
                operator_address: operator,
                label: req.label.unwrap_or_else(|| "Approved spender".into()),
                wrapper_address: wrapper,
                valid_until_unix: valid_until,
                status: ZamaGrantStatus::Active,
                holder_revocable: true,
                budget_cap_caveat: "A time-limited ERC-7984 operator grant does not enforce a spending budget onchain.".into(),
            };
            push_zama_grant(data_dir, grant, |j| &mut j.operator_grants)
        }
        "revoke_operator" => {
            let _tx = require_onchain_tx("revoke_operator")?;
            revoke_zama_grant(data_dir, |j| {
                j.operator_grants
                    .iter_mut()
                    .find(|x| x.grant_id == grant_id)
                    .map(|g| g.status = ZamaGrantStatus::Revoked)
                    .is_some()
            })
        }
        "grant_agent_balance" => {
            let network = req
                .network
                .as_deref()
                .map(ZamaNetwork::parse)
                .transpose()?
                .unwrap_or(ZamaNetwork::Sepolia);
            let wrapper = validate_evm_address(
                req.wrapper_address.as_deref().unwrap_or(""),
                "wrapperAddress",
            )?;
            let caller = req
                .label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(ZamaError::InvalidAmount {
                    field: "callerLabel",
                })?
                .to_string();
            let expires = req
                .expires_at_unix
                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
                .unwrap_or_else(|| now + Duration::minutes(30));
            let grant = ZamaAgentBalanceGrant {
                grant_id: format!("zbal_{}", Uuid::new_v4().simple()),
                caller_label: caller,
                network,
                wrapper_address: wrapper,
                granted_at: now.to_rfc3339(),
                expires_at: expires.to_rfc3339(),
                revoked: false,
            };
            push_zama_grant(data_dir, grant, |j| &mut j.agent_balance_grants)
        }
        "revoke_agent_balance" => revoke_zama_grant(data_dir, |j| {
            j.agent_balance_grants
                .iter_mut()
                .find(|x| x.grant_id == grant_id)
                .map(|g| g.revoked = true)
                .is_some()
        }),
        other => Err(ZamaError::ApprovalRevalidationFailed {
            code: "unknown_access_action".into(),
            message: format!("unknown Zama access action '{other}'"),
        }),
    }
}
