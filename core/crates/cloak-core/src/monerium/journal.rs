//! Durable pre-broadcast Monerium order journal, startup crash reconciliation,
//! separate durable daily EUR outflow accounting, and genuine two-phase
//! `ApprovalBindingV3` + `PolicyEpochStore` revalidation.
//!
//! Security & state-machine invariants:
//! 1. Reads (`load_monerium_journal_read_only`, `load_monerium_accounting_read_only`) are
//!    strictly side-effect free and NEVER mutate files on disk.
//! 2. Crash recovery (`reconcile_monerium_interrupted_on_startup`) runs explicitly at startup,
//!    marking any `Submitting` intent as `Reconciling` so restarts NEVER double-send a SEPA wire.
//! 3. Durable daily EUR spend accounting lives in `monerium/accounting.json`, completely
//!    independent of clearable UI order/receipt history.
//! 4. Execution revalidates `ApprovalBindingV3` against live `PolicyEpochStore` before any
//!    signature or `POST /orders` dispatch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent_home::{PolicyEpochStore, PolicySnapshot};
use crate::app_platform::{OwnerOnlyJournal, PendingProposalItem, PendingProposalStatus};
use crate::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use crate::monerium::client::MoneriumSyncSnapshot;
use crate::monerium::policy::evaluate_monerium_egress;
use crate::monerium::types::{
    ClearSignPreviewInput, MoneriumAccountKind, MoneriumBalance, MoneriumChain,
    MoneriumClearSignPreview, MoneriumEnvironment, MoneriumError, MoneriumIban, MoneriumOrder,
    MoneriumRecipientKind, build_clear_sign_preview, build_counterpart_details_json,
    format_eur_cents, resolve_recipient_country, validate_and_normalize_iban, validate_evm_address,
};
use crate::security_profile::SecurityProfile;

pub const MONERIUM_JOURNAL_SCHEMA_VERSION: u32 = 1;
pub const MONERIUM_ACCOUNTING_SCHEMA_VERSION: u32 = 1;
pub const MONERIUM_MAX_INTENTS: usize = 200;
pub const MONERIUM_MAX_ORDERS: usize = 500;
pub const MONERIUM_MAX_DRAFTS: usize = 64;
pub const DEFAULT_SANDBOX_DAILY_LIMIT_CENTS: u64 = 500_000; // €5,000.00
pub const DEFAULT_PRODUCTION_DAILY_LIMIT_CENTS: u64 = 100_000; // €1,000.00
pub const MONERIUM_REDEEM_OP_KIND: &str = "monerium.redeem_sepa";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumOrderPhase {
    Prepared,
    Submitting,
    Submitted,
    Processed,
    Reconciling,
    Failed,
    Cancelled,
}

