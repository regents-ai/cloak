use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Observation {
    transfer: Option<VerifiedTransfer>,
    #[serde(default)]
    used_not_in_window: bool,
}

impl DoorState {
    /// Read-only. No wallet key, prompt, signed request or payment retry is available here.
    pub async fn reconcile_boundless(&self) -> Result<usize, DoorFailure> {
        let checkout = self.checkout()?;
        let Ok(_single_flight) = checkout.reconciling.try_lock() else {
            return Ok(0);
        };
        let mut session = checkout.session.subscribe();
        tokio::select! {
            biased;
            _ = session.changed() => Ok(0),
            result = self.check_pending_payments() => result,
        }
    }

    /// Manually verify a user-provided BaseScan transaction hash for a specific receipt.
    pub async fn reconcile_boundless_tx(&self, id: Uuid, tx_hash: &str) -> Result<(), DoorFailure> {
        let tx = tx_hash.trim();
        if tx.len() != 66
            || !tx.starts_with("0x")
            || !tx[2..].bytes().all(|b| b.is_ascii_hexdigit())
        {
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
        let cfg = self.config();
        check_route(&cfg)?;
        let sender = self
            .checkout()?
            .cloud
            .boundless_sender(p.via_tor || via_tor(&cfg))
            .await?;
        let obs: Observation = sender
            .boundless_read(json!({
                "kind": "debit",
                "payer": p.payer,
                "payee": recipient,
                "nonce": p.nonce,
                "amount": receipt.authorized_max_micro_usd,
                "fromBlock": p.from_block,
                "transaction": tx,
            }))
            .await?;
        let Some(proof) = obs.transfer else {
            return Err(stopped(
                "Transaction not found yet on Base, or does not match this payment.",
            ));
        };
        self.record(receipt.id, BoundlessProof::Debit(proof))?;
        Ok(())
    }

    async fn check_pending_payments(&self) -> Result<usize, DoorFailure> {
        let mut checked = 0;
        let mut failure = None;
        for receipt in self.all_spend_receipts() {
            let Some(payment) = &receipt.boundless else {
                continue;
            };
            if receipt.status != SpendReceiptStatus::Ambiguous && !payment.refund_pending() {
                continue;
            }
            if payment.needs_manual_tx && payment.debit.is_none() {
                continue;
            }
            // Don't poll for an authorization while its request is still starting.
            if payment.reported_debit.is_none()
                && !payment.answered
                && payment.debit.is_none()
                && Utc::now().timestamp() <= payment.valid_before as i64
            {
                continue;
            }
            let cfg = self.config();
            check_route(&cfg)?;
            let sender = self
                .checkout()?
                .cloud
                .boundless_sender(payment.via_tor || via_tor(&cfg))
                .await?;
            if let Err(error) = self.check_payment(&sender, &receipt).await {
                failure = Some(error);
            } else {
                checked += 1;
            }
        }
        failure.map_or(Ok(checked), Err)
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
            let lookup = |transaction: Option<&str>| {
                sender.boundless_read::<Observation>(json!({
                "kind":"debit","payer":p.payer,"payee":recipient,"nonce":p.nonce,
                "amount":r.authorized_max_micro_usd,"fromBlock":p.from_block,"transaction":transaction,
            }))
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
            } else if obs.used_not_in_window {
                self.record(r.id, BoundlessProof::NeedsManualTx)?;
                return Ok(());
            } else {
                if expired {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Expiry {
                        unused_after_expiry: bool,
                    }
                    let expiry: Expiry = sender.boundless_read(json!({
                        "kind":"expiry", "payer":p.payer, "nonce":p.nonce, "validBefore":p.valid_before
                    })).await?;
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
            let response: Observation = sender.boundless_read(json!({
                "kind":"refund","payer":p.payer,"source":recipient,"amount":report.amount_micro_usd,"transaction":tx,
            })).await?;
            if let Some(proof) = response.transfer.filter(|proof| proof.finalized) {
                self.record(r.id, BoundlessProof::Refund(proof))?;
            }
        }
        Ok(())
    }
}
