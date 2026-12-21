use super::*;
use crate::provider_stream::IncrementalSseTranslator;

pub(crate) fn uncertain() -> DoorFailure {
    DoorFailure::new(
        StatusCode::BAD_GATEWAY,
        "boundless_payment_pending",
        "Payment is being checked. See Boundless activity.",
    )
}

const REFUND_TRAILER_WAIT: Duration = Duration::from_secs(15);

pub(crate) struct PaidResponse {
    state: DoorState,
    _sender: Arc<SenderSidecarClient>,
    session: watch::Receiver<()>,
    id: Uuid,
    amount: u64,
    cap_micro_usd: u64,
    answer: VeniceAnswer,
}

impl PaidResponse {
    pub(super) fn new(
        state: DoorState,
        sender: Arc<SenderSidecarClient>,
        id: Uuid,
        cap_micro_usd: u64,
        answer: VeniceAnswer,
        session: watch::Receiver<()>,
    ) -> Result<Self, DoorFailure> {
        let receipt = state
            .all_spend_receipts()
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(uncertain)?;
        let payment = receipt.boundless.ok_or_else(uncertain)?;
        let amount = receipt.authorized_max_micro_usd;
        if let Some(header) = answer.headers.get("payment-response")
            && let Ok(report) = protocol::response_capped(
                header,
                &payment.payer,
                SURPLUS_BASE_NETWORK,
                amount,
                cap_micro_usd,
            )
        {
            state
                .record(id, BoundlessProof::ReportedDebit(report.transaction))
                .map_err(|_| uncertain())?;
        }
        // 402, 412, 429 and transport failures after signing are all unresolved.
        if answer.status != 200 {
            return Err(uncertain());
        }
        Ok(Self {
            state,
            _sender: sender,
            session,
            id,
            amount,
            cap_micro_usd,
            answer,
        })
    }

    pub(crate) async fn whole(mut self, model: &str) -> Result<Vec<u8>, DoorFailure> {
        let bytes = tokio::select! {
            biased;
            _ = self.session.changed() => return Err(uncertain()),
            result = self.answer.whole() => result.map_err(|_| uncertain())?,
        };
        let json: Value = serde_json::from_slice(&bytes).map_err(|_| uncertain())?;
        if json.get("error").is_some_and(|v| !v.is_null())
            || json.get("model").is_some_and(|v| v != model)
            || !json["choices"][0]["message"]["content"].is_string()
        {
            return Err(uncertain());
        }
        self.state
            .record(self.id, BoundlessProof::Answered)
            .map_err(|_| uncertain())?;
        Ok(bytes)
    }

    pub(crate) fn stream(
        mut self,
        model: &str,
        map: Option<RedactionMap>,
    ) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
        let (tx, rx) = mpsc::channel(32);
        let mut translator =
            IncrementalSseTranslator::new(ROUTE.destination_host(), Some(model.into()), map);
        tokio::spawn(async move {
            let mut channel = Some(tx);
            let mut line = Vec::new();
            let mut total = 0usize;
            let mut trailer_deadline: Option<tokio::time::Instant> = None;
            loop {
                // Closing Chat before completion stops generation. After completion wait up to
                // 15s for the separate `: x402` refund trailer so settlement stays bounded.
                let chunk = if let Some(deadline) = trailer_deadline {
                    tokio::select! {
                        biased;
                        _ = self.session.changed() => break,
                        _ = tokio::time::sleep_until(deadline) => break,
                        piece = self.answer.piece() => piece,
                    }
                } else {
                    tokio::select! {
                        biased;
                        _ = self.session.changed() => break,
                        _ = async { if let Some(tx) = &channel { tx.closed().await } }, if channel.is_some() => break,
                        piece = self.answer.piece() => piece,
                    }
                };
                let Ok(Some(bytes)) = chunk else { break };
                total += bytes.len();
                if total > 8 << 20 {
                    break;
                }
                for part in bytes.split_inclusive(|b| *b == b'\n') {
                    line.extend_from_slice(part);
                    if line.last() == Some(&b'\n') {
                        if self.refund_comment(&line) && trailer_deadline.is_some() {
                            line.clear();
                            break;
                        }
                        line.clear();
                    }
                }
                if line.len() > 1 << 20 {
                    break;
                }
                let Some(tx) = &channel else { continue };
                for mut event in translator.push_bytes(&bytes) {
                    if matches!(event, StreamEvent::Completed { .. })
                        && self
                            .state
                            .record(self.id, BoundlessProof::Answered)
                            .is_err()
                    {
                        event = crate::provider_stream::failure_to_stream_event(&uncertain());
                    }
                    if tx.send(event).await.is_err() && !translator.is_finished() {
                        return;
                    }
                }
                if translator.is_finished() {
                    // Even an upstream error may be followed by a full refund.
                    channel.take();
                    trailer_deadline = Some(tokio::time::Instant::now() + REFUND_TRAILER_WAIT);
                }
            }
            let _ = self.refund_comment(&line);
            self.state.changes.send_replace(());
            if let Some(tx) = channel {
                for event in translator.finish_eof() {
                    let _ = tx.send(event).await;
                }
            }
        });
        Ok(rx)
    }

    fn refund_comment(&self, line: &[u8]) -> bool {
        if line.starts_with(b": x402 ")
            && let Ok(line) = std::str::from_utf8(line)
            && let Ok(report) = protocol::refund_capped(line, self.amount, self.cap_micro_usd)
        {
            if self
                .state
                .record(self.id, BoundlessProof::ReportedRefund(report))
                .is_err()
            {
                // The persisted debit remains unresolved. Never display an unsaved refund.
                self.state.changes.send_replace(());
            }
            return true;
        }
        false
    }
}
