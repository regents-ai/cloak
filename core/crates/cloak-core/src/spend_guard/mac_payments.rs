//! Attach earlier Mac proof to the same spending receipt. This operation has no
//! signing path. The sender can only check an existing authorization or refund.

use super::*;
use crate::boundless::{Refund, valid_hash};
use crate::surplus::{SURPLUS_BASE_NETWORK, SURPLUS_BASE_USDC};

const MISMATCH: &str = "The old Boundless receipt doesn’t match the spending history. Keep the original files together.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedPayment {
    id: Uuid,
    rail: String,
    model: String,
    payer: String,
    payee: String,
    asset: String,
    dedup: String,
    amount: u64,
    nonce: String,
    valid_before: u64,
    #[serde(rename = "appID")]
    app_id: Option<Uuid>,
    reservation: Option<Uuid>,
    state: String,
    from_block: Option<u64>,
    #[serde(default)]
    answered: bool,
    reported_transaction: Option<String>,
    reported_refund: Option<Refund>,
    debit: Option<VerifiedTransfer>,
    refund: Option<VerifiedTransfer>,
}

impl SavedPayment {
    fn matches(&self, r: &SpendReceipt) -> bool {
        self.reservation.is_none_or(|id| id == r.id)
            && self.app_id == r.app_id
            && self.amount == r.authorized_max_micro_usd
            && self.amount > 0
            && self.asset.eq_ignore_ascii_case(SURPLUS_BASE_USDC)
            && r.provider == "boundless_x402"
            && r.recipient
                .as_ref()
                .is_some_and(|addr| addr.eq_ignore_ascii_case(&self.payee))
            && r.network == Some(PaymentNetworkId::Base)
            && r.chain_id == Some(8453)
            && r.asset == "USDC"
    }

    fn into_recovery(
        self,
        receipt: &SpendReceipt,
        via_tor: bool,
    ) -> Result<BoundlessPayment, String> {
        let settled = receipt.status == SpendReceiptStatus::Settled;
        let net = receipt.actual_charge_micro_usd.unwrap_or(self.amount);
        let credited = self.amount.checked_sub(net).ok_or(MISMATCH)?;
        if credited > 0
            && (!settled
                || self.reported_refund.as_ref().map(|r| r.amount_micro_usd) != Some(credited))
        {
            return Err(MISMATCH.into());
        }
        if let Some(confirmed) = receipt.tx_hash.as_deref()
            && self
                .debit
                .as_ref()
                .is_some_and(|d| d.finalized && !d.transaction.eq_ignore_ascii_case(confirmed))
        {
            return Err(MISMATCH.into());
        }
        if !valid_hash(&self.nonce)
            || self.valid_before > i64::MAX as u64
            || self.payer.len() != 42
            || !self.payer.starts_with("0x")
            || !self.payer[2..].bytes().all(|c| c.is_ascii_hexdigit())
            || self.reported_refund.as_ref().is_some_and(|report| {
                report
                    .amount_micro_usd
                    .checked_add(report.charged_micro_usd)
                    != Some(self.amount)
                    || report
                        .transaction
                        .as_deref()
                        .is_some_and(|tx| !valid_hash(tx))
            })
        {
            return Err(MISMATCH.into());
        }
        // A provider's transaction ID is a lookup hint. A held debit still
        // needs independent confirmation, even if the old journal saw a block.
        let reported_debit = self
            .debit
            .as_ref()
            .map(|p| p.transaction.clone())
            .or_else(|| receipt.tx_hash.clone())
            .or(self.reported_transaction)
            .filter(|tx| valid_hash(tx));
        let debit = self.debit.filter(|p| {
            settled && p.finalized && valid_hash(&p.transaction) && valid_hash(&p.block_hash)
        });
        if credited > 0 && debit.is_none() {
            return Err(MISMATCH.into());
        }
        // The 0.11 journal and the spending counters were written separately.
        // An uncredited refund must still be reconciled by the normal reader.
        let verified = debit.is_some();
        let refund = self.refund.filter(|tx| {
            credited > 0
                && tx.finalized
                && valid_hash(&tx.transaction)
                && valid_hash(&tx.block_hash)
                && debit.as_ref().is_some_and(|d| {
                    d.block_number <= tx.block_number && d.transaction != tx.transaction
                })
                && self
                    .reported_refund
                    .as_ref()
                    .and_then(|p| p.transaction.as_ref())
                    == Some(&tx.transaction)
        });
        Ok(BoundlessPayment {
            model: self.model,
            payer: self.payer,
            nonce: self.nonce,
            valid_before: self.valid_before,
            from_block: self.from_block.unwrap_or_default(),
            approval_hash: String::new(),
            via_tor,
            answered: self.answered,
            reported_debit,
            reported_refund: self.reported_refund,
            debit,
            refund,
            needs_manual_tx: false,
            request_hash: None,
            approval_binding: None,
            task_id: None,
            policy_epoch: None,
            lifecycle_stage: Some(if verified {
                OperationLifecycleStage::Verified
            } else {
                OperationLifecycleStage::NeedsReconciliation
            }),
        })
    }
}

