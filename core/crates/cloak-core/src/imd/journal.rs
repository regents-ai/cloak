//! Durable pre-dispatch operation journal, full-width 256-bit atomic token spend policy,
//! in-flight Permit2 lock, sealed bearer-token custody, secondary RPC SSRF guard, and
//! crash/restart order reconciliation for Cloak Work → IMD (PR 4 paid-requester core).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rand::RngCore;
use rand::rngs::OsRng;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::imd::eip712::{
    IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, ImdPaymentError, ReviewedPaymentInput,
    canonicalize_u256_decimal, checksum_addr, parse_u256_be, u256_checked_add, u256_is_zero,
    u256_to_decimal,
};
use crate::integration_kit::{IntegrationHttp, TYPED_STORE_MAX_BYTES, TypedStore};
use crate::spend_guard::OperationLifecycleStage;
use crate::storage::{SecretStore, StorageError, remove_file_if_exists};

const IMD_BEARER_AAD: &[u8] = b"cloak-imd-bearer-v1";
const JOURNAL_LABEL: &str = "IMD payment journal";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ImdJournalError {
    #[error("IMD payment journal is corrupted and kept intact without overwriting: {0}")]
    CorruptedJournal(String),
    #[error("duplicate IMD operation or requestKey '{0}'; reconcile instead of double-buying")]
    DuplicateOperation(String),
    #[error("IMD operation '{0}' not found")]
    OperationNotFound(String),
    #[error("invalid IMD operation state transition: {0}")]
    InvalidStateTransition(String),
    #[error("Ethereum Mainnet payment requires explicit mainnet opt-in confirmation")]
    MainnetOptInRequired,
    #[error("chain {0} is not in the IMD payment allowlist")]
    DisallowedChain(u64),
    #[error("token {token} on chain {chain_id} is not in the IMD payment allowlist")]
    DisallowedToken { chain_id: u64, token: String },
    #[error("recipient {0} is not in the IMD payment allowlist")]
    DisallowedRecipient(String),
    #[error("amount {requested} exceeds per-request cap {cap}")]
    ExceedsPerRequestCap { requested: String, cap: String },
    #[error("projected spend {projected} exceeds cumulative cap {cap}")]
    ExceedsCumulativeCap { projected: String, cap: String },
    #[error("Permit2 allowance changes are blocked while an IMD payment is pending or uncertain")]
    Permit2ChangeBlockedWhileUncertain,
    #[error("secondary RPC URL rejected by SSRF guard: {0}")]
    InvalidSecondaryRpcUrl(String),
    #[error("invalid IMD payment parameter: {0}")]
    Payment(#[from] ImdPaymentError),
    #[error("IMD storage error: {0}")]
    Storage(String),
}

impl From<StorageError> for ImdJournalError {
    fn from(v: StorageError) -> Self { Self::Storage(v.to_string()) }
}
impl From<std::io::Error> for ImdJournalError {
    fn from(v: std::io::Error) -> Self { Self::Storage(v.to_string()) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OrderPaymentTrack {
    NotRequired,
    Quoted,
    SignedPending,
    Confirmed { tx_hash: Option<String>, amount_atomic: String, payer: String },
    Uncertain { reason: String },
    Failed { reason: String },
    Refunded { tx_hash: Option<String> },
}

impl OrderPaymentTrack {
    pub const fn lifecycle_stage(&self) -> OperationLifecycleStage {
        match self {
            Self::NotRequired => OperationLifecycleStage::Prepared,
            Self::Quoted => OperationLifecycleStage::Reserved,
            Self::SignedPending => OperationLifecycleStage::PossiblySent,
            Self::Confirmed { .. } | Self::Refunded { .. } => OperationLifecycleStage::Verified,
            Self::Uncertain { .. } => OperationLifecycleStage::NeedsReconciliation,
            Self::Failed { .. } => OperationLifecycleStage::Cancelled,
        }
    }

    pub const fn is_terminal(&self) -> bool { matches!(self, Self::Confirmed { .. } | Self::Refunded { .. }) }
    pub const fn reserves_spend_cap(&self) -> bool { matches!(self, Self::Quoted | Self::SignedPending | Self::Uncertain { .. }) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OrderAdmissionTrack {
    NotSubmitted,
    Pending,
    Accepted { job_id: Option<Uuid>, goal_id: Option<Uuid> },
    RefusedAfterPayment { reason: String, refund_status: String },
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdTokenCapRule {
    pub chain_id: u64,
    pub token_address: String,
    pub per_request_cap_atomic: String,
    pub cumulative_cap_atomic: String,
    pub cumulative_spent_atomic: String,
}

impl ImdTokenCapRule {
    pub fn key(chain_id: u64, token_address: &str) -> String {
        format!("{chain_id}:{}", token_address.trim().to_ascii_lowercase())
    }

    pub fn new(
        chain_id: u64,
        token_address: &str,
        per_request_cap_atomic: &str,
        cumulative_cap_atomic: &str,
    ) -> Result<Self, ImdJournalError> {
        let (per_req, cum) = (canonicalize_u256_decimal(per_request_cap_atomic)?, canonicalize_u256_decimal(cumulative_cap_atomic)?);
        if parse_u256_be(&per_req)? > parse_u256_be(&cum)? {
            return Err(ImdPaymentError::InvalidUint256("per-request cap cannot exceed cumulative cap".into()).into());
        }
        Ok(Self {
            chain_id, token_address: checksum_addr(token_address)?,
            per_request_cap_atomic: per_req, cumulative_cap_atomic: cum, cumulative_spent_atomic: "0".into(),
        })
    }
}

/// Full-width 256-bit atomic token spend policy (strict allowlists, zero micro-USD coercion).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdTokenSpendPolicy {
    pub allowed_chains: Vec<u64>,
    pub allowed_recipients: Vec<String>,
    pub mainnet_opt_in_required: bool,
    pub rules: BTreeMap<String, ImdTokenCapRule>,
}

impl Default for ImdTokenSpendPolicy {
    fn default() -> Self {
        Self {
            allowed_chains: vec![IMD_MAINNET_CHAIN_ID], allowed_recipients: Vec::new(),
            mainnet_opt_in_required: true, rules: BTreeMap::new(),
        }
    }
}

impl ImdTokenSpendPolicy {
    pub fn with_mainnet_imd_caps(
        recipient: &str,
        per_request_cap_atomic: &str,
        cumulative_cap_atomic: &str,
    ) -> Result<Self, ImdJournalError> {
        let mut policy = Self::default();
        policy.allowed_recipients.push(checksum_addr(recipient)?);
        let rule = ImdTokenCapRule::new(IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, per_request_cap_atomic, cumulative_cap_atomic)?;
        policy.rules.insert(ImdTokenCapRule::key(IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN), rule);
        Ok(policy)
    }

    pub fn check_spend_with_pending(
        &self,
        chain_id: u64,
        token_address: &str,
        recipient: &str,
        amount_atomic: &str,
        pending_in_flight: [u8; 32],
        mainnet_opt_in: bool,
    ) -> Result<String, ImdJournalError> {
        if chain_id == IMD_MAINNET_CHAIN_ID && self.mainnet_opt_in_required && !mainnet_opt_in {
            return Err(ImdJournalError::MainnetOptInRequired);
        }
        if !self.allowed_chains.contains(&chain_id) { return Err(ImdJournalError::DisallowedChain(chain_id)); }
        let (token, recip) = (checksum_addr(token_address)?, checksum_addr(recipient)?);
        if !self.allowed_recipients.iter().any(|r| r.eq_ignore_ascii_case(&recip)) {
            return Err(ImdJournalError::DisallowedRecipient(recip));
        }
        let rule = self.rules.get(&ImdTokenCapRule::key(chain_id, &token))
            .ok_or(ImdJournalError::DisallowedToken { chain_id, token })?;
        let amt = parse_u256_be(amount_atomic)?;
        if u256_is_zero(&amt) {
            return Err(ImdPaymentError::InvalidUint256("spend amount must be > 0".into()).into());
        }
        if amt > parse_u256_be(&rule.per_request_cap_atomic)? {
            return Err(ImdJournalError::ExceedsPerRequestCap {
                requested: u256_to_decimal(&amt), cap: rule.per_request_cap_atomic.clone(),
            });
        }
        let committed = u256_checked_add(parse_u256_be(&rule.cumulative_spent_atomic)?, pending_in_flight)
            .ok_or(ImdPaymentError::Uint256Overflow)?;
        let projected = u256_checked_add(committed, amt).ok_or(ImdPaymentError::Uint256Overflow)?;
        if projected > parse_u256_be(&rule.cumulative_cap_atomic)? {
            return Err(ImdJournalError::ExceedsCumulativeCap {
                projected: u256_to_decimal(&projected), cap: rule.cumulative_cap_atomic.clone(),
            });
        }
        Ok(u256_to_decimal(&projected))
    }

    /// Accounts for already-confirmed on-chain spend (saturating at `2^256 - 1`, never blocking
    /// reconciliation if the user lowered their future cumulative cap while in flight).
    pub fn record_spent(&mut self, chain_id: u64, token_address: &str, amount_atomic: &str) -> Result<String, ImdJournalError> {
        let token = checksum_addr(token_address)?;
        let amt = parse_u256_be(amount_atomic)?;
        let rule = self.rules.entry(ImdTokenCapRule::key(chain_id, &token)).or_insert_with(|| ImdTokenCapRule {
            chain_id, token_address: token,
            per_request_cap_atomic: "0".into(), cumulative_cap_atomic: "0".into(), cumulative_spent_atomic: "0".into(),
        });
        let next = u256_checked_add(parse_u256_be(&rule.cumulative_spent_atomic)?, amt).unwrap_or([0xff; 32]);
        let next_dec = u256_to_decimal(&next);
        rule.cumulative_spent_atomic = next_dec.clone();
        Ok(next_dec)
    }
}

/// Persisted operation record — stores `bearer_secret_id` reference ONLY (never bearer token or sigs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdJournalEntry {
    pub operation_id: String,
    pub request_key: String,
    pub order_id: Option<String>,
    pub bearer_secret_id: String,
    pub reviewed_payload_hash: String,
    pub review: ReviewedPaymentInput,
    pub policy_version: String,
    pub permit2_nonce: String,
    pub deadline: u64,
    pub payment_hash: Option<String>,
    pub spend_accounted: bool,
    pub payment_track: OrderPaymentTrack,
    pub admission_track: OrderAdmissionTrack,
    pub created_at: String,
    pub updated_at: String,
}

impl ImdJournalEntry {
    pub const fn lifecycle_stage(&self) -> OperationLifecycleStage {
        self.payment_track.lifecycle_stage()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdJournalState {
    pub policy: ImdTokenSpendPolicy,
    pub entries: Vec<ImdJournalEntry>,
    #[serde(default)]
    pub cumulative_spent_by_token: BTreeMap<String, String>,
}

impl ImdJournalState {
    pub(crate) fn pending_spend_for(&self, chain_id: u64, token_address: &str) -> Result<[u8; 32], ImdJournalError> {
        let mut pending = [0u8; 32];
        for e in &self.entries {
            if !e.spend_accounted && e.payment_track.reserves_spend_cap()
                && e.review.chain_id == chain_id && e.review.token_address.eq_ignore_ascii_case(token_address)
            {
                pending = u256_checked_add(pending, parse_u256_be(&e.review.amount_atomic)?)
                    .ok_or(ImdPaymentError::Uint256Overflow)?;
            }
        }
        Ok(pending)
    }

    fn record_spent_and_track(&mut self, chain_id: u64, token_address: &str, amount_atomic: &str) -> Result<String, ImdJournalError> {
        let next = self.policy.record_spent(chain_id, token_address, amount_atomic)?;
        self.cumulative_spent_by_token.insert(ImdTokenCapRule::key(chain_id, token_address), next.clone());
        Ok(next)
    }
}

pub struct BeginImdOperationParams<'a> {
    pub operation_id: &'a str,
    pub request_key: &'a str,
    pub order_id: Option<&'a str>,
    pub bearer_secret_id: &'a str,
    pub review: &'a ReviewedPaymentInput,
    pub policy_version: &'a str,
    pub permit2_nonce: &'a str,
    pub deadline: u64,
    pub mainnet_opt_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImdReconcileSnapshot {
    Accepted { order_id: String, tx_hash: Option<String>, job_id: Option<Uuid>, goal_id: Option<Uuid> },
    RefusedAfterPayment { order_id: String, tx_hash: Option<String>, reason: String, refund_status: String },
    Refunded { order_id: String, tx_hash: Option<String> },
    PaymentFailed { reason: String },
    Expired,
    StillUncertain { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaidByIndexOrder {
    pub order_id: String,
    pub payer: String,
    pub chain_id: u64,
    pub token_address: String,
    pub pay_to: String,
    pub amount_atomic: String,
    pub tx_hash: Option<String>,
    pub job_id: Option<Uuid>,
    pub goal_id: Option<Uuid>,
    pub refused_reason: Option<String>,
    pub refund_status: Option<String>,
}

fn sync_max_u256(hist: &mut BTreeMap<String, String>, key: &str, candidate: &str) -> Option<String> {
    let cand_w = parse_u256_be(candidate).unwrap_or([0; 32]);
    let hist_w = hist.get(key).and_then(|s| parse_u256_be(s).ok()).unwrap_or([0; 32]);
    if hist_w > cand_w {
        hist.get(key).cloned()
    } else {
        if cand_w > hist_w { hist.insert(key.to_string(), candidate.to_string()); }
        None
    }
}

fn map_store_io(err: std::io::Error) -> ImdJournalError {
    if err.kind() == std::io::ErrorKind::InvalidData {
        ImdJournalError::CorruptedJournal(err.to_string())
    } else {
        ImdJournalError::Storage(err.to_string())
    }
}

/// Fail-closed, file-locked durable journal at `<data_dir>/imd/journal.json`.
pub struct ImdOperationJournal;

impl ImdOperationJournal {
    pub fn journal_path(data_dir: &Path) -> PathBuf { data_dir.join("imd").join("journal.json") }

    fn journal_store(data_dir: &Path) -> TypedStore<ImdJournalState> {
        TypedStore::with_options(Self::journal_path(data_dir), TYPED_STORE_MAX_BYTES, JOURNAL_LABEL)
    }

    fn mutate_state<R>(
        data_dir: &Path,
        f: impl FnOnce(&mut ImdJournalState) -> Result<(bool, R), ImdJournalError>,
    ) -> Result<(ImdJournalState, R), ImdJournalError> {
        Self::journal_store(data_dir).mutate_typed(f, map_store_io, map_store_io)
    }

    fn mutate_entry(
        data_dir: &Path,
        operation_id: &str,
        f: impl FnOnce(&mut ImdJournalState, usize) -> Result<(), ImdJournalError>,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::mutate_state(data_dir, |state| {
            let idx = state
                .entries
                .iter()
                .position(|e| e.operation_id == operation_id)
                .ok_or_else(|| ImdJournalError::OperationNotFound(operation_id.into()))?;
            f(state, idx)?;
            state.entries[idx].updated_at = Utc::now().to_rfc3339();
            Ok((true, state.entries[idx].clone()))
        })
        .map(|(_, entry)| entry)
    }

    pub fn load_state(data_dir: &Path) -> Result<ImdJournalState, ImdJournalError> {
        Self::journal_store(data_dir).load_read_only().map_err(map_store_io)
    }

    fn expire_quoted_entry(e: &mut ImdJournalEntry, now_unix_secs: u64, now: &str) -> bool {
        if !matches!(e.payment_track, OrderPaymentTrack::Quoted)
            || e.review.expires_at == 0
            || e.review.expires_at > now_unix_secs
        {
            return false;
        }
        e.payment_track = OrderPaymentTrack::Failed {
            reason: "Quote expired before signing.".into(),
        };
        e.admission_track = OrderAdmissionTrack::Expired;
        e.updated_at = now.to_owned();
        true
    }

    /// Explicit startup-only crash recovery: transitions interrupted `SignedPending` payments
    /// to `Uncertain` and expires stale never-signed `Quoted` entries without mutating during reads.
    pub fn reconcile_startup(data_dir: &Path, now_unix_secs: u64) -> Result<usize, ImdJournalError> {
        let (now, mut touched) = (Utc::now().to_rfc3339(), 0usize);
        Self::journal_store(data_dir)
            .read_or_reconcile(|state| {
                touched = 0;
                for e in &mut state.entries {
                    if matches!(e.payment_track, OrderPaymentTrack::SignedPending) {
                        e.payment_track = OrderPaymentTrack::Uncertain {
                            reason: "Cloak closed while IMD payment was pending settlement. \
                                     Reconcile before retrying."
                                .into(),
                        };
                        e.updated_at = now.clone();
                        touched += 1;
                    } else if Self::expire_quoted_entry(e, now_unix_secs, &now) {
                        touched += 1;
                    }
                }
                touched > 0
            })
            .map_err(map_store_io)?;
        Ok(touched)
    }

    /// Updates policy caps while preserving already-recorded cumulative spend per token.
    pub fn set_policy(data_dir: &Path, mut policy: ImdTokenSpendPolicy) -> Result<ImdJournalState, ImdJournalError> {
        for rule in policy.rules.values_mut() {
            rule.per_request_cap_atomic = canonicalize_u256_decimal(&rule.per_request_cap_atomic)?;
            rule.cumulative_cap_atomic = canonicalize_u256_decimal(&rule.cumulative_cap_atomic)?;
            rule.cumulative_spent_atomic = canonicalize_u256_decimal(&rule.cumulative_spent_atomic)?;
            if parse_u256_be(&rule.per_request_cap_atomic)? > parse_u256_be(&rule.cumulative_cap_atomic)? {
                return Err(ImdPaymentError::InvalidUint256("per-request cap cannot exceed cumulative cap".into()).into());
            }
        }
        Self::mutate_state(data_dir, |state| {
            for (key, prev) in &state.policy.rules {
                sync_max_u256(&mut state.cumulative_spent_by_token, key, &prev.cumulative_spent_atomic);
            }
            for (key, new_rule) in &mut policy.rules {
                if let Some(higher) = sync_max_u256(&mut state.cumulative_spent_by_token, key, &new_rule.cumulative_spent_atomic) {
                    new_rule.cumulative_spent_atomic = higher;
                }
            }
            state.policy = policy;
            Ok((true, ()))
        })
        .map(|(state, _)| state)
    }

    /// Releases never-signed `Quoted` entries whose quote deadline has elapsed.
    pub fn expire_stale_quoted_entries(data_dir: &Path, now_unix_secs: u64) -> Result<usize, ImdJournalError> {
        Self::mutate_state(data_dir, |state| {
            let now = Utc::now().to_rfc3339();
            let count = state
                .entries
                .iter_mut()
                .map(|e| usize::from(Self::expire_quoted_entry(e, now_unix_secs, &now)))
                .sum();
            Ok((count > 0, count))
        })
        .map(|(_, count)| count)
    }

    /// Blocks Permit2 allowance edits/revokes while any payment is `SignedPending` or `Uncertain`.
    pub fn ensure_permit2_change_allowed(data_dir: &Path) -> Result<(), ImdJournalError> {
        let busy = Self::load_state(data_dir)?.entries.iter()
            .any(|e| matches!(e.payment_track, OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. }));
        if busy { Err(ImdJournalError::Permit2ChangeBlockedWhileUncertain) } else { Ok(()) }
    }

    /// Atomically validates caps/allowlists/idempotency and persists a pre-dispatch entry.
    pub fn begin_operation(data_dir: &Path, params: &BeginImdOperationParams<'_>) -> Result<ImdJournalEntry, ImdJournalError> {
        let (op_id, req_key, bearer_id) = (params.operation_id.trim(), params.request_key.trim(), params.bearer_secret_id.trim());
        if op_id.is_empty() || req_key.is_empty() || bearer_id.is_empty() {
            return Err(ImdPaymentError::Signing("missing operationId/requestKey/bearerId".into()).into());
        }
        let review_hash = params.review.reviewed_payload_hash_hex()?;
        let mut norm_review = params.review.clone();
        norm_review.payer = checksum_addr(&norm_review.payer)?;
        norm_review.token_address = checksum_addr(&norm_review.token_address)?;
        norm_review.pay_to = checksum_addr(&norm_review.pay_to)?;
        norm_review.amount_atomic = canonicalize_u256_decimal(&norm_review.amount_atomic)?;
        let nonce = canonicalize_u256_decimal(params.permit2_nonce)?;
        Self::mutate_state(data_dir, |state| {
            if state.entries.iter().any(|e| e.operation_id == op_id || e.request_key == req_key) {
                return Err(ImdJournalError::DuplicateOperation(req_key.to_string()));
            }
            let pending = state.pending_spend_for(norm_review.chain_id, &norm_review.token_address)?;
            state.policy.check_spend_with_pending(
                norm_review.chain_id, &norm_review.token_address, &norm_review.pay_to,
                &norm_review.amount_atomic, pending, params.mainnet_opt_in,
            )?;
            let now = Utc::now().to_rfc3339();
            let entry = ImdJournalEntry {
                operation_id: op_id.to_string(), request_key: req_key.to_string(),
                order_id: params.order_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
                bearer_secret_id: bearer_id.to_string(), reviewed_payload_hash: review_hash,
                review: norm_review, policy_version: params.policy_version.trim().to_string(),
                permit2_nonce: nonce, deadline: params.deadline, payment_hash: None, spend_accounted: false,
                payment_track: OrderPaymentTrack::Quoted, admission_track: OrderAdmissionTrack::NotSubmitted,
                created_at: now.clone(), updated_at: now,
            };
            state.entries.insert(0, entry.clone());
            Ok((true, entry))
        })
        .map(|(_, entry)| entry)
    }

    pub fn mark_signed_pending(
        data_dir: &Path,
        operation_id: &str,
        order_id: Option<&str>,
        payment_hash_hex: &str,
        signed_deadline: Option<u64>,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::mutate_entry(data_dir, operation_id, |state, idx| {
            let e = &mut state.entries[idx];
            if !matches!(
                e.payment_track,
                OrderPaymentTrack::Quoted | OrderPaymentTrack::NotRequired
            ) {
                return Err(ImdJournalError::InvalidStateTransition(
                    "only a Quoted IMD operation can transition to SignedPending".into(),
                ));
            }
            if let Some(oid) = order_id.map(str::trim).filter(|s| !s.is_empty()) { e.order_id = Some(oid.to_string()); }
            if let Some(dl) = signed_deadline { e.deadline = dl; }
            e.payment_hash = Some(payment_hash_hex.to_string());
            e.payment_track = OrderPaymentTrack::SignedPending;
            e.admission_track = OrderAdmissionTrack::Pending;
            Ok(())
        })
    }

    pub fn mark_uncertain(data_dir: &Path, operation_id: &str, reason: &str) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::mutate_entry(data_dir, operation_id, |state, idx| {
            let e = &mut state.entries[idx];
            if e.payment_track.is_terminal() || matches!(e.payment_track, OrderPaymentTrack::Failed { .. }) {
                return Err(ImdJournalError::InvalidStateTransition(
                    "cannot regress terminal Confirmed/Refunded/Failed payment to Uncertain".into(),
                ));
            }
            e.payment_track = OrderPaymentTrack::Uncertain { reason: reason.into() };
            Ok(())
        })
    }

    /// Reconciles an operation from `GET /requests/:id` with strictly monotone forward updates.
    pub fn reconcile_order(
        data_dir: &Path,
        operation_id: &str,
        snapshot: ImdReconcileSnapshot,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::mutate_entry(data_dir, operation_id, |state, idx| {
            let prev_track = state.entries[idx].payment_track.clone();
            if matches!(prev_track, OrderPaymentTrack::Refunded { .. }) {
                return Err(ImdJournalError::InvalidStateTransition("cannot overwrite terminal Refunded payment state".into()));
            }
            if let OrderPaymentTrack::Confirmed { tx_hash: prev_tx, amount_atomic, payer } = prev_track {
                let e = &mut state.entries[idx];
                match (&mut e.admission_track, snapshot) {
                    (adm, ImdReconcileSnapshot::Refunded { order_id, tx_hash }) => {
                        e.order_id = Some(order_id);
                        e.payment_track = OrderPaymentTrack::Refunded { tx_hash: tx_hash.or(prev_tx) };
                        if let OrderAdmissionTrack::RefusedAfterPayment { refund_status, .. } = adm {
                            *refund_status = "Refunded".into();
                        }
                    }
                    (
                        adm @ OrderAdmissionTrack::RefusedAfterPayment { .. },
                        ImdReconcileSnapshot::RefusedAfterPayment { order_id, tx_hash, reason, refund_status },
                    ) => {
                        e.order_id = Some(order_id);
                        e.payment_track = OrderPaymentTrack::Confirmed { tx_hash: tx_hash.or(prev_tx), amount_atomic, payer };
                        *adm = OrderAdmissionTrack::RefusedAfterPayment { reason, refund_status };
                    }
                    (
                        OrderAdmissionTrack::Accepted { job_id: cur_j, goal_id: cur_g },
                        ImdReconcileSnapshot::Accepted { order_id, tx_hash, job_id, goal_id },
                    ) => {
                        e.order_id = Some(order_id);
                        e.payment_track = OrderPaymentTrack::Confirmed { tx_hash: tx_hash.or(prev_tx), amount_atomic, payer };
                        *cur_j = cur_j.or(job_id);
                        *cur_g = cur_g.or(goal_id);
                    }
                    _ => {
                        return Err(ImdJournalError::InvalidStateTransition(
                            "cannot overwrite terminal Confirmed/Refunded payment state".into(),
                        ));
                    }
                }
                return Ok(());
            }
            let (cid, tok, amt, payer, accounted) = {
                let e = &state.entries[idx];
                (
                    e.review.chain_id, e.review.token_address.clone(),
                    e.review.amount_atomic.clone(), e.review.payer.clone(), e.spend_accounted,
                )
            };
            if !accounted
                && matches!(snapshot, ImdReconcileSnapshot::Accepted { .. } | ImdReconcileSnapshot::RefusedAfterPayment { .. })
            {
                state.record_spent_and_track(cid, &tok, &amt)?;
                state.entries[idx].spend_accounted = true;
            }
            let e = &mut state.entries[idx];
            match snapshot {
                ImdReconcileSnapshot::Accepted { order_id, tx_hash, job_id, goal_id } => {
                    e.order_id = Some(order_id);
                    e.payment_track = OrderPaymentTrack::Confirmed { tx_hash, amount_atomic: amt, payer };
                    e.admission_track = OrderAdmissionTrack::Accepted { job_id, goal_id };
                }
                ImdReconcileSnapshot::RefusedAfterPayment { order_id, tx_hash, reason, refund_status } => {
                    e.order_id = Some(order_id);
                    e.payment_track = OrderPaymentTrack::Confirmed { tx_hash, amount_atomic: amt, payer };
                    e.admission_track = OrderAdmissionTrack::RefusedAfterPayment { reason, refund_status };
                }
                ImdReconcileSnapshot::Refunded { order_id, tx_hash } => {
                    e.order_id = Some(order_id);
                    e.payment_track = OrderPaymentTrack::Refunded { tx_hash };
                    e.admission_track = OrderAdmissionTrack::RefusedAfterPayment {
                        reason: "Order refunded by IMD.".into(), refund_status: "Refunded".into(),
                    };
                }
                ImdReconcileSnapshot::PaymentFailed { reason } => {
                    e.payment_track = OrderPaymentTrack::Failed { reason };
                    e.admission_track = OrderAdmissionTrack::NotSubmitted;
                }
                ImdReconcileSnapshot::Expired => {
                    e.payment_track = OrderPaymentTrack::Failed {
                        reason: "Quote or Permit2 authorization expired before settlement.".into(),
                    };
                    e.admission_track = OrderAdmissionTrack::Expired;
                }
                ImdReconcileSnapshot::StillUncertain { reason } => {
                    e.payment_track = OrderPaymentTrack::Uncertain { reason };
                }
            }
            Ok(())
        })
    }

    /// Merges read-only order visibility from `GET /requests/paid-by/:address` after `.cloakvault` restore.
    pub fn merge_paid_by_index(data_dir: &Path, orders: &[PaidByIndexOrder]) -> Result<usize, ImdJournalError> {
        Self::mutate_state(data_dir, |state| {
            let (now, mut changed) = (Utc::now().to_rfc3339(), 0usize);
            for ord in orders {
                let (Ok(payer), Ok(token), Ok(pay_to), Ok(amount)) = (
                    checksum_addr(&ord.payer), checksum_addr(&ord.token_address),
                    checksum_addr(&ord.pay_to), canonicalize_u256_decimal(&ord.amount_atomic),
                ) else { continue };
                let admission_track = match &ord.refused_reason {
                    Some(reason) => OrderAdmissionTrack::RefusedAfterPayment {
                        reason: reason.clone(),
                        refund_status: ord
                            .refund_status
                            .clone()
                            .unwrap_or_else(|| "Unknown (not verified on public index)".into()),
                    },
                    None => OrderAdmissionTrack::Accepted { job_id: ord.job_id, goal_id: ord.goal_id },
                };
                if let Some(idx) = state.entries.iter().position(|e| e.order_id.as_deref() == Some(ord.order_id.as_str())) {
                    let e = &state.entries[idx];
                    if !e.payment_track.is_terminal() && e.review.chain_id == ord.chain_id
                        && e.review.payer.eq_ignore_ascii_case(&payer) && e.review.token_address.eq_ignore_ascii_case(&token)
                    {
                        if !e.spend_accounted {
                            state.record_spent_and_track(ord.chain_id, &token, &amount)?;
                            state.entries[idx].spend_accounted = true;
                        }
                        let e = &mut state.entries[idx];
                        e.payment_track = OrderPaymentTrack::Confirmed {
                            tx_hash: ord.tx_hash.clone(), amount_atomic: amount, payer,
                        };
                        e.admission_track = admission_track;
                        e.updated_at = now.clone();
                        changed += 1;
                    }
                    continue;
                }
                state.entries.push(ImdJournalEntry {
                    operation_id: format!("recovered:{}", ord.order_id),
                    request_key: format!("recovered:{}", ord.order_id),
                    order_id: Some(ord.order_id.clone()),
                    bearer_secret_id: "recovered-read-only".into(),
                    reviewed_payload_hash: String::new(),
                    review: ReviewedPaymentInput {
                        normalized_input_hash: String::new(), payer: payer.clone(),
                        quote_id: String::new(), quote_hash: String::new(), action: "recovered".into(),
                        chain_id: ord.chain_id, token_address: token, amount_atomic: amount.clone(), pay_to, expires_at: 0,
                    },
                    policy_version: "recovered".into(), permit2_nonce: "0".into(), deadline: 0,
                    payment_hash: None, spend_accounted: true,
                    payment_track: OrderPaymentTrack::Confirmed { tx_hash: ord.tx_hash.clone(), amount_atomic: amount, payer },
                    admission_track, created_at: now.clone(), updated_at: now.clone(),
                });
                changed += 1;
            }
            Ok((changed > 0, changed))
        })
        .map(|(_, changed)| changed)
    }
}

/// Sealed OS-keyring/owner-only custody for IMD 64-hex CSPRNG bearer tokens.
pub struct ImdBearerCustody;

impl ImdBearerCustody {
    fn secret_path(data_dir: &Path, secret_id: &str) -> Result<PathBuf, ImdJournalError> {
        let id = secret_id.trim();
        if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(ImdJournalError::Storage("invalid IMD bearer secret identifier".into()));
        }
        Ok(data_dir.join("imd").join(format!("bearer-{id}.seal")))
    }

    pub fn create_and_seal(data_dir: &Path, store: &SecretStore) -> Result<(String, Zeroizing<String>), ImdJournalError> {
        let secret_id = Uuid::new_v4().hyphenated().to_string();
        let mut raw = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *raw);
        let token = Zeroizing::new(hex::encode(*raw));
        store.save_sealed_json(&Self::secret_path(data_dir, &secret_id)?, &*token, IMD_BEARER_AAD)?;
        Ok((secret_id, token))
    }

    pub fn load(data_dir: &Path, store: &SecretStore, secret_id: &str) -> Result<Option<Zeroizing<String>>, ImdJournalError> {
        let loaded: Option<String> = store.load_sealed_json(&Self::secret_path(data_dir, secret_id)?, IMD_BEARER_AAD)?;
        Ok(loaded.map(Zeroizing::new))
    }

    pub fn delete(data_dir: &Path, secret_id: &str) -> Result<(), ImdJournalError> {
        remove_file_if_exists(&Self::secret_path(data_dir, secret_id)?)?;
        Ok(())
    }
}

/// Validates an optional secondary Ethereum RPC URL against SSRF (public HTTPS only; allows `31337` loopback).
pub fn validate_imd_secondary_rpc_url(chain_id: u64, raw: Option<&str>) -> Result<Option<String>, ImdJournalError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None); };
    let reject = |msg: &str| ImdJournalError::InvalidSecondaryRpcUrl(msg.into());
    let parsed = Url::parse(trimmed).map_err(|_| reject("malformed URL"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(reject("URL credentials are forbidden"));
    }
    if chain_id == 31_337 && parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1") && parsed.port().is_some() {
        return Ok(Some(parsed.to_string()));
    }
    if parsed.scheme() != "https" { return Err(reject("secondary RPC must use https://")); }
    let host = parsed.host_str().ok_or_else(|| reject("missing host"))?;
    if IntegrationHttp::is_private_or_local_host(host) {
        return Err(reject("private, loopback, or local hostnames/IP addresses are blocked"));
    }
    Ok(Some(parsed.to_string()))
}
