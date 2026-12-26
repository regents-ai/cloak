use super::*;
use crate::provider_stream::IncrementalSseTranslator;

pub(crate) fn uncertain() -> DoorFailure {
    DoorFailure::bad_gateway(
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
    reported_debit_tx: Option<String>,
}

impl PaidResponse {
    pub(super) fn new(
        state: DoorState,
        _sender: Arc<SenderSidecarClient>,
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
        let (payment, amount) = (
            receipt.boundless.ok_or_else(uncertain)?,
            receipt.authorized_max_micro_usd,
        );
        let mut reported_debit_tx = None;
        if let Some(hdr) = answer
            .headers
            .get("payment-response")
            .or_else(|| answer.headers.get("x-payment-response"))
            && let Ok(rep) = protocol::response_capped(
                hdr,
                &payment.payer,
                SURPLUS_BASE_NETWORK,
                amount,
                cap_micro_usd,
            )
        {
            state
                .record(id, BoundlessProof::ReportedDebit(rep.transaction.clone()))
                .map_err(|_| uncertain())?;
            reported_debit_tx = Some(rep.transaction);
        }
        if answer.status != 200 {
            return Err(uncertain());
        }
        Ok(Self {
            state,
            _sender,
            session,
            id,
            amount,
            cap_micro_usd,
            answer,
            reported_debit_tx,
        })
    }

    pub(crate) fn reported_debit(&self) -> Option<&str> {
        self.reported_debit_tx.as_deref()
    }

    pub(crate) async fn whole(self, model: &str) -> Result<Vec<u8>, DoorFailure> {
        self.whole_for_mode(model, false).await
    }

    pub(crate) async fn whole_for_mode(
        self,
        model: &str,
        allow_tool_calls: bool,
    ) -> Result<Vec<u8>, DoorFailure> {
        self.whole_for_mode_cancellable(model, allow_tool_calls, None)
            .await
    }

    pub(crate) async fn whole_for_mode_cancellable(
        self,
        model: &str,
        allow_tool_calls: bool,
        cancel: Option<&mut watch::Receiver<bool>>,
    ) -> Result<Vec<u8>, DoorFailure> {
        let Self {
            state,
            _sender,
            mut session,
            id,
            answer,
            ..
        } = self;
        let mark_reconcile = || {
            let _ = state.record(id, BoundlessProof::NeedsReconciliation);
            uncertain()
        };
        let bytes = match cancel {
            Some(c) => {
                race_session_cancel(
                    &mut session,
                    c,
                    async { answer.whole().await.map_err(|_| uncertain()) },
                    uncertain(),
                )
                .await
            }
            None => {
                race_session(
                    &mut session,
                    async { answer.whole().await.map_err(|_| uncertain()) },
                    uncertain(),
                )
                .await
            }
        }
        .map_err(|_| mark_reconcile())?;
        let json: Value = serde_json::from_slice(&bytes).map_err(|_| mark_reconcile())?;
        let msg = &json["choices"][0]["message"];
        let has_content = msg["content"].is_string();
        let has_tools = allow_tool_calls
            && msg["tool_calls"]
                .as_array()
                .is_some_and(|calls| !calls.is_empty());
        if json.get("error").is_some_and(|v| !v.is_null())
            || json.get("model").is_some_and(|v| v != model)
            || (!has_content && !has_tools)
        {
            return Err(mark_reconcile());
        }
        state
            .record(id, BoundlessProof::Answered)
            .map_err(|_| mark_reconcile())?;
        Ok(bytes)
    }
    pub(crate) fn stream(
        mut self,
        model: &str,
        map: Option<RedactionMap>,
    ) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
        let (tx, rx) = mpsc::channel(32);
        let mut tr =
            IncrementalSseTranslator::new(ROUTE.destination_host(), Some(model.into()), map);
        tokio::spawn(async move {
            let (mut channel, mut line, mut total, mut trailer_deadline) =
                (Some(tx), Vec::new(), 0usize, None);
            let (mut answered, mut saw_refund) = (false, false);
            'read: loop {
                let chunk = tokio::select! {
                    biased;
                    _ = self.session.changed() => { channel.take(); break; },
                    _ = async { if let Some(d) = trailer_deadline { tokio::time::sleep_until(d).await; } },
                        if trailer_deadline.is_some() => break,
                    _ = async { if let Some(tx) = &channel { tx.closed().await; } },
                        if trailer_deadline.is_none() && channel.is_some() => break,
                    piece = self.answer.piece() => piece,
                };
                let Ok(Some(bytes)) = chunk else { break };
                total += bytes.len();
                if total > 8 << 20 {
                    break;
                }
                for part in bytes.split_inclusive(|b| *b == b'\n') {
                    line.extend_from_slice(part);
                    if line.last() == Some(&b'\n') {
                        if self.refund_comment(&line) {
                            saw_refund = true;
                        }
                        line.clear();
                        if saw_refund && trailer_deadline.is_some() {
                            break 'read;
                        }
                    }
                }
                if line.len() > 1 << 20 {
                    break;
                }
                let Some(tx) = &channel else { continue };
                for mut ev in tr.push_bytes(&bytes) {
                    if matches!(ev, StreamEvent::Completed { .. }) {
                        if tx.is_closed() {
                            break 'read;
                        }
                        answered = self.state.record(self.id, BoundlessProof::Answered).is_ok();
                        if !answered {
                            ev = crate::provider_stream::failure_to_stream_event(&uncertain());
                        }
                    }
                    tokio::select! {
                        biased;
                        _ = self.session.changed() => { channel.take(); break 'read; }
                        result = tx.send(ev) => if result.is_err() { break 'read; },
                    }
                }
                if tr.is_finished() {
                    channel.take();
                    if saw_refund {
                        break 'read;
                    }
                    trailer_deadline = Some(tokio::time::Instant::now() + REFUND_TRAILER_WAIT);
                }
            }
            self.refund_comment(&line);
            if !answered {
                let _ = self
                    .state
                    .record(self.id, BoundlessProof::NeedsReconciliation);
            }
            self.state.changes.send_replace(());
            if let Some(tx) = channel {
                for ev in tr.finish_eof() {
                    if tx.send(ev).await.is_err() {
                        break;
                    }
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
                self.state.changes.send_replace(());
            }
            return true;
        }
        false
    }
}
