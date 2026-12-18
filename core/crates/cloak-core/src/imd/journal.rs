//! Durable pre-dispatch operation journal, full-width 256-bit atomic token spend policy,
//! in-flight Permit2 lock, sealed bearer-token custody, secondary RPC SSRF guard, and
//! crash/restart order reconciliation for Cloak Work → IMD (PR 4 paid-requester core).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

use chrono::Utc;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::credentials::to_eip55_checksum;
use crate::imd::eip712::{
    IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, ImdPaymentError, ReviewedPaymentInput,
    canonicalize_u256_decimal, parse_nonzero_address, parse_u256_be, u256_checked_add,
    u256_is_zero, u256_to_decimal,
};
use crate::storage::{
    FailClosedJsonStore, SecretStore, StorageError, remove_file_if_exists, with_file_lock,
};

const IMD_BEARER_AAD: &[u8] = b"cloak-imd-bearer-v1";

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
    fn from(value: StorageError) -> Self {
        Self::Storage(value.to_string())
    }
}

impl From<std::io::Error> for ImdJournalError {
    fn from(value: std::io::Error) -> Self {
        Self::Storage(value.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OrderPaymentTrack {
    NotRequired,
    Quoted,
    SignedPending,
    Confirmed {
        tx_hash: Option<String>,
        amount_atomic: String,
        payer: String,
    },
    Uncertain {
        reason: String,
    },
    Failed {
        reason: String,
    },
    Refunded {
        tx_hash: Option<String>,
    },
}

impl OrderPaymentTrack {
    pub const fn is_terminal(&self) -> bool {
        matches!(self, Self::Confirmed { .. } | Self::Refunded { .. })
    }

    pub const fn reserves_spend_cap(&self) -> bool {
        matches!(
            self,
            Self::Quoted | Self::SignedPending | Self::Uncertain { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OrderAdmissionTrack {
    NotSubmitted,
    Pending,
    Accepted {
        job_id: Option<Uuid>,
        goal_id: Option<Uuid>,
    },
    RefusedAfterPayment {
        reason: String,
        refund_status: String,
    },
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
        let per_req = canonicalize_u256_decimal(per_request_cap_atomic)?;
        let cum = canonicalize_u256_decimal(cumulative_cap_atomic)?;
        if parse_u256_be(&per_req)? > parse_u256_be(&cum)? {
            return Err(ImdPaymentError::InvalidUint256(
                "per-request cap cannot exceed cumulative cap".into(),
            )
            .into());
        }
        Ok(Self {
            chain_id,
            token_address: to_eip55_checksum(&parse_nonzero_address(token_address)?),
            per_request_cap_atomic: per_req,
            cumulative_cap_atomic: cum,
            cumulative_spent_atomic: "0".into(),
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
            allowed_chains: vec![IMD_MAINNET_CHAIN_ID],
            allowed_recipients: Vec::new(),
            mainnet_opt_in_required: true,
            rules: BTreeMap::new(),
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
        policy
            .allowed_recipients
            .push(to_eip55_checksum(&parse_nonzero_address(recipient)?));
        let rule = ImdTokenCapRule::new(
            IMD_MAINNET_CHAIN_ID,
            IMD_MAINNET_TOKEN,
            per_request_cap_atomic,
            cumulative_cap_atomic,
        )?;
        policy.rules.insert(
            ImdTokenCapRule::key(IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN),
            rule,
        );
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
        if !self.allowed_chains.contains(&chain_id) {
            return Err(ImdJournalError::DisallowedChain(chain_id));
        }
        let token = to_eip55_checksum(&parse_nonzero_address(token_address)?);
        let recip = to_eip55_checksum(&parse_nonzero_address(recipient)?);
        if !self
            .allowed_recipients
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&recip))
        {
            return Err(ImdJournalError::DisallowedRecipient(recip));
        }
        let rule = self
            .rules
            .get(&ImdTokenCapRule::key(chain_id, &token))
            .ok_or(ImdJournalError::DisallowedToken { chain_id, token })?;
        let amt = parse_u256_be(amount_atomic)?;
        if u256_is_zero(&amt) {
            return Err(ImdPaymentError::InvalidUint256("spend amount must be > 0".into()).into());
        }
        if amt > parse_u256_be(&rule.per_request_cap_atomic)? {
            return Err(ImdJournalError::ExceedsPerRequestCap {
                requested: u256_to_decimal(&amt),
                cap: rule.per_request_cap_atomic.clone(),
            });
        }
        let committed = u256_checked_add(
            parse_u256_be(&rule.cumulative_spent_atomic)?,
            pending_in_flight,
        )
        .ok_or(ImdPaymentError::Uint256Overflow)?;
        let projected = u256_checked_add(committed, amt).ok_or(ImdPaymentError::Uint256Overflow)?;
        if projected > parse_u256_be(&rule.cumulative_cap_atomic)? {
            return Err(ImdJournalError::ExceedsCumulativeCap {
                projected: u256_to_decimal(&projected),
                cap: rule.cumulative_cap_atomic.clone(),
            });
        }
        Ok(u256_to_decimal(&projected))
    }

    /// Accounts for already-confirmed on-chain spend (saturating at `2^256 - 1`, never blocking
    /// reconciliation if the user lowered their future cumulative cap while in flight).
    pub fn record_spent(
        &mut self,
        chain_id: u64,
        token_address: &str,
        amount_atomic: &str,
    ) -> Result<String, ImdJournalError> {
        let token = to_eip55_checksum(&parse_nonzero_address(token_address)?);
        let amt = parse_u256_be(amount_atomic)?;
        let rule = self
            .rules
            .entry(ImdTokenCapRule::key(chain_id, &token))
            .or_insert_with(|| ImdTokenCapRule {
                chain_id,
                token_address: token,
                per_request_cap_atomic: "0".into(),
                cumulative_cap_atomic: "0".into(),
                cumulative_spent_atomic: "0".into(),
            });
        let next = u256_checked_add(parse_u256_be(&rule.cumulative_spent_atomic)?, amt)
            .unwrap_or([0xff; 32]);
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdJournalState {
    pub policy: ImdTokenSpendPolicy,
    pub entries: Vec<ImdJournalEntry>,
    #[serde(default)]
    pub cumulative_spent_by_token: BTreeMap<String, String>,
}

impl ImdJournalState {
    fn record_spent_and_track(
        &mut self,
        chain_id: u64,
        token_address: &str,
        amount_atomic: &str,
    ) -> Result<String, ImdJournalError> {
        let next = self
            .policy
            .record_spent(chain_id, token_address, amount_atomic)?;
        let key = ImdTokenCapRule::key(chain_id, token_address);
        self.cumulative_spent_by_token.insert(key, next.clone());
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
    Accepted {
        order_id: String,
        tx_hash: Option<String>,
        job_id: Option<Uuid>,
        goal_id: Option<Uuid>,
    },
    RefusedAfterPayment {
        order_id: String,
        tx_hash: Option<String>,
        reason: String,
        refund_status: String,
    },
    Refunded {
        order_id: String,
        tx_hash: Option<String>,
    },
    PaymentFailed {
        reason: String,
    },
    Expired,
    StillUncertain {
        reason: String,
    },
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

/// Fail-closed, file-locked durable journal at `<data_dir>/imd/journal.json`.
pub struct ImdOperationJournal;

impl ImdOperationJournal {
    pub fn journal_path(data_dir: &Path) -> PathBuf {
        data_dir.join("imd").join("journal.json")
    }

    fn load_store(
        data_dir: &Path,
    ) -> Result<FailClosedJsonStore<ImdJournalState>, ImdJournalError> {
        let store = FailClosedJsonStore::<ImdJournalState>::open(
            Self::journal_path(data_dir),
            "IMD payment journal",
        );
        if let Some(err) = store.corruption_error() {
            return Err(ImdJournalError::CorruptedJournal(err.to_string()));
        }
        Ok(store)
    }

    fn with_store<R>(
        data_dir: &Path,
        f: impl FnOnce(&mut FailClosedJsonStore<ImdJournalState>) -> Result<R, ImdJournalError>,
    ) -> Result<R, ImdJournalError> {
        let path = Self::journal_path(data_dir);
        with_file_lock::<R, ImdJournalError>(&path, || f(&mut Self::load_store(data_dir)?))
    }

    fn mutate_entry(
        data_dir: &Path,
        operation_id: &str,
        f: impl FnOnce(&mut ImdJournalState, usize) -> Result<(), ImdJournalError>,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::with_store(data_dir, |store| {
            let mut inner_err = None;
            let updated = store.try_mutate_and_persist("IMD payment journal", |state| {
                let idx = state
                    .entries
                    .iter()
                    .position(|e| e.operation_id == operation_id)?;
                if let Err(err) = f(state, idx) {
                    inner_err = Some(err);
                    return None;
                }
                state.entries[idx].updated_at = Utc::now().to_rfc3339();
                Some(state.entries[idx].clone())
            })?;
            if let Some(err) = inner_err {
                return Err(err);
            }
            updated.ok_or_else(|| ImdJournalError::OperationNotFound(operation_id.into()))
        })
    }

    pub fn load_state(data_dir: &Path) -> Result<ImdJournalState, ImdJournalError> {
        Ok(Self::load_store(data_dir)?.data().clone())
    }

    /// Updates policy caps while preserving already-recorded cumulative spend per token
    /// even if a token rule was temporarily removed and re-added later.
    pub fn set_policy(
        data_dir: &Path,
        mut policy: ImdTokenSpendPolicy,
    ) -> Result<ImdJournalState, ImdJournalError> {
        for rule in policy.rules.values_mut() {
            rule.per_request_cap_atomic = canonicalize_u256_decimal(&rule.per_request_cap_atomic)?;
            rule.cumulative_cap_atomic = canonicalize_u256_decimal(&rule.cumulative_cap_atomic)?;
            rule.cumulative_spent_atomic =
                canonicalize_u256_decimal(&rule.cumulative_spent_atomic)?;
            if parse_u256_be(&rule.per_request_cap_atomic)?
                > parse_u256_be(&rule.cumulative_cap_atomic)?
            {
                return Err(ImdPaymentError::InvalidUint256(
                    "per-request cap cannot exceed cumulative cap".into(),
                )
                .into());
            }
        }
        Self::with_store(data_dir, |store| {
            Ok(store.mutate_and_persist("IMD payment journal", |state| {
                for (key, prev) in &state.policy.rules {
                    let prev_w = parse_u256_be(&prev.cumulative_spent_atomic).unwrap_or([0; 32]);
                    let hist_w = state
                        .cumulative_spent_by_token
                        .get(key)
                        .and_then(|s| parse_u256_be(s).ok())
                        .unwrap_or([0; 32]);
                    if prev_w > hist_w {
                        state
                            .cumulative_spent_by_token
                            .insert(key.clone(), prev.cumulative_spent_atomic.clone());
                    }
                }
                for (key, new_rule) in &mut policy.rules {
                    let hist_str = state.cumulative_spent_by_token.get(key);
                    let hist_w = hist_str
                        .and_then(|s| parse_u256_be(s).ok())
                        .unwrap_or([0; 32]);
                    let new_w = parse_u256_be(&new_rule.cumulative_spent_atomic).unwrap_or([0; 32]);
                    if let Some(h) = hist_str
                        && hist_w > new_w
                    {
                        new_rule.cumulative_spent_atomic = h.clone();
                    } else if new_w > hist_w {
                        state
                            .cumulative_spent_by_token
                            .insert(key.clone(), new_rule.cumulative_spent_atomic.clone());
                    }
                }
                state.policy = policy;
                state.clone()
            })?)
        })
    }

    /// Releases never-signed `Quoted` entries whose quote deadline has elapsed so they no
    /// longer reserve cumulative spend cap. Strictly never touches `SignedPending`/`Uncertain`.
    pub fn expire_stale_quoted_entries(
        data_dir: &Path,
        now_unix_secs: u64,
    ) -> Result<usize, ImdJournalError> {
        Self::with_store(data_dir, |store| {
            let expired = store.try_mutate_and_persist("IMD payment journal", |state| {
                let now = Utc::now().to_rfc3339();
                let mut count = 0usize;
                for e in &mut state.entries {
                    if matches!(e.payment_track, OrderPaymentTrack::Quoted)
                        && e.review.expires_at > 0
                        && e.review.expires_at <= now_unix_secs
                    {
                        e.payment_track = OrderPaymentTrack::Failed {
                            reason: "Quote expired before signing.".into(),
                        };
                        e.admission_track = OrderAdmissionTrack::Expired;
                        e.updated_at = now.clone();
                        count += 1;
                    }
                }
                (count > 0).then_some(count)
            })?;
            Ok(expired.unwrap_or(0))
        })
    }

    /// Blocks Permit2 allowance edits/revokes while any payment is `SignedPending` or `Uncertain`.
    pub fn ensure_permit2_change_allowed(data_dir: &Path) -> Result<(), ImdJournalError> {
        let state = Self::load_state(data_dir)?;
        let busy = state.entries.iter().any(|e| {
            matches!(
                e.payment_track,
                OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. }
            )
        });
        if busy {
            Err(ImdJournalError::Permit2ChangeBlockedWhileUncertain)
        } else {
            Ok(())
        }
    }

    /// Atomically validates caps/allowlists/idempotency and persists a pre-dispatch entry
    /// BEFORE any paid HTTP submission is sent.
    pub fn begin_operation(
        data_dir: &Path,
        params: &BeginImdOperationParams<'_>,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        let (op_id, req_key, bearer_id) = (
            params.operation_id.trim(),
            params.request_key.trim(),
            params.bearer_secret_id.trim(),
        );
        if op_id.is_empty() || req_key.is_empty() || bearer_id.is_empty() {
            return Err(
                ImdPaymentError::Signing("missing operationId/requestKey/bearerId".into()).into(),
            );
        }
        let review_hash = params.review.reviewed_payload_hash_hex()?;
        let mut norm_review = params.review.clone();
        norm_review.payer = to_eip55_checksum(&parse_nonzero_address(&norm_review.payer)?);
        norm_review.token_address =
            to_eip55_checksum(&parse_nonzero_address(&norm_review.token_address)?);
        norm_review.pay_to = to_eip55_checksum(&parse_nonzero_address(&norm_review.pay_to)?);
        norm_review.amount_atomic = canonicalize_u256_decimal(&norm_review.amount_atomic)?;
        let nonce = canonicalize_u256_decimal(params.permit2_nonce)?;
        Self::with_store(data_dir, |store| {
            if store
                .data()
                .entries
                .iter()
                .any(|e| e.operation_id == op_id || e.request_key == req_key)
            {
                return Err(ImdJournalError::DuplicateOperation(req_key.to_string()));
            }
            let mut pending = [0u8; 32];
            for e in &store.data().entries {
                if !e.spend_accounted
                    && e.payment_track.reserves_spend_cap()
                    && e.review.chain_id == norm_review.chain_id
                    && e.review
                        .token_address
                        .eq_ignore_ascii_case(&norm_review.token_address)
                {
                    let in_flight = parse_u256_be(&e.review.amount_atomic)?;
                    pending = u256_checked_add(pending, in_flight)
                        .ok_or(ImdPaymentError::Uint256Overflow)?;
                }
            }
            store.data().policy.check_spend_with_pending(
                norm_review.chain_id,
                &norm_review.token_address,
                &norm_review.pay_to,
                &norm_review.amount_atomic,
                pending,
                params.mainnet_opt_in,
            )?;
            let order_id = params
                .order_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let now = Utc::now().to_rfc3339();
            let entry = ImdJournalEntry {
                operation_id: op_id.to_string(),
                request_key: req_key.to_string(),
                order_id,
                bearer_secret_id: bearer_id.to_string(),
                reviewed_payload_hash: review_hash,
                review: norm_review,
                policy_version: params.policy_version.trim().to_string(),
                permit2_nonce: nonce,
                deadline: params.deadline,
                payment_hash: None,
                spend_accounted: false,
                payment_track: OrderPaymentTrack::Quoted,
                admission_track: OrderAdmissionTrack::NotSubmitted,
                created_at: now.clone(),
                updated_at: now,
            };
            Ok(store.mutate_and_persist("IMD payment journal", |state| {
                state.entries.insert(0, entry.clone());
                entry
            })?)
        })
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
            if e.payment_track.is_terminal() {
                return Err(ImdJournalError::InvalidStateTransition(
                    "cannot regress terminal Confirmed/Refunded payment to SignedPending".into(),
                ));
            }
            if let Some(oid) = order_id.map(str::trim).filter(|s| !s.is_empty()) {
                e.order_id = Some(oid.to_string());
            }
            if let Some(dl) = signed_deadline {
                e.deadline = dl;
            }
            e.payment_hash = Some(payment_hash_hex.to_string());
            e.payment_track = OrderPaymentTrack::SignedPending;
            e.admission_track = OrderAdmissionTrack::Pending;
            Ok(())
        })
    }

    pub fn mark_uncertain(
        data_dir: &Path,
        operation_id: &str,
        reason: &str,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::mutate_entry(data_dir, operation_id, |state, idx| {
            let e = &mut state.entries[idx];
            if e.payment_track.is_terminal() {
                return Err(ImdJournalError::InvalidStateTransition(
                    "cannot regress terminal Confirmed/Refunded payment to Uncertain".into(),
                ));
            }
            e.payment_track = OrderPaymentTrack::Uncertain {
                reason: reason.into(),
            };
            Ok(())
        })
    }

    /// Reconciles an existing operation from `GET /requests/:id` without double-charging,
    /// regressing terminal payments, or collapsing `RefusedAfterPayment` into a fabricated refund.
    /// Permits strictly monotone forward enrichments out of `Confirmed` (`Refunded`, updated
    /// `RefusedAfterPayment` refund status, or attaching late `job_id`/`goal_id`).
    pub fn reconcile_order(
        data_dir: &Path,
        operation_id: &str,
        snapshot: ImdReconcileSnapshot,
    ) -> Result<ImdJournalEntry, ImdJournalError> {
        Self::mutate_entry(data_dir, operation_id, |state, idx| {
            match state.entries[idx].payment_track.clone() {
                OrderPaymentTrack::Refunded { .. } => {
                    return Err(ImdJournalError::InvalidStateTransition(
                        "cannot overwrite terminal Refunded payment state".into(),
                    ));
                }
                OrderPaymentTrack::Confirmed {
                    tx_hash: existing_tx,
                    amount_atomic,
                    payer,
                } => {
                    let e = &mut state.entries[idx];
                    match snapshot {
                        ImdReconcileSnapshot::Refunded { order_id, tx_hash } => {
                            e.order_id = Some(order_id);
                            e.payment_track = OrderPaymentTrack::Refunded {
                                tx_hash: tx_hash.or(existing_tx),
                            };
                            if let OrderAdmissionTrack::RefusedAfterPayment {
                                refund_status, ..
                            } = &mut e.admission_track
                            {
                                *refund_status = "Refunded".into();
                            }
                            return Ok(());
                        }
                        ImdReconcileSnapshot::RefusedAfterPayment {
                            order_id,
                            tx_hash,
                            reason,
                            refund_status,
                        } if matches!(
                            e.admission_track,
                            OrderAdmissionTrack::RefusedAfterPayment { .. }
                        ) =>
                        {
                            e.order_id = Some(order_id);
                            e.payment_track = OrderPaymentTrack::Confirmed {
                                tx_hash: tx_hash.or(existing_tx),
                                amount_atomic,
                                payer,
                            };
                            e.admission_track = OrderAdmissionTrack::RefusedAfterPayment {
                                reason,
                                refund_status,
                            };
                            return Ok(());
                        }
                        ImdReconcileSnapshot::Accepted {
                            order_id,
                            tx_hash,
                            job_id,
                            goal_id,
                        } if matches!(e.admission_track, OrderAdmissionTrack::Accepted { .. }) => {
                            let (cur_job, cur_goal) = match e.admission_track {
                                OrderAdmissionTrack::Accepted { job_id, goal_id } => {
                                    (job_id, goal_id)
                                }
                                _ => (None, None),
                            };
                            e.order_id = Some(order_id);
                            e.payment_track = OrderPaymentTrack::Confirmed {
                                tx_hash: tx_hash.or(existing_tx),
                                amount_atomic,
                                payer,
                            };
                            e.admission_track = OrderAdmissionTrack::Accepted {
                                job_id: cur_job.or(job_id),
                                goal_id: cur_goal.or(goal_id),
                            };
                            return Ok(());
                        }
                        _ => {
                            return Err(ImdJournalError::InvalidStateTransition(
                                "cannot overwrite terminal Confirmed/Refunded payment state".into(),
                            ));
                        }
                    }
                }
                _ => {}
            }
            let (cid, tok, amt, payer, accounted) = {
                let e = &state.entries[idx];
                (
                    e.review.chain_id,
                    e.review.token_address.clone(),
                    e.review.amount_atomic.clone(),
                    e.review.payer.clone(),
                    e.spend_accounted,
                )
            };
            let settled = matches!(
                snapshot,
                ImdReconcileSnapshot::Accepted { .. }
                    | ImdReconcileSnapshot::RefusedAfterPayment { .. }
            );
            if settled && !accounted {
                state.record_spent_and_track(cid, &tok, &amt)?;
                state.entries[idx].spend_accounted = true;
            }
            let e = &mut state.entries[idx];
            match snapshot {
                ImdReconcileSnapshot::Accepted {
                    order_id,
                    tx_hash,
                    job_id,
                    goal_id,
                } => {
                    e.order_id = Some(order_id);
                    e.payment_track = OrderPaymentTrack::Confirmed {
                        tx_hash,
                        amount_atomic: amt,
                        payer,
                    };
                    e.admission_track = OrderAdmissionTrack::Accepted { job_id, goal_id };
                }
                ImdReconcileSnapshot::RefusedAfterPayment {
                    order_id,
                    tx_hash,
                    reason,
                    refund_status,
                } => {
                    e.order_id = Some(order_id);
                    e.payment_track = OrderPaymentTrack::Confirmed {
                        tx_hash,
                        amount_atomic: amt,
                        payer,
                    };
                    e.admission_track = OrderAdmissionTrack::RefusedAfterPayment {
                        reason,
                        refund_status,
                    };
                }
                ImdReconcileSnapshot::Refunded { order_id, tx_hash } => {
                    e.order_id = Some(order_id);
                    e.payment_track = OrderPaymentTrack::Refunded { tx_hash };
                    e.admission_track = OrderAdmissionTrack::RefusedAfterPayment {
                        reason: "Order refunded by IMD.".into(),
                        refund_status: "Refunded".into(),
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

    /// Merges read-only order visibility from `GET /requests/paid-by/:address` after `.cloakvault`
    /// restore where local sealed bearer tokens are absent, also resolving matching non-terminal
    /// `Quoted`/`SignedPending`/`Uncertain` entries to `Confirmed` (unlocking Permit2). Performs
    /// zero disk writes when no entry changes.
    pub fn merge_paid_by_index(
        data_dir: &Path,
        orders: &[PaidByIndexOrder],
    ) -> Result<usize, ImdJournalError> {
        Self::with_store(data_dir, |store| {
            let changed = store.try_mutate_and_persist("IMD payment journal", |state| {
                let (now, mut changed) = (Utc::now().to_rfc3339(), 0usize);
                for ord in orders {
                    let (Ok(payer), Ok(token), Ok(pay_to), Ok(amount)) = (
                        parse_nonzero_address(&ord.payer).map(|b| to_eip55_checksum(&b)),
                        parse_nonzero_address(&ord.token_address).map(|b| to_eip55_checksum(&b)),
                        parse_nonzero_address(&ord.pay_to).map(|b| to_eip55_checksum(&b)),
                        canonicalize_u256_decimal(&ord.amount_atomic),
                    ) else {
                        continue;
                    };
                    let admission_track = match &ord.refused_reason {
                        Some(reason) => OrderAdmissionTrack::RefusedAfterPayment {
                            reason: reason.clone(),
                            refund_status: ord
                                .refund_status
                                .clone()
                                .unwrap_or_else(|| "Unknown (not verified on public index)".into()),
                        },
                        None => OrderAdmissionTrack::Accepted {
                            job_id: ord.job_id,
                            goal_id: ord.goal_id,
                        },
                    };
                    if let Some(idx) = state
                        .entries
                        .iter()
                        .position(|e| e.order_id.as_deref() == Some(ord.order_id.as_str()))
                    {
                        let can_promote = !state.entries[idx].payment_track.is_terminal()
                            && state.entries[idx].review.chain_id == ord.chain_id
                            && state.entries[idx].review.payer.eq_ignore_ascii_case(&payer)
                            && state.entries[idx]
                                .review
                                .token_address
                                .eq_ignore_ascii_case(&token);
                        if can_promote {
                            if !state.entries[idx].spend_accounted {
                                let _ = state.record_spent_and_track(ord.chain_id, &token, &amount);
                                state.entries[idx].spend_accounted = true;
                            }
                            let e = &mut state.entries[idx];
                            e.payment_track = OrderPaymentTrack::Confirmed {
                                tx_hash: ord.tx_hash.clone(),
                                amount_atomic: amount,
                                payer,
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
                            normalized_input_hash: String::new(),
                            payer: payer.clone(),
                            quote_id: String::new(),
                            quote_hash: String::new(),
                            action: "recovered".into(),
                            chain_id: ord.chain_id,
                            token_address: token,
                            amount_atomic: amount.clone(),
                            pay_to,
                            expires_at: 0,
                        },
                        policy_version: "recovered".into(),
                        permit2_nonce: "0".into(),
                        deadline: 0,
                        payment_hash: None,
                        spend_accounted: true,
                        payment_track: OrderPaymentTrack::Confirmed {
                            tx_hash: ord.tx_hash.clone(),
                            amount_atomic: amount,
                            payer,
                        },
                        admission_track,
                        created_at: now.clone(),
                        updated_at: now.clone(),
                    });
                    changed += 1;
                }
                (changed > 0).then_some(changed)
            })?;
            Ok(changed.unwrap_or(0))
        })
    }
}

/// Sealed OS-keyring/owner-only custody for IMD 64-hex CSPRNG bearer tokens.
pub struct ImdBearerCustody;

impl ImdBearerCustody {
    fn secret_path(data_dir: &Path, secret_id: &str) -> Result<PathBuf, ImdJournalError> {
        let id = secret_id.trim();
        let ok = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            return Err(ImdJournalError::Storage(
                "invalid IMD bearer secret identifier".into(),
            ));
        }
        Ok(data_dir.join("imd").join(format!("bearer-{id}.seal")))
    }

    pub fn create_and_seal(
        data_dir: &Path,
        store: &SecretStore,
    ) -> Result<(String, Zeroizing<String>), ImdJournalError> {
        let secret_id = Uuid::new_v4().hyphenated().to_string();
        let mut raw = Zeroizing::new([0u8; 32]);
        crate::state::fill_os_random(&mut *raw);
        let token = Zeroizing::new(hex::encode(*raw));
        store.save_sealed_json(
            &Self::secret_path(data_dir, &secret_id)?,
            &*token,
            IMD_BEARER_AAD,
        )?;
        Ok((secret_id, token))
    }

    pub fn load(
        data_dir: &Path,
        store: &SecretStore,
        secret_id: &str,
    ) -> Result<Option<Zeroizing<String>>, ImdJournalError> {
        let loaded: Option<String> =
            store.load_sealed_json(&Self::secret_path(data_dir, secret_id)?, IMD_BEARER_AAD)?;
        Ok(loaded.map(Zeroizing::new))
    }

    pub fn delete(data_dir: &Path, secret_id: &str) -> Result<(), ImdJournalError> {
        remove_file_if_exists(&Self::secret_path(data_dir, secret_id)?)?;
        Ok(())
    }
}

fn is_forbidden_v4(v4: Ipv4Addr) -> bool {
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.octets()[0] == 0
        || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 0x40)
}

/// Validates an optional secondary Ethereum RPC URL against SSRF (public HTTPS only; blocks
/// credentials, loopback, link-local, and RFC 1918/ULA/mapped private IPs except `31337`).
pub fn validate_imd_secondary_rpc_url(
    chain_id: u64,
    raw: Option<&str>,
) -> Result<Option<String>, ImdJournalError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let reject = |msg: &str| ImdJournalError::InvalidSecondaryRpcUrl(msg.into());
    let parsed = Url::parse(trimmed).map_err(|_| reject("malformed URL"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(reject("URL credentials are forbidden"));
    }
    if chain_id == 31_337
        && parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some()
    {
        return Ok(Some(parsed.to_string()));
    }
    if parsed.scheme() != "https" {
        return Err(reject("secondary RPC must use https://"));
    }
    let lower = parsed
        .host_str()
        .ok_or_else(|| reject("missing host"))?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
        return Err(reject("loopback or local hostnames are blocked"));
    }
    if let Ok(ip) = lower
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        let forbidden = match ip {
            IpAddr::V4(v4) => is_forbidden_v4(v4),
            IpAddr::V6(v6) => {
                let segs = v6.segments();
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (segs[0] & 0xfe00) == 0xfc00
                    || (segs[0] & 0xffc0) == 0xfe80
                    || segs[..6] == [0; 6]
                    || segs[..6] == [0x0064, 0xff9b, 0, 0, 0, 0]
                    || segs[..3] == [0x0064, 0xff9b, 1]
                    || v6.to_ipv4_mapped().is_some_and(is_forbidden_v4)
            }
        };
        if forbidden {
            return Err(reject(
                "private, loopback, or link-local IP addresses are blocked",
            ));
        }
    }
    Ok(Some(parsed.to_string()))
}
