//! Purchase execution, settlement, and 24h idempotency recovery for OpenRouter credits.

use chrono::{Duration as ChronoDuration, Utc};
use cloak_core::credentials::WalletSigningKey;
use cloak_core::openrouter_credits::{
    OPENROUTER_CREDITS_PURCHASES_URL, OPENROUTER_IDEMPOTENCY_WINDOW_SECS,
    OPENROUTER_TEMPO_CHAIN_ID, OPENROUTER_TEMPO_RPC_URL, OpenRouterAccountContinuity,
    OpenRouterCreditJournal, OpenRouterCreditQuote, OpenRouterDebitState,
    OpenRouterFulfillmentState, OpenRouterPurchasePhase, OpenRouterPurchaseRecord,
    OpenRouterRecoverOutcome, OpenRouterSubmitOutcome, OpenRouterTempoToken,
    apply_deferred_poll_to_record, apply_poll_data_to_record, apply_recovery_402_to_record,
    build_openrouter_http_client, fetch_openrouter_tempo_balances, poll_openrouter_purchase,
    recover_openrouter_possibly_sent, sign_openrouter_tempo_offer,
    submit_openrouter_tempo_purchase, sync_openrouter_spend_ledger,
    validate_openrouter_purchase_id,
};
use cloak_core::spend_guard::{
    FundingRequirement, PaymentNetworkId, SpendFundingKind, SpendLedger, SpendQuote,
    format_micro_usd,
};
use uuid::Uuid;

use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::service::{DesktopService, broadcast_workspace_update};

use super::{load_management_key_readonly, load_tempo_wallet_with_account_readonly};

impl DesktopService {
    /// Explicit startup-only OpenRouter journal + SpendLedger reconciliation.
    /// Runs only for writable, non-fixture profiles.
    pub fn reconcile_openrouter_on_startup(&self) -> Result<usize, String> {
        if self.is_fixture_mode() || self.has_external_readonly_host() {
            return Ok(0);
        }
        let count = OpenRouterCreditJournal::reconcile_startup(&self.data_dir())?;
        if count > 0 {
            self.emit_openrouter_credits_event();
        }
        Ok(count)
    }

    fn sync_openrouter_record_spend_ledger(
        &self,
        record: &OpenRouterPurchaseRecord,
    ) -> Result<bool, String> {
        if record.spend_reservation_id.is_none()
            || self.is_fixture_mode()
            || self.has_external_readonly_host()
        {
            return Ok(false);
        }
        let ledger_path = self.data_dir().join("spend-ledger.json");
        if !ledger_path.is_file() {
            return Ok(false);
        }
        let mut ledger = SpendLedger::open_live(Some(ledger_path), 200);
        sync_openrouter_spend_ledger(&mut ledger, record)
    }

    fn abort_openrouter_purchase_before_send(
        &self,
        data_dir: &std::path::Path,
        record_id: Uuid,
        prefix: &str,
        err: &str,
    ) {
        let abort_msg = format!("{prefix}: {err}");
        let reason = err.to_owned();
        if let Ok(failed_rec) =
            OpenRouterCreditJournal::update_record(data_dir, record_id, move |live| {
                if live.phase != OpenRouterPurchasePhase::Reserved || live.submitted_at.is_some() {
                    return;
                }
                live.phase = OpenRouterPurchasePhase::Failed;
                live.debit_state = OpenRouterDebitState::NotPaid;
                live.fulfillment_state = OpenRouterFulfillmentState::NotDelivered;
                live.failure_reason = Some(reason);
                live.status_message = abort_msg;
                live.updated_at = Utc::now();
            })
        {
            let _ = self.sync_openrouter_record_spend_ledger(&failed_rec);
            self.emit_openrouter_credits_event();
        }
    }

