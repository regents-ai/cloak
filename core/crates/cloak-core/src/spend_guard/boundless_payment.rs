//! The spending receipt is also the recovery record. It never contains the request body,
//! a payment signature or a wallet key. Only the approved caller can initiate a payment.
use super::*;
use crate::approval_contract::{APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3};
use crate::boundless::{Approved, Refund, valid_hash};

/// Unified durable operation lifecycle shared across `SpendLedger` and `HostLedger`:
/// `Prepared -> Approved -> Reserved -> PossiblySent -> Verified` / `NeedsReconciliation` / `Cancelled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationLifecycleStage {
    Prepared,
    Approved,
    Reserved,
    PossiblySent,
    Verified,
    NeedsReconciliation,
    Cancelled,
}

impl OperationLifecycleStage {
    pub const fn blocks_retry(self) -> bool {
        matches!(
            self,
            Self::Reserved | Self::PossiblySent | Self::NeedsReconciliation
        )
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Verified | Self::Cancelled)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Approved => "approved",
            Self::Reserved => "reserved",
            Self::PossiblySent => "possiblySent",
            Self::Verified => "verified",
            Self::NeedsReconciliation => "needsReconciliation",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_stage_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "prepared" => Some(Self::Prepared),
            "approved" => Some(Self::Approved),
            "reserved" => Some(Self::Reserved),
            "possiblySent"
            | "possibly_sent"
            | "dispatch_claimed"
            | "submitted"
            | "broadcast"
            | "awaiting_confirmation" => Some(Self::PossiblySent),
            "verified" | "confirmed" => Some(Self::Verified),
            "needsReconciliation" | "needs_reconciliation" | "outcome_unknown" => {
                Some(Self::NeedsReconciliation)
            }
            "cancelled" | "canceled" | "declined" | "expired" | "grant_revoked"
            | "reverted_with_fees" | "reverted" | "failed" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoundlessReservationContext {
    pub caller_override: Option<String>,
    pub task_id: Option<String>,
    pub policy_epoch: Option<u64>,
    pub approval_binding: Option<ApprovalBindingV3>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppLimits {
    pub daily: Option<u64>,
    pub monthly: Option<u64>,
    pub per_call: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedTransfer {
    pub transaction: String,
    pub block_hash: String,
    pub block_number: u64,
    pub log_index: u64,
    pub finalized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundlessPayment {
    pub model: String,
    pub payer: String,
    pub nonce: String,
    pub valid_before: u64,
    pub from_block: u64,
    pub approval_hash: String,
    pub via_tor: bool,
    #[serde(default)]
    pub answered: bool,
    pub reported_debit: Option<String>,
    pub reported_refund: Option<Refund>,
    pub debit: Option<VerifiedTransfer>,
    pub refund: Option<VerifiedTransfer>,
    #[serde(default)]
    pub needs_manual_tx: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_binding: Option<ApprovalBindingV3>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_stage: Option<OperationLifecycleStage>,
}

impl BoundlessPayment {
    pub fn effective_lifecycle_stage(&self, status: SpendReceiptStatus) -> OperationLifecycleStage {
        if self.debit.as_ref().is_some_and(|tx| tx.finalized)
            || status == SpendReceiptStatus::Settled
        {
            return OperationLifecycleStage::Verified;
        }
        if matches!(
            status,
            SpendReceiptStatus::Failed | SpendReceiptStatus::Released
        ) {
            return OperationLifecycleStage::Cancelled;
        }
        if self.needs_manual_tx {
            return OperationLifecycleStage::NeedsReconciliation;
        }
        self.lifecycle_stage
            .unwrap_or(OperationLifecycleStage::PossiblySent)
    }

    pub fn blocks_next_payment(&self) -> bool {
        self.debit.is_none()
            || !self.answered
            || self.needs_manual_tx
            || self.lifecycle_stage == Some(OperationLifecycleStage::NeedsReconciliation)
    }

    pub fn refund_pending(&self) -> bool {
        self.refund.is_none()
            && self
                .reported_refund
                .as_ref()
                .is_some_and(|r| r.transaction.is_some())
    }

    /// No estimate or unverified refund can lower the recorded cost.
    pub fn net_cost(&self, upfront: u64) -> Option<u64> {
        self.debit.as_ref().filter(|tx| tx.finalized)?;
        match &self.reported_refund {
            Some(r) if self.refund.is_some() => upfront.checked_sub(r.amount_micro_usd),
            Some(r) if r.amount_micro_usd < 500 && r.transaction.is_none() => Some(upfront),
            _ => None,
        }
    }
}

// Reports from the server are hints. Only a matching, finalized transfer or the finalized
// unused authorization changes accounting. A timeout and a wallet balance prove neither.
pub enum BoundlessProof {
    MarkPossiblySent,
    NeedsReconciliation,
    Answered,
    ReportedDebit(String),
    ReportedRefund(Refund),
    Debit(VerifiedTransfer),
    Refund(VerifiedTransfer),
    NeedsManualTx,
    NotSigned,
    UnusedAfterExpiry,
}

impl SpendLedger {
    fn payment_write<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let path = self
            .file
            .clone()
            .ok_or("Payment history needs local storage.")?;
        storage::with_file_lock::<_, std::io::Error>(&path, || {
            self.reload_if_changed();
            if self.is_corrupted() || (self.disk_stamp.is_some() && !path.is_file()) {
                return Ok(Err("Payment history is unavailable.".to_owned()));
            }
            Ok(f(self))
        })
        .map_err(|_| "Couldn’t open payment history.".to_owned())?
    }

    /// Explicit startup-only reconciliation (reads such as `open_readonly`, `snapshot`, and
    /// `all_receipts` remain strictly side-effect free). Promotes interrupted non-Boundless
    /// reservations to `Ambiguous` and marks interrupted unverified Boundless attempts as
    /// `NeedsReconciliation` so holds stay intact and automatic retries are blocked.
    pub fn reconcile_startup(&mut self) -> Result<usize, String> {
        self.try_with_locked_disk(|s| {
            if s.is_corrupted() {
                return Err("Payment history is unavailable.".to_owned());
            }
            let snapshot = s.snapshot_ram_state();
            let mut promoted = 0usize;
            let mut commit_entries = Vec::new();
            for r in &mut s.receipts {
                if r.boundless.is_none() && r.status == SpendReceiptStatus::Reserved {
                    r.status = SpendReceiptStatus::Ambiguous;
                    commit_entries.push((r.authorized_max_micro_usd, r.timestamp, r.app_id));
                    promoted += 1;
                } else if r.status == SpendReceiptStatus::Ambiguous
                    && let Some(p) = r.boundless.as_mut()
                    && p.debit.is_none()
                    && !matches!(
                        p.lifecycle_stage,
                        Some(OperationLifecycleStage::NeedsReconciliation)
                    )
                {
                    p.lifecycle_stage = Some(OperationLifecycleStage::NeedsReconciliation);
                    promoted += 1;
                }
            }
            if promoted == 0 {
                return Ok(0);
            }
            for (amt, ts, app_id) in commit_entries {
                s.record_committed_spend(amt, ts, app_id);
            }
            s.commit_or_rollback(snapshot).map(|()| promoted)
        })
    }

    /// Called only after review. Reserve the exact amount under the same lock as other
    /// apps. A crash from here on is recoverable by nonce, even before a response arrives.
    pub fn reserve_boundless(
        &mut self,
        reviewed: &Approved,
        app: Option<Uuid>,
        limits: AppLimits,
        policy: &SpendPolicy,
        from_block: u64,
    ) -> Result<Uuid, String> {
        self.reserve_boundless_with_context(
            reviewed,
            app,
            limits,
            policy,
            from_block,
            BoundlessReservationContext::default(),
        )
    }

    /// Reserves an approved Boundless payment alongside its exact canonical request digest,
    /// `ApprovalBindingV3`, task identity, and policy epoch atomically before signing/dispatch.
    pub fn reserve_boundless_with_context(
        &mut self,
        reviewed: &Approved,
        app: Option<Uuid>,
        limits: AppLimits,
        policy: &SpendPolicy,
        from_block: u64,
        ctx: BoundlessReservationContext,
    ) -> Result<Uuid, String> {
        let q = &reviewed.quote;
        let envelope = &q.envelope;
        let approval = &reviewed.approval;
        let id = Uuid::parse_str(&q.reservation_id).map_err(|_| "Invalid payment reference.")?;
        let caller = match (app, ctx.caller_override.as_deref()) {
            (Some(app_id), _) => app_id.to_string(),
            (None, Some(custom)) if !custom.trim().is_empty() => custom.trim().to_owned(),
            (None, _) => "chat".to_owned(),
        };
        if caller != envelope.caller || q.reserved_micro_usd != approval.amount_micro_usd {
            return Err("The payment request changed. Review it again.".into());
        }
        if let Some(binding) = &ctx.approval_binding
            && (binding.schema_version != APPROVAL_BINDING_SCHEMA_VERSION
                || binding.artifact_or_args_sha256 != q.request_hash
                || binding.max_cost_micro_usd < approval.amount_micro_usd
                || binding.challenge_nonce != approval.nonce)
        {
            return Err("Approval details do not match this Boundless payment.".into());
        }
        let chain = reviewed.chain_id()?;
        let key = crate::jcs::sha256_prefixed_jcs(&(
            "boundless_x402",
            chain,
            caller,
            &envelope.attempt_id,
        ))
        .map_err(|_| "Invalid request ID.")?;
        let quote = SpendQuote {
            idempotency_key: key,
            app_id: app,
            service: "Boundless inference".into(),
            provider: "boundless_x402".into(),
            recipient: Some(approval.pay_to.clone()),
            network: Some(PaymentNetworkId::Base),
            expected_chain_id: Some(chain),
            asset: if chain == 8453 { "USDC" } else { "test USDC" }.into(),
            max_micro_usd: approval.amount_micro_usd,
            leaves_this_device: "Reviewed messages and USDC payment".into(),
            funding_kind: SpendFundingKind::WalletPayment,
        };
        let payment = Box::new(BoundlessPayment {
            model: envelope.model.clone(),
            payer: envelope.payer.clone(),
            from_block,
            nonce: approval.nonce.clone(),
            valid_before: approval.valid_before,
            approval_hash: approval.approval_hash.clone(),
            via_tor: envelope.transport == "tor",
            answered: false,
            reported_debit: None,
            reported_refund: None,
            debit: None,
            refund: None,
            needs_manual_tx: false,
            request_hash: Some(q.request_hash.clone()),
            approval_binding: ctx.approval_binding,
            task_id: ctx.task_id,
            policy_epoch: ctx.policy_epoch,
            lifecycle_stage: Some(OperationLifecycleStage::Reserved),
        });
        self.payment_write(|s| {
            if s.receipts.iter().any(|r| {
                r.id == id
                    || r.chain_id == Some(chain)
                        && r.status == SpendReceiptStatus::Ambiguous
                        && r.boundless.as_ref().is_some_and(|p| {
                            p.payer.eq_ignore_ascii_case(&payment.payer) && p.blocks_next_payment()
                        })
            }) {
                return Err("Check your previous payment in Boundless activity.".into());
            }
            match s.authorize_inner(
                &quote,
                policy,
                limits,
                Utc::now(),
                Some((id, payment)),
                None,
            ) {
                SpendDecision::Approved { reservation_id } => Ok(reservation_id),
                SpendDecision::Rejected(reason) => Err(reason.to_string()),
                SpendDecision::IdempotentReplay { .. } => {
                    Err("This request is already paid.".into())
                }
            }
        })
    }

    pub fn record_boundless(&mut self, id: Uuid, proof: BoundlessProof) -> Result<(), String> {
        self.payment_write(|s| {
            let idx = s
                .receipts
                .iter()
                .position(|r| r.id == id && r.boundless.is_some())
                .ok_or("Payment record unavailable.")?;
            let snapshot = s.snapshot_ram_state();
            let r = &mut s.receipts[idx];
            let p = r.boundless.as_mut().ok_or("Missing payment details.")?;
            let amount = r.authorized_max_micro_usd;
            if r.status == SpendReceiptStatus::Failed {
                return Ok(());
            }
            match proof {
                BoundlessProof::MarkPossiblySent
                    if r.status == SpendReceiptStatus::Ambiguous && p.debit.is_none() =>
                {
                    if matches!(
                        p.lifecycle_stage,
                        Some(
                            OperationLifecycleStage::NeedsReconciliation
                                | OperationLifecycleStage::Cancelled
                        )
                    ) {
                        return Err("Payment requires reconciliation before retrying.".into());
                    }
                    p.lifecycle_stage = Some(OperationLifecycleStage::PossiblySent);
                }
                BoundlessProof::NeedsReconciliation
                    if r.status == SpendReceiptStatus::Ambiguous && p.debit.is_none() =>
                {
                    p.lifecycle_stage = Some(OperationLifecycleStage::NeedsReconciliation);
                }
                BoundlessProof::Answered => p.answered = true,
                BoundlessProof::ReportedDebit(tx) if valid_hash(&tx) && p.debit.is_none() => {
                    if p.reported_debit.as_ref().is_some_and(|old| old != &tx) {
                        return Err("Conflicting payment reports.".into());
                    }
                    p.reported_debit = Some(tx);
                }
                BoundlessProof::ReportedRefund(report)
                    if report
                        .charged_micro_usd
                        .checked_add(report.amount_micro_usd)
                        == Some(amount) =>
                {
                    if p.reported_refund.as_ref().is_some_and(|old| old != &report) {
                        return Err("Conflicting refund reports.".into());
                    }
                    p.reported_refund = Some(report);
                }
                BoundlessProof::Debit(tx)
                    if valid_hash(&tx.transaction) && valid_hash(&tx.block_hash) =>
                {
                    if p.debit
                        .as_ref()
                        .is_some_and(|old| old == &tx || old.finalized)
                    {
                        return Ok(());
                    }
                    if tx.finalized {
                        r.tx_hash = Some(tx.transaction.clone());
                        r.status = SpendReceiptStatus::Settled;
                        r.actual_charge_micro_usd = Some(amount);
                        r.cost_source = Some(SpendCostSource::Reported);
                        p.lifecycle_stage = Some(OperationLifecycleStage::Verified);
                    } else if matches!(
                        p.lifecycle_stage,
                        None | Some(OperationLifecycleStage::Reserved)
                    ) {
                        p.lifecycle_stage = Some(OperationLifecycleStage::PossiblySent);
                    }
                    p.debit = Some(tx);
                    p.needs_manual_tx = false;
                }
                BoundlessProof::NeedsManualTx
                    if r.status == SpendReceiptStatus::Ambiguous && p.debit.is_none() =>
                {
                    p.needs_manual_tx = true;
                    p.lifecycle_stage = Some(OperationLifecycleStage::NeedsReconciliation);
                }
                BoundlessProof::Refund(tx)
                    if tx.finalized
                        && valid_hash(&tx.block_hash)
                        && valid_hash(&tx.transaction)
                        && p.debit.as_ref().is_some_and(|d| {
                            d.finalized
                                && d.block_number <= tx.block_number
                                && d.transaction != tx.transaction
                        })
                        && p.reported_refund
                            .as_ref()
                            .and_then(|r| r.transaction.as_ref())
                            == Some(&tx.transaction) =>
                {
                    if p.refund.as_ref().is_some_and(|old| old != &tx) {
                        return Err("Conflicting refund.".into());
                    }
                    if p.refund.is_some() {
                        return Ok(());
                    }
                    let chain = r.chain_id;
                    let refund_amount = p
                        .reported_refund
                        .as_ref()
                        .map(|rep| rep.amount_micro_usd)
                        .unwrap_or(0);
                    let net = amount
                        .checked_sub(refund_amount)
                        .ok_or("Conflicting refund amount.")?;
                    // A Mac upgrade can already include the credit in its counters.
                    let remaining = r
                        .actual_charge_micro_usd
                        .unwrap_or(amount)
                        .checked_sub(net)
                        .filter(|delta| *delta <= refund_amount)
                        .ok_or("Conflicting refund amount.")?;
                    let (ts, app) = (r.timestamp, r.app_id);
                    if s.receipts.iter().any(|other| {
                        other.id != id
                            && other.chain_id == chain
                            && other
                                .boundless
                                .as_ref()
                                .and_then(|b| b.refund.as_ref())
                                .is_some_and(|f| {
                                    f.transaction == tx.transaction && f.log_index == tx.log_index
                                })
                    }) {
                        return Err("Refund already applied to another request.".into());
                    }
                    if let Some(receipt) = s.receipts.get_mut(idx) {
                        if let Some(payment) = receipt.boundless.as_mut() {
                            payment.refund = Some(tx);
                        }
                        receipt.actual_charge_micro_usd = Some(net);
                    }
                    if remaining > 0 {
                        s.uncommit_spend(remaining, ts, app);
                    }
                }
                BoundlessProof::NotSigned
                    if r.status == SpendReceiptStatus::Ambiguous
                        && p.debit.is_none()
                        && p.reported_debit.is_none()
                        && !p.answered
                        && !matches!(
                            p.lifecycle_stage,
                            Some(OperationLifecycleStage::NeedsReconciliation)
                        ) =>
                {
                    let (ts, app) = (r.timestamp, r.app_id);
                    r.status = SpendReceiptStatus::Failed;
                    p.debit = None;
                    p.reported_refund = None;
                    p.lifecycle_stage = Some(OperationLifecycleStage::Cancelled);
                    s.uncommit_spend(amount, ts, app);
                }
                BoundlessProof::UnusedAfterExpiry
                    if r.status == SpendReceiptStatus::Ambiguous && p.debit.is_none() =>
                {
                    let (ts, app) = (r.timestamp, r.app_id);
                    r.status = SpendReceiptStatus::Failed;
                    p.debit = None;
                    p.reported_refund = None;
                    p.lifecycle_stage = Some(OperationLifecycleStage::Cancelled);
                    s.uncommit_spend(amount, ts, app);
                }
                _ => return Ok(()),
            }
            s.commit_or_rollback(snapshot)
        })
    }

    pub(super) fn uncommit_spend(&mut self, amount: u64, ts: DateTime<Utc>, app: Option<Uuid>) {
        sub_micro(&mut self.daily_committed_micro_usd, &day_key(ts), amount);
        sub_micro(
            &mut self.monthly_committed_micro_usd,
            &month_key(ts),
            amount,
        );
        if let Some(id) = app {
            sub_micro(
                &mut self.daily_committed_by_app_micro_usd,
                &app_day_key(ts, id),
                amount,
            );
            sub_micro(
                &mut self.monthly_committed_by_app_micro_usd,
                &app_month_key(ts, id),
                amount,
            );
        }
    }
}