impl MoneriumOrderPhase {
    pub const fn blocks_resubmit(self) -> bool {
        matches!(
            self,
            Self::Submitting | Self::Submitted | Self::Processed | Self::Reconciling
        )
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Prepared => "Prepared",
            Self::Submitting => "Submitting",
            Self::Submitted => "Submitted",
            Self::Processed => "Processed",
            Self::Reconciling => "Needs reconciliation",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumOrderIntent {
    pub intent_id: String,
    pub idempotency_key: String,
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub source_address: String,
    pub recipient_name: String,
    #[serde(default)]
    pub recipient_kind: MoneriumRecipientKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_country: Option<String>,
    pub recipient_iban: String,
    pub amount_cents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    pub phase: MoneriumOrderPhase,
    pub preview: MoneriumClearSignPreview,
    pub approval_binding: ApprovalBindingV3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_draft_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monerium_order_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumProposalStatus {
    PendingOwnerApproval,
    Approved,
    Dismissed,
    Expired,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumOrderDraft {
    pub draft_id: String,
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub source_address: String,
    pub recipient_name: String,
    #[serde(default)]
    pub recipient_kind: MoneriumRecipientKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_country: Option<String>,
    pub recipient_iban: String,
    pub amount_cents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    pub rationale: String,
    pub proposed_by: String,
    pub status: MoneriumProposalStatus,
    pub policy_epoch: u64,
    pub preview: MoneriumClearSignPreview,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumJournal {
    pub schema_version: u32,
    #[serde(default)]
    pub ibans: Vec<MoneriumIban>,
    #[serde(default)]
    pub balances: Vec<MoneriumBalance>,
    #[serde(default)]
    pub orders: Vec<MoneriumOrder>,
    #[serde(default)]
    pub intents: Vec<MoneriumOrderIntent>,
    #[serde(default)]
    pub drafts: Vec<MoneriumOrderDraft>,
    #[serde(default)]
    pub known_ibans: Vec<String>,
    #[serde(default)]
    pub last_synced_at: Option<String>,
}

impl Default for MoneriumJournal {
    fn default() -> Self {
        Self {
            schema_version: MONERIUM_JOURNAL_SCHEMA_VERSION,
            ibans: Vec::new(),
            balances: Vec::new(),
            orders: Vec::new(),
            intents: Vec::new(),
            drafts: Vec::new(),
            known_ibans: Vec::new(),
            last_synced_at: None,
        }
    }
}

/// Durable daily EUR spend accounting kept separate from clearable UI receipt/order history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumAccountingLedger {
    pub schema_version: u32,
    pub sandbox_daily_limit_cents: u64,
    pub production_daily_limit_cents: u64,
    /// Keyed by `"<env>:<YYYY-MM-DD>"` -> reserved/settled outgoing EUR cents.
    #[serde(default)]
    pub daily_outflow_cents: BTreeMap<String, u64>,
    /// Intent IDs already reserved in `daily_outflow_cents` (prevents double-counting).
    #[serde(default)]
    pub reserved_intent_ids: Vec<String>,
}

impl Default for MoneriumAccountingLedger {
    fn default() -> Self {
        Self {
            schema_version: MONERIUM_ACCOUNTING_SCHEMA_VERSION,
            sandbox_daily_limit_cents: DEFAULT_SANDBOX_DAILY_LIMIT_CENTS,
            production_daily_limit_cents: DEFAULT_PRODUCTION_DAILY_LIMIT_CENTS,
            daily_outflow_cents: BTreeMap::new(),
            reserved_intent_ids: Vec::new(),
        }
    }
}

impl MoneriumAccountingLedger {
    pub fn day_key(env: MoneriumEnvironment, now: DateTime<Utc>) -> String {
        format!("{}:{}", env.as_str(), now.format("%Y-%m-%d"))
    }

    pub fn limit_for(&self, env: MoneriumEnvironment) -> u64 {
        match env {
            MoneriumEnvironment::Sandbox => self.sandbox_daily_limit_cents,
            MoneriumEnvironment::Production => self.production_daily_limit_cents,
        }
    }

    pub fn summary_for(
        &self,
        env: MoneriumEnvironment,
        now: DateTime<Utc>,
    ) -> MoneriumDailySpendSummary {
        let key = Self::day_key(env, now);
        let used = self.daily_outflow_cents.get(&key).copied().unwrap_or(0);
        let limit = self.limit_for(env);
        MoneriumDailySpendSummary {
            environment: env,
            utc_day: now.format("%Y-%m-%d").to_string(),
            used_cents: used,
            limit_cents: limit,
            remaining_cents: limit.saturating_sub(used),
            used_formatted: format_eur_cents(used),
            limit_formatted: format_eur_cents(limit),
            remaining_formatted: format_eur_cents(limit.saturating_sub(used)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumDailySpendSummary {
    pub environment: MoneriumEnvironment,
    pub utc_day: String,
    pub used_cents: u64,
    pub limit_cents: u64,
    pub remaining_cents: u64,
    pub used_formatted: String,
    pub limit_formatted: String,
    pub remaining_formatted: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumPreparedOrder {
    pub intent: MoneriumOrderIntent,
    pub daily_spend: MoneriumDailySpendSummary,
}

/// Returns true when an HTTP status from `POST /orders` is ambiguous and the intent MUST
/// remain in `Reconciling` (never marked `Failed`) to prevent double-sending a SEPA wire.
pub const fn is_ambiguous_http_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 425 | 429) || status >= 500
}

pub fn default_monerium_journal_path(data_dir: &Path, env: MoneriumEnvironment) -> PathBuf {
    data_dir
        .join("monerium")
        .join(format!("journal-{}.json", env.as_str()))
}

pub fn default_monerium_accounting_path(data_dir: &Path) -> PathBuf {
    data_dir.join("monerium").join("accounting.json")
}

/// Strictly side-effect-free read of the environment-scoped Monerium journal.
pub fn load_monerium_journal_read_only(
    data_dir: &Path,
    env: MoneriumEnvironment,
) -> Result<MoneriumJournal, MoneriumError> {
    OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, env))
        .load_read_only()
        .map_err(|e| MoneriumError::StorageError(e.to_string()))
}

/// Strictly side-effect-free read of the durable Monerium accounting ledger.
pub fn load_monerium_accounting_read_only(
    data_dir: &Path,
) -> Result<MoneriumAccountingLedger, MoneriumError> {
    OwnerOnlyJournal::<MoneriumAccountingLedger>::new(default_monerium_accounting_path(data_dir))
        .load_read_only()
        .map_err(|e| MoneriumError::StorageError(e.to_string()))
}

/// Explicit startup crash recovery: transitions any interrupted `Submitting` intents to
/// `Reconciling` so app restarts NEVER double-send an ambiguous SEPA wire.
pub fn reconcile_monerium_interrupted_on_startup(
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<usize, MoneriumError> {
    let now_str = now.to_rfc3339();
    let mut total = 0usize;
    for env in [
        MoneriumEnvironment::Sandbox,
        MoneriumEnvironment::Production,
    ] {
        let journal =
            OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, env));
        let mut reconciled = 0usize;
        journal
            .read_or_reconcile(|j| {
                reconciled = 0;
                let mut dirty = false;
                for intent in &mut j.intents {
                    if intent.phase == MoneriumOrderPhase::Submitting {
                        intent.phase = MoneriumOrderPhase::Reconciling;
                        intent.error_message = Some(
                            concat!(
                                "Cloak closed while submitting this SEPA order. ",
                                "Sync orders from Monerium before retrying so it cannot be sent twice."
                            )
                            .into(),
                        );
                        intent.updated_at = now_str.clone();
                        reconciled += 1;
                        dirty = true;
                    }
                }
                dirty
            })
            .map_err(|e| MoneriumError::StorageError(e.to_string()))?;
        total += reconciled;
    }
    Ok(total)
}

/// Persists field-scoped sync results (IBANs, balances, orders) strictly within the snapshot's
/// environment journal without clobbering intents, drafts, or the other environment.
pub fn record_monerium_sync_snapshot(
    data_dir: &Path,
    snapshot: &MoneriumSyncSnapshot,
) -> Result<MoneriumJournal, MoneriumError> {
    let journal = OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(
        data_dir,
        snapshot.environment,
    ));
    let (updated, _) = journal.mutate_typed(
        |j| {
            j.ibans = snapshot.ibans.clone();
            j.balances = snapshot.balances.clone();
            j.orders = snapshot.orders.clone();
            j.orders.truncate(MONERIUM_MAX_ORDERS);
            j.last_synced_at = Some(snapshot.synced_at.clone());
            // Reconcile matching intent only when environment matches the synced snapshot.
            for intent in &mut j.intents {
                if intent.environment == snapshot.environment
                    && let Some(ref oid) = intent.monerium_order_id
                    && let Some(ord) = j.orders.iter().find(|o| &o.id == oid)
                {
                    if ord.state == crate::monerium::types::MoneriumOrderState::Processed {
                        intent.phase = MoneriumOrderPhase::Processed;
                        intent.updated_at = snapshot.synced_at.clone();
                    }
                }
            }
            Ok((true, ()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated)
}

/// Clears only UI display order history for `env`; NEVER resets durable daily EUR accounting!
pub fn clear_monerium_display_history(
    data_dir: &Path,
    env: MoneriumEnvironment,
) -> Result<MoneriumJournal, MoneriumError> {
    let journal =
        OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, env));
    let (updated, _) = journal.mutate_typed(
        |j| {
            j.orders.clear();
            // Keep in-flight/reconciling intents so anti-double-send safety is never weakened!
            j.intents.retain(|i| {
                matches!(
                    i.phase,
                    MoneriumOrderPhase::Submitting | MoneriumOrderPhase::Reconciling
                )
            });
            Ok((true, ()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated)
}

/// Updates the durable daily EUR cap for Sandbox or Production.
pub fn update_monerium_daily_limit(
    data_dir: &Path,
    env: MoneriumEnvironment,
    limit_cents: u64,
    now: DateTime<Utc>,
) -> Result<MoneriumDailySpendSummary, MoneriumError> {
    if limit_cents == 0 || limit_cents > 50_000_000 {
        return Err(MoneriumError::InvalidAmount(
            "daily limit must be between €0.01 and €500,000.00".into(),
        ));
    }
    let ledger = OwnerOnlyJournal::<MoneriumAccountingLedger>::new(
        default_monerium_accounting_path(data_dir),
    );
    let (updated, _) = ledger.mutate_typed(
        |l| {
            match env {
                MoneriumEnvironment::Sandbox => l.sandbox_daily_limit_cents = limit_cents,
                MoneriumEnvironment::Production => l.production_daily_limit_cents = limit_cents,
            }
            Ok((true, ()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated.summary_for(env, now))
}

pub(crate) fn require_live_policy(
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, MoneriumError> {
    PolicyEpochStore::open(data_dir)
        .current(now)
        .map_err(|e| MoneriumError::ApprovalFailed {
            code: "policy_epoch_store_error".into(),
            message: e.to_string(),
        })?
        .ok_or_else(|| MoneriumError::ApprovalFailed {
            code: "policy_epoch_uninitialized".into(),
            message: "Live PolicyEpochStore is uninitialized — sync Cloak security posture before preparing Monerium orders.".into(),
        })
}

fn destination_key(
    env: MoneriumEnvironment,
    chain: MoneriumChain,
    normalized_iban: &str,
) -> String {
    format!(
        "monerium:{}:{}:{normalized_iban}",
        env.as_str(),
        chain.api_name()
    )
}

/// Input for Phase 1 SEPA redeem order preparation.
#[derive(Debug, Clone)]
pub struct PrepareRedeemOrderInput<'a> {
    pub env: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub source_address: &'a str,
    pub recipient_name: &'a str,
    pub recipient_kind: MoneriumRecipientKind,
    pub recipient_country: Option<&'a str>,
    pub recipient_iban: &'a str,
    pub amount_cents: u64,
    pub memo: Option<&'a str>,
    pub source_draft_id: Option<&'a str>,
    pub approving_principal_id: Uuid,
    pub approving_device_id: &'a str,
    pub via_tor: bool,
    pub ttl_seconds: i64,
}

/// Input for Phase 2 verified execution commit.
#[derive(Debug, Clone)]
pub struct BeginMoneriumExecutionInput<'a> {
    pub env: MoneriumEnvironment,
    pub intent_id: &'a str,
    pub profile: SecurityProfile,
    pub offline_enforced: bool,
    pub prefer_tor: bool,
    pub tor_socks_proxy: Option<&'a str>,
    pub production_opted_in: bool,
    pub risk_acknowledged: bool,
    pub owner_verified: bool,
}

/// Phase 1: Prepares an outgoing EURe -> SEPA Instant wire order with ERC-7730 clear-sign
/// preview, durable pre-broadcast intent, and live `ApprovalBindingV3`.
pub fn prepare_monerium_redeem_order(
    data_dir: &Path,
    req: &PrepareRedeemOrderInput<'_>,
    now: DateTime<Utc>,
) -> Result<MoneriumPreparedOrder, MoneriumError> {
    if req.approving_principal_id.is_nil() {
        return Err(MoneriumError::ApprovalFailed {
            code: "missing_approving_principal".into(),
            message: "approvingPrincipalId must be a non-nil owner principal UUID".into(),
        });
    }
    let live_policy = require_live_policy(data_dir, now)?;
    let source = validate_evm_address(req.source_address, "sourceAddress")?;
    let iban = validate_and_normalize_iban(req.recipient_iban)?;
    let _ = build_counterpart_details_json(
        req.recipient_kind,
        req.recipient_name,
        req.recipient_country,
        &iban,
    )?;
    let country = resolve_recipient_country(req.recipient_country, &iban)?;

    let accounting = load_monerium_accounting_read_only(data_dir)?;
    let daily_spend = accounting.summary_for(req.env, now);
    if req.amount_cents > daily_spend.remaining_cents {
        return Err(MoneriumError::DailyLimitExceeded(format!(
            "order {} exceeds remaining daily {} cap ({} remaining of {})",
            format_eur_cents(req.amount_cents),
            req.env.display_name(),
            daily_spend.remaining_formatted,
            daily_spend.limit_formatted
        )));
    }

    let ttl = req.ttl_seconds.clamp(60, 900);
    let max_cost_micro = req.amount_cents.saturating_mul(10_000);
    let journal =
        OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, req.env));
    let (_, intent) = journal.mutate_typed(
        |j| {
            let active_count = j
                .intents
                .iter()
                .filter(|i| {
                    matches!(
                        i.phase,
                        MoneriumOrderPhase::Submitting | MoneriumOrderPhase::Reconciling
                    )
                })
                .count();
            if active_count >= MONERIUM_MAX_INTENTS {
                return Err(MoneriumError::StorageError(
                    "Too many unresolved in-flight SEPA orders; sync and reconcile before staging more."
                        .into(),
                ));
            }
            if let Some(draft_id) = req.source_draft_id {
                let Some(draft) = j.drafts.iter().find(|d| d.draft_id == draft_id) else {
                    return Err(MoneriumError::InvalidInput(format!(
                        "unknown Monerium draft '{draft_id}' in {}",
                        req.env.display_name()
                    )));
                };
                let expired = DateTime::parse_from_rfc3339(&draft.expires_at)
                    .map(|dt| dt.with_timezone(&Utc) <= now)
                    .unwrap_or(true);
                if expired {
                    return Err(MoneriumError::InvalidInput(
                        "Monerium SEPA draft expired; ask the agent to prepare a fresh draft."
                            .into(),
                    ));
                }
                if draft.status != MoneriumProposalStatus::PendingOwnerApproval
                    || draft.environment != req.env
                    || draft.chain != req.chain
                    || draft.amount_cents != req.amount_cents
                    || !draft.recipient_iban.eq_ignore_ascii_case(&iban)
                {
                    return Err(MoneriumError::InvalidInput(
                        "order fields do not match a pending draft in this environment".into(),
                    ));
                }
            }
            let is_first_time = !j
                .known_ibans
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&iban));

            let preview = build_clear_sign_preview(&ClearSignPreviewInput {
                env: req.env,
                chain: req.chain,
                account_kind: req.account_kind,
                source_address: &source,
                recipient_name: req.recipient_name,
                recipient_iban: &iban,
                amount_cents: req.amount_cents,
                memo: req.memo,
                is_first_time_iban: is_first_time,
                via_tor: req.via_tor,
                placed_at: now,
            })?;

            let binding = ApprovalBindingV3 {
                schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
                approval_id: Uuid::new_v4(),
                operation_kind: MONERIUM_REDEEM_OP_KIND.into(),
                stage: ApprovalStage::ClaimOrFund,
                destination: destination_key(req.env, req.chain, &iban),
                artifact_or_args_sha256: preview.clear_sign_digest_sha256.clone(),
                max_cost_micro_usd: max_cost_micro,
                currency: "EUR".into(),
                expires_at_rfc3339: (now + Duration::seconds(ttl)).to_rfc3339(),
                policy_epoch: live_policy.policy_epoch,
                posture_hash: live_policy.posture_hash.clone(),
                challenge_nonce: Uuid::new_v4().to_string(),
                approving_principal_id: req.approving_principal_id,
                approving_device_id: req.approving_device_id.trim().to_string(),
            };

            let now_str = now.to_rfc3339();
            let intent = MoneriumOrderIntent {
                intent_id: Uuid::new_v4().to_string(),
                idempotency_key: format!("monerium-{}-{}", req.env.as_str(), Uuid::new_v4()),
                environment: req.env,
                chain: req.chain,
                account_kind: req.account_kind,
                source_address: source.clone(),
                recipient_name: req.recipient_name.trim().to_string(),
                recipient_kind: req.recipient_kind,
                recipient_country: Some(country.clone()),
                recipient_iban: iban.clone(),
                amount_cents: req.amount_cents,
                memo: preview.memo.clone(),
                phase: MoneriumOrderPhase::Prepared,
                preview,
                approval_binding: binding,
                source_draft_id: req.source_draft_id.map(str::to_string),
                monerium_order_id: None,
                error_message: None,
                created_at: now_str.clone(),
                updated_at: now_str,
            };
            j.intents.insert(0, intent.clone());
            // Always preserve active Submitting/Reconciling intents when bounding journal size.
            let (active, mut rest): (Vec<_>, Vec<_>) = j.intents.drain(..).partition(|i| {
                matches!(
                    i.phase,
                    MoneriumOrderPhase::Submitting | MoneriumOrderPhase::Reconciling
                )
            });
            rest.truncate(MONERIUM_MAX_INTENTS.saturating_sub(active.len()));
            j.intents.extend(active);
            j.intents.extend(rest);
            Ok((true, intent))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;

    Ok(MoneriumPreparedOrder {
        intent,
        daily_spend,
    })
}

/// Phase 2 (Pre-Broadcast Durable Commit):
/// Revalidates live `PolicyEpochStore`, `ApprovalBindingV3`, Cloak egress posture,
/// Production opt-in gate, durable daily EUR cap, and anti-double-send guard BEFORE any network I/O.
/// Transitions the intent durably to `Submitting` and reserves daily EUR budget atomically.
pub fn begin_verified_monerium_execution(
    data_dir: &Path,
    req: &BeginMoneriumExecutionInput<'_>,
    now: DateTime<Utc>,
) -> Result<MoneriumOrderIntent, MoneriumError> {
    if !req.owner_verified {
        return Err(MoneriumError::ApprovalFailed {
            code: "owner_auth_required".into(),
            message: "Owner biometric / OS verification is required before sending a SEPA order."
                .into(),
        });
    }
    let live_policy = require_live_policy(data_dir, now)?;
    let journal =
        OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, req.env));

    let (_, locked_intent) = journal.mutate_typed(
        |j| {
            let Some(intent) = j.intents.iter_mut().find(|i| i.intent_id == req.intent_id) else {
                return Err(MoneriumError::InvalidInput(format!(
                    "unknown Monerium order intent '{}'",
                    req.intent_id
                )));
            };
            if intent.environment != req.env {
                return Err(MoneriumError::InvalidInput(format!(
                    "intent '{}' belongs to {}, not {}",
                    intent.intent_id,
                    intent.environment.display_name(),
                    req.env.display_name()
                )));
            }
            if intent.phase.blocks_resubmit() {
                return Err(MoneriumError::DuplicateOrder(format!(
                    "intent '{}' is already in phase '{}' and cannot be re-submitted",
                    intent.intent_id,
                    intent.phase.display_label()
                )));
            }
            if intent.phase != MoneriumOrderPhase::Prepared {
                return Err(MoneriumError::InvalidInput(format!(
                    "intent '{}' is '{}' and must be re-prepared before execution",
                    intent.intent_id,
                    intent.phase.display_label()
                )));
            }
            let egress = evaluate_monerium_egress(
                req.profile,
                req.offline_enforced,
                req.prefer_tor,
                req.tor_socks_proxy,
                intent.environment,
                req.production_opted_in,
                true,
            );
            if !egress.allowed {
                if egress.code == "production_opt_in_required" {
                    return Err(MoneriumError::ProductionOptInRequired);
                }
                return Err(MoneriumError::PolicyBlocked {
                    code: egress.code,
                    message: egress
                        .reason
                        .unwrap_or_else(|| "Monerium egress blocked by current posture.".into()),
                });
            }
            if intent.preview.requires_risk_ack && !req.risk_acknowledged {
                return Err(MoneriumError::ApprovalFailed {
                    code: "risk_ack_required".into(),
                    message: "Explicit risk acknowledgment is required for this SEPA transfer."
                        .into(),
                });
            }
            let dest = destination_key(intent.environment, intent.chain, &intent.recipient_iban);
            let actual_micro = intent.amount_cents.saturating_mul(10_000);
            let reval = ExecutionRevalidationInput {
                live_policy: &live_policy,
                expected_operation_kind: MONERIUM_REDEEM_OP_KIND,
                expected_stage: ApprovalStage::ClaimOrFund,
                expected_destination: &dest,
                live_artifact_or_args_sha256: &intent.preview.clear_sign_digest_sha256,
                actual_cost_micro_usd: actual_micro,
                expected_currency: "EUR",
                now,
            };
            verify_approval_binding_for_execution(&intent.approval_binding, &reval).map_err(
                |e| MoneriumError::ApprovalFailed {
                    code: e.code().to_string(),
                    message: e.to_string(),
                },
            )?;

            // Reserve durable daily EUR accounting BEFORE committing Submitting phase!
            reserve_daily_eur_budget(
                data_dir,
                intent.environment,
                &intent.intent_id,
                intent.amount_cents,
                now,
            )?;

            intent.phase = MoneriumOrderPhase::Submitting;
            intent.error_message = None;
            intent.updated_at = now.to_rfc3339();
            Ok((true, intent.clone()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;

    Ok(locked_intent)
}

fn reserve_daily_eur_budget(
    data_dir: &Path,
    env: MoneriumEnvironment,
    intent_id: &str,
    amount_cents: u64,
    now: DateTime<Utc>,
) -> Result<(), MoneriumError> {
    let ledger = OwnerOnlyJournal::<MoneriumAccountingLedger>::new(
        default_monerium_accounting_path(data_dir),
    );
    ledger.mutate_typed(
        |l| {
            if l.reserved_intent_ids.iter().any(|id| id == intent_id) {
                return Err(MoneriumError::DuplicateOrder(format!(
                    "intent '{intent_id}' already reserved in durable accounting ledger"
                )));
            }
            let key = MoneriumAccountingLedger::day_key(env, now);
            let used = l.daily_outflow_cents.get(&key).copied().unwrap_or(0);
            let limit = l.limit_for(env);
            let next = used.saturating_add(amount_cents);
            if next > limit {
                return Err(MoneriumError::DailyLimitExceeded(format!(
                    "order {} would exceed daily {} limit of {} (already used {})",
                    format_eur_cents(amount_cents),
                    env.display_name(),
                    format_eur_cents(limit),
                    format_eur_cents(used)
                )));
            }
            l.daily_outflow_cents.insert(key, next);
            l.reserved_intent_ids.push(intent_id.to_string());
            if l.reserved_intent_ids.len() > 1_000 {
                let drain = l.reserved_intent_ids.len() - 1_000;
                l.reserved_intent_ids.drain(0..drain);
            }
            Ok((true, ()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(())
}

/// Phase 3: Finalizes a `Submitting` intent into `Submitted`, `Reconciling` (ambiguous network
/// error — keeps daily reservation & blocks resend), or `Failed` (definite pre-settlement 4xx).
pub fn finalize_monerium_execution(
    data_dir: &Path,
    env: MoneriumEnvironment,
    intent_id: &str,
    submitted_order: Option<&MoneriumOrder>,
    ambiguous_network_error: Option<&str>,
    definite_rejection_error: Option<&str>,
    now: DateTime<Utc>,
) -> Result<MoneriumOrderIntent, MoneriumError> {
    let journal =
        OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, env));
    let now_str = now.to_rfc3339();
    let (_, updated) = journal.mutate_typed(
        |j| {
            let Some(intent) = j.intents.iter_mut().find(|i| i.intent_id == intent_id) else {
                return Err(MoneriumError::InvalidInput(format!(
                    "unknown Monerium order intent '{intent_id}'"
                )));
            };
            let source_draft = intent.source_draft_id.clone();
            let recipient_iban = intent.recipient_iban.clone();

            if let Some(ord) = submitted_order {
                intent.phase = MoneriumOrderPhase::Submitted;
                intent.monerium_order_id = Some(ord.id.clone());
                intent.error_message = None;
                intent.updated_at = now_str.clone();
                let saved = intent.clone();
                j.orders.insert(0, ord.clone());
                j.orders.truncate(MONERIUM_MAX_ORDERS);
                if !j
                    .known_ibans
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(&recipient_iban))
                {
                    j.known_ibans.push(recipient_iban);
                }
                if let Some(ref did) = source_draft
                    && let Some(draft) = j.drafts.iter_mut().find(|d| &d.draft_id == did)
                {
                    draft.status = MoneriumProposalStatus::Approved;
                }
                Ok((true, saved))
            } else if let Some(ambiguous) = ambiguous_network_error {
                intent.phase = MoneriumOrderPhase::Reconciling;
                intent.error_message = Some(format!(
                    "Uncertain submission ({ambiguous}). Sync orders from Monerium before retrying so funds are never sent twice."
                ));
                intent.updated_at = now_str.clone();
                Ok((true, intent.clone()))
            } else {
                intent.phase = MoneriumOrderPhase::Failed;
                intent.error_message = definite_rejection_error.map(str::to_string);
                intent.updated_at = now_str.clone();
                Ok((true, intent.clone()))
            }
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated)
}

pub fn dismiss_monerium_draft(
    data_dir: &Path,
    env: MoneriumEnvironment,
    draft_id: &str,
) -> Result<MoneriumOrderDraft, MoneriumError> {
    let journal =
        OwnerOnlyJournal::<MoneriumJournal>::new(default_monerium_journal_path(data_dir, env));
    let (_, updated) = journal.mutate_typed(
        |j| {
            let Some(draft) = j.drafts.iter_mut().find(|d| d.draft_id == draft_id) else {
                return Err(MoneriumError::InvalidInput(format!(
                    "unknown Monerium draft '{draft_id}'"
                )));
            };
            draft.status = MoneriumProposalStatus::Dismissed;
            Ok((true, draft.clone()))
        },
        |e| MoneriumError::StorageError(e.to_string()),
        |e| MoneriumError::StorageError(e.to_string()),
    )?;
    Ok(updated)
}

/// Surfaces pending agent-drafted SEPA orders in Cloak's unified Personal Agent Home Proposals inbox.
pub fn collect_monerium_pending_proposals(
    data_dir: &Path,
    private_cloud_blocked: bool,
    live_policy_epoch: u64,
    now: DateTime<Utc>,
) -> Vec<PendingProposalItem> {
    let mut out = Vec::new();
    for env in [
        MoneriumEnvironment::Sandbox,
        MoneriumEnvironment::Production,
    ] {
        let Ok(journal) = load_monerium_journal_read_only(data_dir, env) else {
            continue;
        };
        for draft in journal.drafts.into_iter().filter(|d| {
            matches!(
                d.status,
                MoneriumProposalStatus::PendingOwnerApproval | MoneriumProposalStatus::Stale
            )
        }) {
            let expired = DateTime::parse_from_rfc3339(&draft.expires_at)
                .map(|dt| dt.with_timezone(&Utc) <= now)
                .unwrap_or(true);
            let drifted = live_policy_epoch > 0
                && draft.policy_epoch > 0
                && draft.policy_epoch != live_policy_epoch;
            let stale_reason = if expired {
                Some("Monerium SEPA draft expired — ask the agent to prepare a fresh draft.".into())
            } else if private_cloud_blocked {
                Some(
                    "Monerium requires Connections set to All modes with Offline Session off."
                        .into(),
                )
            } else if draft.status == MoneriumProposalStatus::Stale || drifted {
                Some(
                    concat!(
                        "Security posture changed after draft creation — ",
                        "review and re-prepare before signing."
                    )
                    .into(),
                )
            } else {
                None
            };
            let status = if stale_reason.is_some() {
                PendingProposalStatus::Stale
            } else {
                PendingProposalStatus::Pending
            };
            out.push(PendingProposalItem {
                id: draft.draft_id,
                domain_id: "monerium".into(),
                domain_title: "Monerium EURe / SEPA".into(),
                sphere: "privateFunds".into(),
                tab_id: "monerium".into(),
                target_id: Some(draft.recipient_iban.clone()),
                title: format!(
                    "SEPA wire {} to {} ({})",
                    draft.preview.amount_eur_formatted,
                    draft.recipient_name,
                    draft.environment.display_name()
                ),
                exact_effect: draft.preview.summary,
                proposed_by: draft.proposed_by,
                status,
                created_at: draft.created_at,
                cost_micro_usd: Some(draft.amount_cents.saturating_mul(10_000)),
                stale_reason,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_home::PolicyDimensions;

    fn seed_policy_epoch(data_dir: &Path, now: DateTime<Utc>) -> PolicySnapshot {
        PolicyEpochStore::open(data_dir)
            .observe(PolicyDimensions::default(), now)
            .unwrap()
    }

    #[test]
    fn read_only_loads_do_not_create_files_and_crash_recovery_prevents_double_send() {
        let tmp = tempfile::tempdir().unwrap();
        let now = Utc::now();

        // Side-effect-free read on empty dir creates nothing.
        let empty =
            load_monerium_journal_read_only(tmp.path(), MoneriumEnvironment::Sandbox).unwrap();
        assert!(empty.intents.is_empty());
        assert!(!default_monerium_journal_path(tmp.path(), MoneriumEnvironment::Sandbox).exists());
        assert!(!default_monerium_accounting_path(tmp.path()).exists());

        seed_policy_epoch(tmp.path(), now);
        let prepared = prepare_monerium_redeem_order(
            tmp.path(),
            &PrepareRedeemOrderInput {
                env: MoneriumEnvironment::Sandbox,
                chain: MoneriumChain::Gnosis,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                recipient_name: "Northwind GmbH",
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE"),
                recipient_iban: "DE89370400440532013000",
                amount_cents: 25_000,
                memo: Some("Invoice 101"),
                source_draft_id: None,
                approving_principal_id: Uuid::new_v4(),
                approving_device_id: "mac-local-touchid",
                via_tor: true,
                ttl_seconds: 300,
            },
            now,
        )
        .unwrap();

        let base_exec = BeginMoneriumExecutionInput {
            env: MoneriumEnvironment::Sandbox,
            intent_id: &prepared.intent.intent_id,
            profile: SecurityProfile::PrivateCloud,
            offline_enforced: false,
            prefer_tor: true,
            tor_socks_proxy: Some("socks5h://127.0.0.1:9050"),
            production_opted_in: false,
            risk_acknowledged: true,
            owner_verified: true,
        };

        // Unverified owner is blocked.
        let mut unverified = base_exec.clone();
        unverified.owner_verified = false;
        let no_owner = begin_verified_monerium_execution(tmp.path(), &unverified, now);
        assert_eq!(no_owner.unwrap_err().code(), "approval_revalidation_failed");

        // Verified owner transitions durably to Submitting and reserves €250.00 in accounting.
        let submitting = begin_verified_monerium_execution(tmp.path(), &base_exec, now).unwrap();
        assert_eq!(submitting.phase, MoneriumOrderPhase::Submitting);

        // Second execution attempt MUST be blocked (anti-double-send).
        let dup = begin_verified_monerium_execution(tmp.path(), &base_exec, now);
        assert_eq!(dup.unwrap_err().code(), "duplicate_order_prevented");

        // Cross-environment execution MUST fail (Sandbox intent rejected under Production).
        let mut wrong_env = base_exec.clone();
        wrong_env.env = MoneriumEnvironment::Production;
        wrong_env.production_opted_in = true;
        assert!(begin_verified_monerium_execution(tmp.path(), &wrong_env, now).is_err());

        // Simulate app crash & restart: read-only load does NOT mutate Submitting!
        let before_recovery =
            load_monerium_journal_read_only(tmp.path(), MoneriumEnvironment::Sandbox).unwrap();
        assert_eq!(
            before_recovery.intents[0].phase,
            MoneriumOrderPhase::Submitting
        );

        // Explicit startup recovery transitions Submitting -> Reconciling, still blocking resend!
        let count = reconcile_monerium_interrupted_on_startup(tmp.path(), now).unwrap();
        assert_eq!(count, 1);
        let after_recovery =
            load_monerium_journal_read_only(tmp.path(), MoneriumEnvironment::Sandbox).unwrap();
        assert_eq!(
            after_recovery.intents[0].phase,
            MoneriumOrderPhase::Reconciling
        );
        let retry_after_crash = begin_verified_monerium_execution(tmp.path(), &base_exec, now);
        assert_eq!(
            retry_after_crash.unwrap_err().code(),
            "duplicate_order_prevented"
        );

        // Clearing UI display history NEVER resets durable daily EUR accounting!
        clear_monerium_display_history(tmp.path(), MoneriumEnvironment::Sandbox).unwrap();
        let accounting = load_monerium_accounting_read_only(tmp.path()).unwrap();
        let summary = accounting.summary_for(MoneriumEnvironment::Sandbox, now);
        assert_eq!(summary.used_cents, 25_000);
        assert_eq!(
            summary.remaining_cents,
            DEFAULT_SANDBOX_DAILY_LIMIT_CENTS - 25_000
        );
    }

    #[test]
    fn policy_epoch_drift_and_production_gate_block_execution() {
        let tmp = tempfile::tempdir().unwrap();
        let now = Utc::now();
        seed_policy_epoch(tmp.path(), now);

        let prod_prep = prepare_monerium_redeem_order(
            tmp.path(),
            &PrepareRedeemOrderInput {
                env: MoneriumEnvironment::Production,
                chain: MoneriumChain::Base,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                recipient_name: "Acme Europe",
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE"),
                recipient_iban: "DE89370400440532013000",
                amount_cents: 5_000,
                memo: None,
                source_draft_id: None,
                approving_principal_id: Uuid::new_v4(),
                approving_device_id: "mac-local-touchid",
                via_tor: true,
                ttl_seconds: 300,
            },
            now,
        )
        .unwrap();

        // Production without explicit opt-in is refused!
        let err = begin_verified_monerium_execution(
            tmp.path(),
            &BeginMoneriumExecutionInput {
                env: MoneriumEnvironment::Production,
                intent_id: &prod_prep.intent.intent_id,
                profile: SecurityProfile::PrivateCloud,
                offline_enforced: false,
                prefer_tor: true,
                tor_socks_proxy: Some("socks5h://127.0.0.1:9050"),
                production_opted_in: false,
                risk_acknowledged: true,
                owner_verified: true,
            },
            now,
        )
        .unwrap_err();
        assert_eq!(err.code(), "production_opt_in_required");

        // Bump PolicyEpoch -> execution MUST fail with policy_epoch_drift!
        let drifted = PolicyDimensions {
            offline_session_enforced: true,
            ..Default::default()
        };
        PolicyEpochStore::open(tmp.path())
            .observe(drifted, now)
            .unwrap();
        let drift_err = begin_verified_monerium_execution(
            tmp.path(),
            &BeginMoneriumExecutionInput {
                env: MoneriumEnvironment::Production,
                intent_id: &prod_prep.intent.intent_id,
                profile: SecurityProfile::PrivateCloud,
                offline_enforced: false,
                prefer_tor: true,
                tor_socks_proxy: Some("socks5h://127.0.0.1:9050"),
                production_opted_in: true,
                risk_acknowledged: true,
                owner_verified: true,
            },
            now,
        )
        .unwrap_err();
        assert_eq!(drift_err.code(), "approval_revalidation_failed");
        assert!(drift_err.to_string().contains("policy_epoch_drift"));
    }

    #[test]
    fn journals_isolate_sandbox_from_production_and_preserve_active_intents() {
        let tmp = tempfile::tempdir().unwrap();
        let now = Utc::now();
        seed_policy_epoch(tmp.path(), now);

        let sb = prepare_monerium_redeem_order(
            tmp.path(),
            &PrepareRedeemOrderInput {
                env: MoneriumEnvironment::Sandbox,
                chain: MoneriumChain::Gnosis,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                recipient_name: "Sandbox Test",
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE"),
                recipient_iban: "DE89370400440532013000",
                amount_cents: 1_000,
                memo: None,
                source_draft_id: None,
                approving_principal_id: Uuid::new_v4(),
                approving_device_id: "mac",
                via_tor: true,
                ttl_seconds: 300,
            },
            now,
        )
        .unwrap();
        begin_verified_monerium_execution(
            tmp.path(),
            &BeginMoneriumExecutionInput {
                env: MoneriumEnvironment::Sandbox,
                intent_id: &sb.intent.intent_id,
                profile: SecurityProfile::PrivateCloud,
                offline_enforced: false,
                prefer_tor: true,
                tor_socks_proxy: Some("socks5h://127.0.0.1:9050"),
                production_opted_in: false,
                risk_acknowledged: true,
                owner_verified: true,
            },
            now,
        )
        .unwrap();
        let fake_order = MoneriumOrder {
            id: "ord-sb-1".into(),
            profile: "p".into(),
            kind: crate::monerium::types::MoneriumOrderKind::Redeem,
            state: crate::monerium::types::MoneriumOrderState::Placed,
            amount: "10.00".into(),
            currency: "eur".into(),
            chain: "chiado".into(),
            address: "0x59cFC408d310697f9D3598e1BE75B0157a072407".into(),
            counterpart: None,
            memo: None,
            tx_hash: None,
            placed_at: now.to_rfc3339(),
            updated_at: now.to_rfc3339(),
        };
        finalize_monerium_execution(
            tmp.path(),
            MoneriumEnvironment::Sandbox,
            &sb.intent.intent_id,
            Some(&fake_order),
            None,
            None,
            now,
        )
        .unwrap();

        // Production MUST still treat DE89370400440532013000 as a first-time IBAN!
        let prod = prepare_monerium_redeem_order(
            tmp.path(),
            &PrepareRedeemOrderInput {
                env: MoneriumEnvironment::Production,
                chain: MoneriumChain::Gnosis,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                recipient_name: "Prod Test",
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE"),
                recipient_iban: "DE89370400440532013000",
                amount_cents: 1_000,
                memo: None,
                source_draft_id: None,
                approving_principal_id: Uuid::new_v4(),
                approving_device_id: "mac",
                via_tor: true,
                ttl_seconds: 300,
            },
            now,
        )
        .unwrap();
        assert!(
            prod.intent
                .preview
                .risks
                .iter()
                .any(|r| r.code == "first_time_iban")
        );

        // Active Submitting intent must survive 205 subsequent prepared intents.
        let active = prepare_monerium_redeem_order(
            tmp.path(),
            &PrepareRedeemOrderInput {
                env: MoneriumEnvironment::Sandbox,
                chain: MoneriumChain::Gnosis,
                account_kind: MoneriumAccountKind::SelfCustodyEoa,
                source_address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                recipient_name: "Active Wire",
                recipient_kind: MoneriumRecipientKind::Company,
                recipient_country: Some("DE"),
                recipient_iban: "DE89370400440532013000",
                amount_cents: 500,
                memo: None,
                source_draft_id: None,
                approving_principal_id: Uuid::new_v4(),
                approving_device_id: "mac",
                via_tor: true,
                ttl_seconds: 300,
            },
            now,
        )
        .unwrap();
        begin_verified_monerium_execution(
            tmp.path(),
            &BeginMoneriumExecutionInput {
                env: MoneriumEnvironment::Sandbox,
                intent_id: &active.intent.intent_id,
                profile: SecurityProfile::PrivateCloud,
                offline_enforced: false,
                prefer_tor: true,
                tor_socks_proxy: Some("socks5h://127.0.0.1:9050"),
                production_opted_in: false,
                risk_acknowledged: true,
                owner_verified: true,
            },
            now,
        )
        .unwrap();
        for _ in 0..205 {
            let _ = prepare_monerium_redeem_order(
                tmp.path(),
                &PrepareRedeemOrderInput {
                    env: MoneriumEnvironment::Sandbox,
                    chain: MoneriumChain::Gnosis,
                    account_kind: MoneriumAccountKind::SelfCustodyEoa,
                    source_address: "0x59cFC408d310697f9D3598e1BE75B0157a072407",
                    recipient_name: "Filler",
                    recipient_kind: MoneriumRecipientKind::Company,
                    recipient_country: Some("DE"),
                    recipient_iban: "DE89370400440532013000",
                    amount_cents: 100,
                    memo: None,
                    source_draft_id: None,
                    approving_principal_id: Uuid::new_v4(),
                    approving_device_id: "mac",
                    via_tor: true,
                    ttl_seconds: 300,
                },
                now,
            )
            .unwrap();
        }
        let sb_journal =
            load_monerium_journal_read_only(tmp.path(), MoneriumEnvironment::Sandbox).unwrap();
        assert!(
            sb_journal
                .intents
                .iter()
                .any(|i| i.intent_id == active.intent.intent_id)
        );

        // Ambiguous HTTP 4xx/5xx classification.
        for code in [408, 409, 425, 429, 500, 502, 503, 504] {
            assert!(is_ambiguous_http_status(code), "expected {code} ambiguous");
        }
        for code in [400, 401, 403, 404, 422] {
            assert!(!is_ambiguous_http_status(code), "expected {code} definite");
        }
    }
}