    fn escalate_openrouter_record_to_support(
        &self,
        data_dir: &std::path::Path,
        record_id: Uuid,
        message: &str,
        now: chrono::DateTime<Utc>,
    ) -> Result<OpenRouterPurchaseRecord, String> {
        let msg = message.to_owned();
        OpenRouterCreditJournal::update_record(data_dir, record_id, move |live| {
            if live.is_terminal_closed() {
                return;
            }
            if live.debit_state == OpenRouterDebitState::Unknown {
                live.debit_state = OpenRouterDebitState::Unconfirmed;
            }
            live.phase = OpenRouterPurchasePhase::NeedsSupport;
            live.next_retry_at = None;
            live.status_message = msg;
            live.updated_at = now;
        })
    }

    /// Steps 2–3 — Owner Presence confirmation + durable SpendLedger & journal reservation +
    /// one-shot Tempo MPP payment submission (`0x78` sponsored or `0x76` self-paid).
    pub fn openrouter_execute_purchase_async(
        &self,
        quote: OpenRouterCreditQuote,
        token: OpenRouterTempoToken,
        via_tor: bool,
        expected_payer: String,
    ) -> smol::channel::Receiver<Result<OpenRouterPurchaseRecord, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = self.clone();
        self.runtime_bridge().spawn(async move {
            let res = svc
                .openrouter_execute_purchase_inner(quote, token, via_tor, expected_payer)
                .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    async fn openrouter_execute_purchase_inner(
        &self,
        quote: OpenRouterCreditQuote,
        token: OpenRouterTempoToken,
        requested_via_tor: bool,
        expected_payer: String,
    ) -> Result<OpenRouterPurchaseRecord, String> {
        let rt = self.door_rt();
        if self.has_external_readonly_host() {
            return Err("OpenRouter purchases are unavailable in read-only host mode.".into());
        }
        let posture = self.openrouter_net_posture(requested_via_tor)?;
        let session = self.openrouter_session(posture.via_tor)?;
        let (generation, policy_epoch, _) = session;
        let offer = quote.validate_for_tempo_offer(token, Utc::now())?.clone();
        let maximum = offer.max_debit()?;
        let data_dir = self.data_dir();
        let original_policy = rt.door_state.config().spend_policy;
        // Compare the exact review context before owner verification, signing, and dispatch.
        let recheck = || -> Result<WalletSigningKey, String> {
            if self.has_external_readonly_host()
                || self.openrouter_net_posture(requested_via_tor)? != posture
                || rt.door_state.config().spend_policy != original_policy
            {
                return Err("Your connection or limits changed. Get a new quote.".into());
            }
            let key = load_management_key_readonly(&data_dir)?;
            let wallets = cloak_core::shared_wallet::public_snapshot(&data_dir)?;
            quote.verify_review(
                key.as_str(),
                &wallets,
                self.openrouter_session(posture.via_tor)?,
            )?;
            if !wallets
                .active_account("openrouter.credits")
                .is_some_and(|a| a.address.eq_ignore_ascii_case(&expected_payer))
            {
                return Err("Connect the reviewed Tempo payer and get a new quote.".into());
            }
            quote.validate_for_tempo_offer(token, Utc::now())?;
            Ok(key)
        };
        OpenRouterCreditJournal::check_can_start_purchase_readonly(&data_dir, recheck()?.as_str())?;
        let prompt = format!(
            "Buy {} of OpenRouter credits. Pay up to {} {} on Tempo from {expected_payer} to {} including fees.",
            format_micro_usd(offer.credit_micro_usd),
            format_micro_usd(maximum).trim_start_matches('$'),
            offer.token.symbol(),
            offer.recipient
        );
        let svc_presence = OffRuntimeServiceHandle::new(self.clone());
        let evidence = tokio::task::spawn_blocking(move || {
            svc_presence
                .get()
                .request_owner_presence(&prompt, generation)
        })
        .await
        .map_err(|_| "Verification interrupted.".to_owned())?
        .map_err(|_| "Verification cancelled. No payment was sent.".to_owned())?;

        // Revalidate lock, presence nonce, generation, policy_epoch, and quote freshness!
        {
            let mut g = self.lock_inner();
            if g.meta.locked
                || g.meta.service_generation != generation
                || g.meta.policy_epoch != policy_epoch
                || !self.presence_authorized(&g, &evidence)
                || !g.pending_presence_nonces.remove(&evidence.nonce)
            {
                return Err(
                    "Session or policy changed during verification. No payment was sent.".into(),
                );
            }
        }
        recheck()?;
        let rpc = build_openrouter_http_client(
            OPENROUTER_TEMPO_RPC_URL,
            posture.via_tor,
            posture.tor_proxy.clone(),
        )
        .await?;
        let client = build_openrouter_http_client(
            OPENROUTER_CREDITS_PURCHASES_URL,
            posture.via_tor,
            posture.tor_proxy.clone(),
        )
        .await?;
        recheck()?;
        let balances = fetch_openrouter_tempo_balances(rpc, &expected_payer, None).await;
        if let Some(reason) = balances.rpc_error {
            return Err(reason);
        }
        let funding = FundingRequirement::token(
            offer.chain_id,
            &expected_payer,
            offer.token.contract(),
            maximum,
            balances.balance_for(token),
        )?;
        let mgmt_key = recheck()?;
        let (payer_account_id, payer_addr, wallet_key) =
            load_tempo_wallet_with_account_readonly(&data_dir)?;
        if !payer_addr.eq_ignore_ascii_case(&expected_payer) {
            return Err("The Tempo payer changed. Get a new quote.".into());
        }
        let after_auth = Utc::now();
        let spend_quote = SpendQuote {
            idempotency_key: format!("openrouter-credits:{}", quote.idempotency_key),
            app_id: None,
            service: "openrouter_credits".into(),
            provider: "openrouter".into(),
            recipient: Some(offer.recipient.clone()),
            network: Some(PaymentNetworkId::Tempo),
            expected_chain_id: Some(OPENROUTER_TEMPO_CHAIN_ID),
            asset: offer.token.symbol().into(),
            max_micro_usd: maximum,
            leaves_this_device: format!(
                "Buy {} OpenRouter credits via Tempo {} ({})",
                format_micro_usd(offer.credit_micro_usd),
                offer.token.symbol(),
                if posture.via_tor {
                    "Tor"
                } else {
                    "Direct HTTPS"
                }
            ),
            funding_kind: SpendFundingKind::WalletPayment,
        };
        let mut policy = original_policy.clone();
        let snap = rt.door_state.spend_snapshot();
        // Owner explicitly Touch-ID-approved this >= $5 credit top-up; lift inference per-call /
        // daily / monthly numeric ceilings while preserving allowlists & integrity checks.
        policy.per_call_limit_micro_usd = policy.per_call_limit_micro_usd.max(maximum);
        let needed_daily = snap
            .spent_today_micro_usd
            .saturating_add(snap.reserved_micro_usd)
            .saturating_add(maximum);
        policy.daily_limit_micro_usd = policy.daily_limit_micro_usd.max(needed_daily);
        if let Some(m) = policy.monthly_limit_micro_usd.as_mut() {
            let needed_monthly = snap
                .spent_this_month_micro_usd
                .saturating_add(snap.reserved_this_month_micro_usd)
                .saturating_add(maximum);
            *m = (*m).max(needed_monthly);
        }

        let reservation_id = Uuid::new_v4();
        let mut ledger = SpendLedger::open_live(Some(data_dir.join("spend-ledger.json")), 200);
        let first_request_at = quote.quoted_at;
        let idempotency_expires_at =
            first_request_at + ChronoDuration::seconds(OPENROUTER_IDEMPOTENCY_WINDOW_SECS);

        // Persist durable journal record + opaque account identity BEFORE signing or dispatch!
        let mut record = OpenRouterPurchaseRecord {
            id: reservation_id,
            idempotency_key: quote.idempotency_key.clone(),
            body_json: quote.body_json.clone(),
            credit_amount_usd: quote.credit_amount_usd.clone(),
            credit_micro_usd: offer.credit_micro_usd,
            fee_micro_usd: offer.fee_micro_usd,
            total_micro_usd: offer.total_micro_usd,
            token: offer.token,
            chain_id: offer.chain_id,
            payer_account_id: Some(payer_account_id),
            payer: payer_addr,
            recipient: offer.recipient.clone(),
            fee_payer: offer.fee_payer,
            quote_challenge_id: Some(offer.challenge_id.clone()),
            transfer_memo: Some(cloak_core::integration_kit::encode_hex_0x(
                &offer.transfer_memo(),
            )),
            network_fee_micro_usd: offer.fee_payer.then_some(0),
            quote_expires_at: offer.expires_at.or(Some(quote.expires_at)),
            purchase_id: None,
            location: None,
            tx_hash: None,
            spend_reservation_id: Some(reservation_id),
            phase: OpenRouterPurchasePhase::Reserved,
            debit_state: OpenRouterDebitState::Unknown,
            fulfillment_state: OpenRouterFulfillmentState::Pending,
            status_message: "Preparing payment…".into(),
            failure_reason: None,
            via_tor: posture.via_tor,
            first_request_at: Some(first_request_at),
            created_at: after_auth,
            submitted_at: None,
            debit_confirmed_at: None,
            credited_at: None,
            updated_at: after_auth,
            idempotency_expires_at,
            next_retry_at: None,
            recovery_402_count: 0,
            evidence_conflict: false,
        };
        // Claim before reserving. A crash here leaves a recoverable record, never an orphan debit.
        OpenRouterCreditJournal::claim_purchase_atomic(
            &data_dir,
            record.clone(),
            mgmt_key.as_str(),
        )?;
        let signed = (|| {
            ledger.reserve_funding(reservation_id, &spend_quote, &policy, &[funding])?;
            recheck()?;
            let (signed_payer, header) =
                sign_openrouter_tempo_offer(&offer, wallet_key.as_str(), Utc::now())?;
            let header = WalletSigningKey::new(header);
            if !signed_payer.eq_ignore_ascii_case(&expected_payer) {
                return Err("Signed wallet did not match the reviewed payer.".to_owned());
            }
            Ok(header)
        })();
        drop(wallet_key);
        let auth_payment = match signed {
            Ok(header) => header,
            Err(err) => {
                self.abort_openrouter_purchase_before_send(
                    &data_dir,
                    record.id,
                    "Stopped before sending",
                    &err,
                );
                return Err(err);
            }
        };

        let send_ts = Utc::now();
        record = OpenRouterCreditJournal::update_record(&data_dir, record.id, move |live| {
            if live.phase != OpenRouterPurchasePhase::Reserved || live.submitted_at.is_some() {
                return;
            }
            live.phase = OpenRouterPurchasePhase::PossiblySent;
            live.debit_state = OpenRouterDebitState::Unconfirmed;
            live.submitted_at = Some(send_ts);
            live.next_retry_at = Some(send_ts + ChronoDuration::seconds(10));
            live.updated_at = send_ts;
            live.status_message = "Sending payment to OpenRouter…".into();
        })?;
        if record.phase != OpenRouterPurchasePhase::PossiblySent
            || record.submitted_at != Some(send_ts)
        {
            self.sync_openrouter_record_spend_ledger(&record)?;
            return Err("The purchase changed. Check Wallets before continuing.".into());
        }
        sync_openrouter_spend_ledger(&mut ledger, &record)?;
        self.emit_openrouter_credits_event();
        recheck()?;
        SpendLedger::open_readonly(Some(data_dir.join("spend-ledger.json")), 200).recheck_funding(
            reservation_id,
            &spend_quote,
            &policy,
        )?;

        // Dispatch paid POST ONCE!
        let outcome = submit_openrouter_tempo_purchase(
            &client,
            &mgmt_key,
            &record.idempotency_key,
            &record.body_json,
            auth_payment.as_str(),
        )
        .await;
        drop(auth_payment);

        let done_ts = Utc::now();
        let updated = OpenRouterCreditJournal::update_record(&data_dir, record.id, move |live| {
            if live.is_terminal_closed() || live.evidence_conflict {
                return;
            }
            match outcome {
                OpenRouterSubmitOutcome::Accepted(data) => {
                    apply_poll_data_to_record(live, &data, done_ts);
                }
                OpenRouterSubmitOutcome::DeferredPoll {
                    purchase_id,
                    location,
                    message,
                } => {
                    apply_deferred_poll_to_record(live, purchase_id, location, message, done_ts);
                }
                OpenRouterSubmitOutcome::AuthRejected(err) => {
                    // Signed Tempo payload was already dispatched; do NOT release an uncertain hold.
                    if live.debit_state == OpenRouterDebitState::Unknown {
                        live.debit_state = OpenRouterDebitState::Unconfirmed;
                    }
                    live.fulfillment_state = OpenRouterFulfillmentState::NotDelivered;
                    live.phase = OpenRouterPurchasePhase::NeedsSupport;
                    live.failure_reason = Some(err.clone());
                    live.status_message = format!(
                        "{err} A signed Tempo payment was already dispatched — do not pay again; \
                         check your Management Key and Tempo wallet, or contact OpenRouter Support."
                    );
                    live.updated_at = done_ts;
                }
                OpenRouterSubmitOutcome::Uncertain(msg) => {
                    if !live.is_debit_confirmed() && live.purchase_id.is_none() {
                        live.phase = OpenRouterPurchasePhase::PossiblySent;
                        live.debit_state = OpenRouterDebitState::Unconfirmed;
                        live.status_message = msg;
                        live.updated_at = done_ts;
                    }
                }
            }
        })?;
        let updated = self.openrouter_transfer_evidence(updated, session).await?;
        let spend_res = self.sync_openrouter_record_spend_ledger(&updated);
        self.emit_openrouter_credits_event();
        if let Err(err) = spend_res {
            return Err(format!(
                "Purchase state was saved, but spending ledger sync failed: {err}"
            ));
        }
        Ok(updated)
    }

    /// Step 4 — Polls `GET /api/v1/credits/purchases/{id}` when a `purchase_id` is known,
    /// OR executes OpenRouter's safe unpaid 24-hour recovery POST when `PossiblySent` lacks an ID.
    /// NEVER signs or pays a new `402` challenge!
    pub fn openrouter_poll_or_recover_async(
        &self,
        record_id: Uuid,
        via_tor: bool,
    ) -> smol::channel::Receiver<Result<OpenRouterPurchaseRecord, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = self.clone();
        self.runtime_bridge().spawn(async move {
            let res = svc
                .openrouter_poll_or_recover_inner(record_id, via_tor)
                .await;
            let _ = tx.send(res).await;
        });
        rx
    }

    async fn openrouter_poll_or_recover_inner(
        &self,
        record_id: Uuid,
        requested_via_tor: bool,
    ) -> Result<OpenRouterPurchaseRecord, String> {
        if self.has_external_readonly_host() {
            return Err("OpenRouter recovery is unavailable in read-only host mode.".into());
        }
        let session = self.openrouter_session(requested_via_tor)?;
        let data_dir = self.data_dir();
        let records = OpenRouterCreditJournal::list_readonly(&data_dir)?;
        let record = records
            .into_iter()
            .find(|r| r.id == record_id)
            .ok_or_else(|| "Purchase record not found.".to_owned())?;

        if record.is_terminal_closed() {
            let _ = self.sync_openrouter_record_spend_ledger(&record);
            return Ok(record);
        }
        if record.evidence_conflict {
            return Err(
                "This purchase was stopped because OpenRouter returned conflicting payment \
                 details. Do not pay again — review the saved record or contact OpenRouter \
                 Support."
                    .into(),
            );
        }
        if record.phase == OpenRouterPurchasePhase::Reserved {
            return Err("This payment is still being prepared.".into());
        }
        let via_tor = requested_via_tor || record.via_tor;
        let posture = self.openrouter_net_posture(via_tor)?;
        let dir_for_key = data_dir.clone();
        let (mgmt_key, continuity) = tokio::task::spawn_blocking(move || {
            let key = load_management_key_readonly(&dir_for_key)?;
            let continuity = OpenRouterCreditJournal::check_account_continuity(
                &dir_for_key,
                record_id,
                key.as_str(),
            )?;
            Ok::<_, String>((key, continuity))
        })
        .await
        .map_err(|_| "Could not load Management Key.".to_owned())??;

        let now = Utc::now();
        match continuity {
            OpenRouterAccountContinuity::Matched => {}
            OpenRouterAccountContinuity::Mismatch => {
                return Err(
                    "Your current OpenRouter Management Key cannot be verified as the account \
                     that started this purchase. Restore the original Management Key to check \
                     status, or contact OpenRouter Support."
                        .into(),
                );
            }
            OpenRouterAccountContinuity::MissingKey => {
                return Err(
                    "Save the original OpenRouter Management Key before checking this purchase."
                        .into(),
                );
            }
            OpenRouterAccountContinuity::UnknownLegacy => {
                let updated = self.escalate_openrouter_record_to_support(
                    &data_dir,
                    record_id,
                    "This earlier purchase has no verified OpenRouter account reference, so \
                     Cloak cannot safely check it with the current Management Key. Check your \
                     OpenRouter account and Tempo wallet or contact OpenRouter Support.",
                    now,
                )?;
                let _ = self.sync_openrouter_record_spend_ledger(&updated);
                self.emit_openrouter_credits_event();
                return Ok(updated);
            }
        }

        let record = OpenRouterCreditJournal::begin_status(&data_dir, &record)?;
        let confirm_read = || -> Result<(), String> {
            let key = load_management_key_readonly(&data_dir)?;
            if self.has_external_readonly_host()
                || self.openrouter_session(requested_via_tor)? != session
                || self.openrouter_net_posture(via_tor)? != posture
                || OpenRouterCreditJournal::check_account_continuity(
                    &data_dir,
                    record_id,
                    key.as_str(),
                )? != OpenRouterAccountContinuity::Matched
            {
                return Err("Account or connection changed. Refresh the receipt.".into());
            }
            Ok(())
        };
        let updated = if let Some(purchase_id) = record.purchase_id.clone() {
            // Known-ID-only exact poll under the verified original account.
            validate_openrouter_purchase_id(&purchase_id)?;
            let client = build_openrouter_http_client(
                OPENROUTER_CREDITS_PURCHASES_URL,
                posture.via_tor,
                posture.tor_proxy.clone(),
            )
            .await?;
            confirm_read()?;
            let data = poll_openrouter_purchase(&client, &mgmt_key, &purchase_id).await?;
            let poll_now = Utc::now();
            OpenRouterCreditJournal::update_record(&data_dir, record_id, |live| {
                if live != &record || live.is_terminal_closed() {
                    return;
                }
                apply_poll_data_to_record(live, &data, poll_now);
            })?
        } else if !record.has_valid_original_request() {
            self.escalate_openrouter_record_to_support(
                &data_dir,
                record_id,
                "Original unpaid request body or Idempotency-Key is missing or invalid, so Cloak \
                 cannot safely run unpaid recovery. Check your Tempo wallet and contact OpenRouter \
                 Support.",
                now,
            )?
        } else if !record.is_within_idempotency_window(now) {
            let msg = if record.first_request_at.is_none() {
                "Original request start time is unavailable, so Cloak cannot verify the 24-hour \
                 unpaid recovery window. Check your Tempo wallet and contact OpenRouter Support \
                 with the Idempotency-Key."
            } else {
                "24-hour unpaid idempotency recovery window from the original request has expired \
                 (or system clock is earlier than the original request). Check your Tempo wallet \
                 and contact OpenRouter Support with the Idempotency-Key."
            };
            self.escalate_openrouter_record_to_support(&data_dir, record_id, msg, now)?
        } else {
            // No-ID strictly unpaid recovery within 24h of the first request: identical body and
            // Idempotency-Key, zero payment header, zero signing.
            let client = build_openrouter_http_client(
                OPENROUTER_CREDITS_PURCHASES_URL,
                posture.via_tor,
                posture.tor_proxy.clone(),
            )
            .await?;
            confirm_read()?;
            if !record.is_within_idempotency_window(Utc::now()) {
                return Err("Recovery expired. Contact OpenRouter before paying again.".into());
            }
            match recover_openrouter_possibly_sent(
                &client,
                &mgmt_key,
                &record.idempotency_key,
                &record.body_json,
            )
            .await
            {
                OpenRouterRecoverOutcome::Recovered(data) => {
                    let rec_now = Utc::now();
                    OpenRouterCreditJournal::update_record(&data_dir, record_id, |live| {
                        if live != &record || live.is_terminal_closed() {
                            return;
                        }
                        apply_poll_data_to_record(live, &data, rec_now);
                    })?
                }
                OpenRouterRecoverOutcome::DeferredPoll {
                    purchase_id,
                    location,
                } => {
                    let rec_now = Utc::now();
                    OpenRouterCreditJournal::update_record(&data_dir, record_id, |live| {
                        if live != &record || live.is_terminal_closed() {
                            return;
                        }
                        apply_deferred_poll_to_record(
                            live,
                            purchase_id,
                            location,
                            "Recovered Purchase ID; waiting for Tempo transfer confirmation…"
                                .into(),
                            rec_now,
                        );
                    })?
                }
                OpenRouterRecoverOutcome::NotYetSeen(_msg) => {
                    let rec_now = Utc::now();
                    OpenRouterCreditJournal::update_record(&data_dir, record_id, |live| {
                        if live != &record
                            || live.is_terminal_closed()
                            || live.purchase_id.is_some()
                        {
                            return;
                        }
                        apply_recovery_402_to_record(live, rec_now);
                    })?
                }
                OpenRouterRecoverOutcome::Error(err) => {
                    return Err(err);
                }
            }
        };

        let updated = self
            .openrouter_transfer_evidence(updated, (session.0, session.1, posture.via_tor))
            .await?;
        let spend_res = self.sync_openrouter_record_spend_ledger(&updated);
        self.emit_openrouter_credits_event();
        if let Err(err) = spend_res {
            return Err(format!(
                "Purchase state was saved, but spending ledger sync failed: {err}"
            ));
        }
        Ok(updated)
    }

    async fn openrouter_transfer_evidence(
        &self,
        record: OpenRouterPurchaseRecord,
        session: (u64, u64, bool),
    ) -> Result<OpenRouterPurchaseRecord, String> {
        if record.evidence_conflict
            || record.tx_hash.is_none()
            || record.transfer_memo.is_none()
            || record.is_definitive_non_payment()
            || (record.network_fee_micro_usd.is_some() && record.is_debit_confirmed())
        {
            return Ok(record);
        }
        // Provider evidence is durable before this optional, read-only receipt fetch.
        let Ok(route) = self.openrouter_net_posture(session.2 || record.via_tor) else {
            return Ok(record);
        };
        let Ok(rpc) = build_openrouter_http_client(
            OPENROUTER_TEMPO_RPC_URL,
            route.via_tor,
            route.tor_proxy.clone(),
        )
        .await
        else {
            return Ok(record);
        };
        if self.openrouter_session(route.via_tor).ok() != Some(session)
            || self.has_external_readonly_host()
            || self.openrouter_net_posture(route.via_tor).ok().as_ref() != Some(&route)
        {
            return Ok(record);
        }
        let Some(fee) = record.observe_tempo_transfer(rpc).await else {
            return Ok(record);
        };
        OpenRouterCreditJournal::update_record(&self.data_dir(), record.id, |live| {
            if live != &record {
                return;
            }
            let now = Utc::now();
            live.updated_at = now;
            live.debit_state = OpenRouterDebitState::Confirmed;
            live.debit_confirmed_at.get_or_insert(now);
            live.network_fee_micro_usd = Some(fee);
            if live.phase != OpenRouterPurchasePhase::Credited {
                live.status_message = "Paid · waiting for credits".into();
                if live.phase != OpenRouterPurchasePhase::Processing {
                    live.phase = OpenRouterPurchasePhase::NeedsSupport;
                    live.status_message =
                        "Paid on Tempo. Contact OpenRouter about missing credits.".into();
                }
            }
        })
    }

    pub(super) fn emit_openrouter_credits_event(&self) {
        let mut g = self.lock_inner();
        broadcast_workspace_update(&mut g, None);
    }
}
