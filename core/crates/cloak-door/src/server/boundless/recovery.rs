use super::*;
use cloak_core::spend_guard::OperationLifecycleStage;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Observation {
    transfer: Option<VerifiedTransfer>,
    #[serde(default, alias = "authorizationUsed")]
    used_not_in_window: bool,
}

fn debit_query(
    payer: &str,
    payee: &str,
    nonce: &str,
    amount: u64,
    from_block: u64,
    tx: Option<&str>,
) -> Value {
    json!({"kind": "debit", "payer": payer, "payee": payee, "nonce": nonce, "amount": amount, "fromBlock": from_block, "transaction": tx})
}

impl DoorState {
    async fn recovery_sender(
        &self,
        payment_via_tor: bool,
    ) -> Result<Arc<SenderSidecarClient>, DoorFailure> {
        let cfg = self.config();
        check_route(&cfg)?;
        self.checkout()?
            .cloud
            .provider_sender(payment_via_tor || via_tor(&cfg))
            .await
    }
    pub async fn reconcile_boundless(&self) -> Result<usize, DoorFailure> {
        let checkout = self.checkout()?;
        let Ok(_single_flight) = checkout.reconciling.try_lock() else {
            return Ok(0);
        };
        let mut session = checkout.session.subscribe();
        tokio::select! { biased; _ = session.changed() => Ok(0), result = self.check_pending_payments() => result }
    }
    pub async fn reconcile_boundless_tx(&self, id: Uuid, tx_hash: &str) -> Result<(), DoorFailure> {
        let tx = tx_hash.trim();
        if !crate::sender::is_tx_hash(tx) {
            return Err(stopped(
                "Enter a valid 0x Base transaction hash (66 characters).",
            ));
        }
        let receipt = self
            .all_spend_receipts()
            .into_iter()
            .find(|r| r.id == id && r.boundless.is_some())
            .ok_or_else(|| stopped("Payment receipt not found."))?;
        let p = receipt
            .boundless
            .as_ref()
            .ok_or_else(DoorFailure::invalid_upstream)?;
        let recipient = receipt
            .recipient
            .as_deref()
            .ok_or_else(DoorFailure::invalid_upstream)?;
        let sender = self.recovery_sender(p.via_tor).await?;
        let obs: Observation = sender
            .boundless_read(debit_query(
                &p.payer,
                recipient,
                &p.nonce,
                receipt.authorized_max_micro_usd,
                p.from_block,
                Some(tx),
            ))
            .await?;
        let proof = obs.transfer.ok_or_else(|| {
            stopped("Transaction not found yet on Base, or does not match this payment.")
        })?;
        self.record(receipt.id, BoundlessProof::Debit(proof))
    }
    async fn check_pending_payments(&self) -> Result<usize, DoorFailure> {
        let (mut checked, mut failure) = (0, None);
        for receipt in self.all_spend_receipts() {
            let Some(p) = &receipt.boundless else {
                continue;
            };
            // A stalled response and a dropped client both leave PossiblySent behind.
            // Look up that authorization without waiting for the quote to expire.
            let waiting_to_sign = p.lifecycle_stage == Some(OperationLifecycleStage::Reserved)
                && Utc::now().timestamp() <= p.valid_before as i64;
            if (receipt.status != SpendReceiptStatus::Ambiguous && !p.refund_pending())
                || (p.needs_manual_tx && p.debit.is_none())
                || waiting_to_sign
            {
                continue;
            }
            let sender = match self.recovery_sender(p.via_tor).await {
                Ok(sender) => sender,
                Err(err) => {
                    failure = Some(err);
                    continue;
                }
            };
            match self.check_payment(&sender, &receipt).await {
                Ok(()) => checked += 1,
                Err(err) => failure = Some(err),
            }
        }
        failure.map_or(Ok(checked), Err)
    }
    pub(super) async fn check_payment_by_id(
        &self,
        sender: &SenderSidecarClient,
        id: Uuid,
    ) -> Result<(), DoorFailure> {
        let Some(receipt) = self
            .all_spend_receipts()
            .into_iter()
            .find(|r| r.id == id && r.boundless.is_some())
        else {
            return Ok(());
        };
        self.check_payment(sender, &receipt).await
    }

    async fn check_payment(
        &self,
        sender: &SenderSidecarClient,
        r: &SpendReceipt,
    ) -> Result<(), DoorFailure> {
        let p = r
            .boundless
            .as_ref()
            .ok_or_else(DoorFailure::invalid_upstream)?;
        if r.chain_id != Some(8453) || r.provider != "boundless_x402" {
            return Err(stopped("Payment network mismatch."));
        }
        let recipient = r
            .recipient
            .as_deref()
            .ok_or_else(DoorFailure::invalid_upstream)?;
        if r.status == SpendReceiptStatus::Ambiguous {
            let lookup = |tx: Option<&str>| {
                let q = debit_query(
                    &p.payer,
                    recipient,
                    &p.nonce,
                    r.authorized_max_micro_usd,
                    p.from_block,
                    tx,
                );
                sender.boundless_read::<Observation>(q)
            };
            let expired = Utc::now().timestamp() > p.valid_before as i64;
            let tx = p
                .debit
                .as_ref()
                .map(|d| d.transaction.as_str())
                .or(p.reported_debit.as_deref());
            let obs = match lookup(tx).await {
                Ok(found) if found.transfer.is_some() => found,
                _ if tx.is_some() && expired => lookup(None).await?,
                Err(err) => return Err(err),
                Ok(other) => other,
            };
            if let Some(proof) = obs.transfer {
                let finalized = proof.finalized;
                self.record(r.id, BoundlessProof::Debit(proof))?;
                if !finalized {
                    return Ok(());
                }
            } else if obs.used_not_in_window && expired {
                // While a response can still arrive, give the receipt and RPC logs time to catch up.
                return self.record(r.id, BoundlessProof::NeedsManualTx);
            } else {
                if expired {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Expiry {
                        unused_after_expiry: bool,
                    }
                    let expiry: Expiry = sender.boundless_read(
                        json!({"kind": "expiry", "payer": p.payer, "nonce": p.nonce, "validBefore": p.valid_before}),
                    ).await?;
                    if expiry.unused_after_expiry {
                        self.record(r.id, BoundlessProof::UnusedAfterExpiry)?;
                    }
                }
                return Ok(());
            }
        }
        if p.refund.is_none()
            && let Some(report) = &p.reported_refund
            && let Some(tx) = &report.transaction
        {
            let resp: Observation = sender.boundless_read(
                json!({"kind": "refund", "payer": p.payer, "source": recipient, "amount": report.amount_micro_usd, "transaction": tx}),
            ).await?;
            if let Some(proof) = resp.transfer.filter(|proof| proof.finalized) {
                self.record(r.id, BoundlessProof::Refund(proof))?;
            }
        }
        Ok(())
    }
}