// 0.11 kept settlement identifiers after users cleared their visible history.
// Only revive an outstanding refund. The original counters already include the debit.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MacSettlement {
    idempotency_key: String,
    #[serde(deserialize_with = "de_flexible_ts")]
    timestamp: DateTime<Utc>,
    #[serde(rename = "appID", alias = "appId")]
    app_id: Option<Uuid>,
    settled: bool,
    committed_micro_usd: u64,
    #[serde(default)]
    refunded_micro_usd: u64,
    tx_hash: Option<String>,
}

#[derive(Default, Deserialize)]
struct MacHistory {
    #[serde(default, rename = "settledRecords")]
    records: BTreeMap<Uuid, MacSettlement>,
}

impl MacHistory {
    fn read(file: Option<&Path>) -> Result<Self, String> {
        let Some(dir) = file.and_then(Path::parent) else {
            return Ok(Self::default());
        };
        let path = dir.join("wallet/spend-receipts.json");
        let raw =
            storage::read_bounded_regular_file_if_present(&path, 32 << 20, "Mac payment record")
                .map_err(|_| MISMATCH)?;
        match raw {
            Some(data) => serde_json::from_slice(&data).map_err(|_| MISMATCH.to_owned()),
            None => Ok(Self::default()),
        }
    }

    fn pending(&self, key: &str, payment: &SavedPayment) -> Result<Option<SpendReceipt>, String> {
        let Some((id, rec)) = self
            .records
            .iter()
            .find(|(_, rec)| rec.idempotency_key == key)
        else {
            return Ok(None);
        };
        let Some(report) = payment.reported_refund.as_ref() else {
            return Ok(None);
        };
        if !rec.settled
            || rec.app_id != payment.app_id
            || rec.committed_micro_usd != payment.amount
            || payment.reservation.is_some_and(|r| r != *id)
            || rec.tx_hash.is_none()
            || payment.debit.as_ref().is_none_or(|d| !d.finalized)
        {
            return Err(MISMATCH.into());
        }
        if rec.refunded_micro_usd >= report.amount_micro_usd {
            return Ok(None);
        }
        Ok(Some(SpendReceipt {
            id: *id,
            boundless: None,
            idempotency_key: key.to_owned(),
            app_id: rec.app_id,
            timestamp: rec.timestamp,
            service: "Boundless inference".into(),
            provider: "boundless_x402".into(),
            recipient: Some(payment.payee.clone()),
            network: Some(PaymentNetworkId::Base),
            chain_id: Some(8453),
            asset: "USDC".into(),
            authorized_max_micro_usd: rec.committed_micro_usd,
            actual_charge_micro_usd: Some(rec.committed_micro_usd - rec.refunded_micro_usd),
            network_fee_micro_usd: None,
            tx_hash: rec.tx_hash.clone(),
            status: SpendReceiptStatus::Settled,
            leaves_this_device: "Previous Mac request".into(),
            funding_kind: Some(SpendFundingKind::WalletPayment),
            cost_source: Some(SpendCostSource::Reported),
            diem_credits_micro_usd: None,
            usd_credits_micro_usd: None,
        }))
    }
}

impl SpendReceipt {
    /// A hold from before the encrypted Mac journal is unlocked has no payer
    /// yet. It still counts as a pending payment.
    pub fn blocks_boundless_for(&self, payer: &str) -> bool {
        matches!(
            self.status,
            SpendReceiptStatus::Ambiguous | SpendReceiptStatus::Reserved
        ) && self
            .boundless
            .as_ref()
            .map_or(self.provider == "boundless_x402", |p| {
                p.payer.eq_ignore_ascii_case(payer) && p.blocks_next_payment()
            })
    }
}

impl SpendLedger {
    /// Receives the authenticated 0.11 journal, never a model response.
    pub fn restore_mac_boundless(&mut self, json: &[u8], via_tor: bool) -> Result<usize, String> {
        let payments: Vec<SavedPayment> = serde_json::from_slice(json)
            .map_err(|_| "Couldn’t read the original Boundless payment history.")?;
        self.try_with_locked_disk(move |s| {
            if s.is_corrupted() {
                return Err("Restore your spending history first.".into());
            }
            let mut updates = BTreeMap::new();
            let mut history = None;
            let mut pending: Vec<SpendReceipt> = Vec::new();
            for item in payments
                .into_iter()
                .filter(|p| p.rail == SURPLUS_BASE_NETWORK)
            {
                let key = format!("{}:{}", item.dedup, item.id.to_string().to_uppercase());
                let Some(idx) = s.receipts.iter().position(|r| r.idempotency_key == key) else {
                    if item.state == "submitting" {
                        return Err(MISMATCH.into());
                    }
                    if item.state == "debited"
                        && item
                            .reported_refund
                            .as_ref()
                            .is_some_and(|r| r.transaction.is_some() && r.amount_micro_usd > 0)
                    {
                        let old = match &history {
                            Some(old) => old,
                            None => history.insert(MacHistory::read(s.file.as_deref())?),
                        };
                        if let Some(mut r) = old.pending(&key, &item)? {
                            if !item.matches(&r)
                                || s.receipts.iter().chain(&pending).any(|p| p.id == r.id)
                            {
                                return Err(MISMATCH.into());
                            }
                            r.boundless = Some(Box::new(item.into_recovery(&r, via_tor)?));
                            pending.push(r);
                        }
                    }
                    continue;
                };
                let r = &s.receipts[idx];
                if r.boundless.is_some()
                    || matches!(
                        r.status,
                        SpendReceiptStatus::Failed | SpendReceiptStatus::Released
                    )
                {
                    continue;
                }
                if !item.matches(r) || updates.contains_key(&idx) {
                    return Err(MISMATCH.into());
                }
                let settled = r.status == SpendReceiptStatus::Settled;
                let payment = match item.state.as_str() {
                    "quoted" | "reserved" | "cancelled" | "unused"
                        if !settled && item.debit.is_none() =>
                    {
                        None
                    }
                    "submitting" | "debited" => Some(item.into_recovery(r, via_tor)?),
                    _ => return Err(MISMATCH.into()),
                };
                updates.insert(idx, payment);
            }
            let count = updates.len() + pending.len();
            if count == 0 {
                return Ok(0);
            }
            let previous = s.snapshot_ram_state();
            for (idx, payment) in updates {
                let r = &mut s.receipts[idx];
                let (amount, at, app, prior) =
                    (r.authorized_max_micro_usd, r.timestamp, r.app_id, r.status);
                if let Some(payment) = payment {
                    if payment.debit.is_none() {
                        r.status = SpendReceiptStatus::Ambiguous;
                    }
                    r.boundless = Some(Box::new(payment));
                    if prior == SpendReceiptStatus::Reserved {
                        s.record_committed_spend(amount, at, app);
                    }
                } else {
                    r.status = SpendReceiptStatus::Released;
                    if prior == SpendReceiptStatus::Ambiguous {
                        s.uncommit_spend(amount, at, app);
                    }
                }
            }
            if !pending.is_empty() {
                s.receipts.extend(pending);
                s.receipts.sort_by_key(|r| std::cmp::Reverse(r.timestamp));
            }
            s.commit_or_rollback(previous).map(|()| count)
        })
    }
}
