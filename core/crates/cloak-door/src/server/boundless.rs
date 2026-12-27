//! One checkout for native Chat and Connected Apps. Only the desktop can answer
//! a review. The HTTP client cannot supply a wallet, a signature or an approval.
use super::*;
use crate::cloud::CompositeUpstreamAdapter;
use crate::providers::boundless::{
    BoundlessAgentHooks, BoundlessAgentOutcome, BoundlessAgentRequest,
    normalize_boundless_x402_body,
};
use crate::sender::{SenderSidecarClient, VeniceAnswer};
use chrono::DateTime;
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage,
};
use cloak_core::boundless::{self as protocol, Approved, Envelope, Quote};
use cloak_core::spend_guard::{
    AppLimits, BoundlessProof, BoundlessReservationContext, SpendReceiptStatus, VerifiedTransfer,
};
use cloak_core::surplus::{
    BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH, SURPLUS_BASE_NETWORK,
};
use serde::Deserialize;

mod recovery;
mod response;

const ROUTE: DoorRoute = DoorRoute::BoundlessX402;
const MAX_UPFRONT: u64 = protocol::PROTOCOL_MAX_MICRO_USD;
const QUOTE_LIFETIME: Duration = Duration::from_secs(120);
const TASK_SESSION_SECS: i64 = 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundlessTaskSession {
    pub app_id: Uuid,
    pub app_name: String,
    pub model: String,
    pub payer: String,
    pub cap_micro_usd: u64,
    pub spent_micro_usd: u64,
    pub expires_at_unix: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundlessApprovalChoice {
    Cancel,
    ApproveOnce,
    ApproveTaskSession { cap_micro_usd: u64 },
}
#[derive(Clone, PartialEq, Eq)]
pub enum BoundlessReviewStep {
    SendForQuote,
    Pay {
        upfront: u64,
        estimate: Option<u64>,
        expires: u64,
        recipient: String,
    },
}
#[derive(Clone, PartialEq, Eq)]
pub struct BoundlessReview {
    pub id: Uuid,
    pub app_id: Option<Uuid>,
    pub app_name: Option<String>,
    pub model: String,
    pub messages: Vec<(String, String)>,
    pub payer: String,
    pub via_tor: bool,
    pub cap_micro_usd: u64,
    pub step: BoundlessReviewStep,
}
pub(super) struct Checkout {
    cloud: Arc<CompositeUpstreamAdapter>,
    changes: watch::Sender<()>,
    review: Mutex<
        Option<(
            Arc<BoundlessReview>,
            oneshot::Sender<BoundlessApprovalChoice>,
        )>,
    >,
    task_sessions: Mutex<Vec<BoundlessTaskSession>>,
    session: watch::Sender<()>,
    busy: tokio::sync::Mutex<()>,
    reconciling: tokio::sync::Mutex<()>,
}
pub(super) struct Reviewed {
    approval: Approved,
    session: watch::Receiver<()>,
    from_block: u64,
    sender: Arc<SenderSidecarClient>,
    cfg: CloakConfig,
    caller: Option<(Uuid, ConnectedAppPolicy)>,
    identity: String,
    task_session_app: Option<Uuid>,
}
impl Reviewed {
    pub(super) fn amount(&self) -> u64 {
        self.approval.approval.amount_micro_usd
    }
}

fn stopped(message: impl Into<String>) -> DoorFailure {
    DoorFailure::payment_required("boundless_review", message)
}
fn review_cancelled() -> DoorFailure {
    stopped("Review cancelled. No payment sent.")
}
fn chat_url() -> String {
    format!("{BOUNDLESS_X402_API_ORIGIN}{BOUNDLESS_X402_CHAT_PATH}")
}
fn via_tor(cfg: &CloakConfig) -> bool {
    cfg.firewall_snapshot.token_tor
        || cfg.effective_security_profile() == cloak_core::SecurityProfile::AnonCloud
}
fn check_route(cfg: &CloakConfig) -> Result<(), DoorFailure> {
    if cfg.offline_session_enforced {
        return Err(stopped("Cloak is offline."));
    }
    if let Some(reason) = cfg.effective_security_profile().route_refusal(ROUTE) {
        return Err(DoorFailure::security_profile_blocked(reason));
    }
    Ok(())
}
async fn race_session<T>(
    session: &mut watch::Receiver<()>,
    fut: impl Future<Output = Result<T, DoorFailure>>,
    on_cancel: DoorFailure,
) -> Result<T, DoorFailure> {
    tokio::select! { biased; _ = session.changed() => Err(on_cancel), result = fut => result }
}

async fn race_session_cancel<T>(
    session: &mut watch::Receiver<()>,
    cancel: &mut watch::Receiver<bool>,
    fut: impl Future<Output = Result<T, DoorFailure>>,
    on_cancel: DoorFailure,
) -> Result<T, DoorFailure> {
    if *cancel.borrow() {
        return Err(on_cancel);
    }
    tokio::select! {
        biased;
        _ = session.changed() => Err(on_cancel),
        _ = cancel.wait_for(|&c| c) => Err(on_cancel),
        result = fut => result,
    }
}

impl Checkout {
    async fn confirm(
        &self,
        view: BoundlessReview,
        wait: Duration,
        session: &mut watch::Receiver<()>,
    ) -> Result<BoundlessApprovalChoice, DoorFailure> {
        struct Pending<'a>(&'a Checkout, Uuid);
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                if let Ok(mut slot) = self.0.review.lock() {
                    slot.take_if(|(r, _)| r.id == self.1);
                }
                self.0.changes.send_replace(());
            }
        }
        let (id, (tx, rx)) = (view.id, oneshot::channel());
        {
            let mut cur = self
                .review
                .lock()
                .map_err(|_| DoorFailure::boundless_unavailable())?;
            if cur.as_ref().is_some_and(|(_, a)| !a.is_closed()) {
                return Err(stopped("Finish the current Boundless review first."));
            }
            *cur = Some((Arc::new(view), tx));
        }
        let _pending = Pending(self, id);
        self.changes.send_replace(());
        let answer = tokio::select! {
            biased;
            _ = session.changed() => return Err(review_cancelled()),
            answer = tokio::time::timeout(wait, rx) => answer,
        };
        match answer {
            Ok(Ok(BoundlessApprovalChoice::Cancel)) | Ok(Err(_)) => {
                Err(stopped("Request cancelled. No payment sent."))
            }
            Ok(Ok(choice)) => Ok(choice),
            Err(_) => Err(stopped("Review expired. No payment sent.")),
        }
    }
}

impl DoorState {
    pub fn with_boundless(mut self, cloud: Arc<CompositeUpstreamAdapter>) -> Self {
        self.boundless = Some(Arc::new(Checkout {
            cloud,
            changes: self.changes.clone(),
            review: Mutex::new(None),
            task_sessions: Mutex::new(Vec::new()),
            session: watch::channel(()).0,
            busy: tokio::sync::Mutex::new(()),
            reconciling: tokio::sync::Mutex::new(()),
        }));
        self
    }
    fn checkout(&self) -> Result<&Checkout, DoorFailure> {
        self.boundless
            .as_deref()
            .ok_or_else(DoorFailure::boundless_unavailable)
    }
    pub fn boundless_review(&self) -> Option<Arc<BoundlessReview>> {
        self.boundless
            .as_ref()?
            .review
            .lock()
            .ok()?
            .as_ref()
            .filter(|(_, r)| !r.is_closed())
            .map(|(v, _)| Arc::clone(v))
    }
    pub fn answer_boundless_review(&self, id: Uuid, approved: bool) -> bool {
        let choice = if approved {
            BoundlessApprovalChoice::ApproveOnce
        } else {
            BoundlessApprovalChoice::Cancel
        };
        self.answer_boundless_review_choice(id, choice)
    }
    pub fn answer_boundless_review_choice(
        &self,
        id: Uuid,
        choice: BoundlessApprovalChoice,
    ) -> bool {
        let Ok(mut slot) = self
            .checkout()
            .ok()
            .and_then(|c| c.review.lock().ok())
            .ok_or(())
        else {
            return false;
        };
        slot.take_if(|(r, _)| r.id == id)
            .is_some_and(|(_, a)| a.send(choice).is_ok())
    }
    pub fn boundless_task_sessions(&self) -> Vec<BoundlessTaskSession> {
        let Some(mut list) = self
            .boundless
            .as_ref()
            .and_then(|c| c.task_sessions.lock().ok())
        else {
            return Vec::new();
        };
        let now = Utc::now().timestamp();
        list.retain(|s| s.expires_at_unix > now && s.spent_micro_usd < s.cap_micro_usd);
        list.clone()
    }
    pub fn revoke_boundless_task_session(&self, app_id: Uuid) {
        if let Some(c) = &self.boundless
            && let Ok(mut list) = c.task_sessions.lock()
        {
            list.retain(|s| s.app_id != app_id);
            self.changes.send_replace(());
        }
    }
    pub fn cancel_boundless_review(&self) {
        if let Some(c) = &self.boundless {
            c.session.send_replace(());
            if let Ok(mut slot) = c.review.lock() {
                slot.take();
            }
            if let Ok(mut list) = c.task_sessions.lock() {
                list.clear();
            }
            self.changes.send_replace(());
        }
    }
    pub async fn boundless_models(&self) -> Result<Vec<u8>, DoorFailure> {
        self.boundless_models_for(ROUTE).await
    }

    pub async fn boundless_models_for(&self, route: DoorRoute) -> Result<Vec<u8>, DoorFailure> {
        let cfg = self.config();
        check_route(&cfg)?;
        match route {
            DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey | DoorRoute::Tempo => {
                self.models(route).await
            }
            _ => Err(stopped("Choose a Boundless payment method.")),
        }
    }
    fn current(
        &self,
        cfg: &CloakConfig,
        caller: &Option<(Uuid, ConnectedAppPolicy)>,
        payer: &str,
    ) -> Result<(), DoorFailure> {
        check_route(cfg)?;
        if let Some((id, policy)) = caller {
            if let Some(err) = self.refusal_before_send(*id, ROUTE) {
                return Err(err);
            }
            if self.app_policy(*id).as_ref() != Some(policy) {
                return Err(stopped("App permissions changed."));
            }
        }
        if &self.config() != cfg || self.checkout()?.cloud.boundless_payer()? != payer {
            return Err(stopped("Wallet or settings changed. Review again."));
        }
        Ok(())
    }
    pub(super) async fn review_boundless(
        &self,
        raw: &[u8],
        model: &str,
        attempt: String,
        app: Option<&AdmittedApp>,
        price: Option<Pricing>,
        cap: Option<u64>,
    ) -> Result<Reviewed, DoorFailure> {
        let checkout = self.checkout()?;
        let mut session = checkout.session.subscribe();
        let _busy = checkout
            .busy
            .try_lock()
            .map_err(|_| stopped("Another Boundless request is in review."))?;
        let cfg = self.config();
        check_route(&cfg)?;
        let caller = app
            .map(|a| {
                let p = self
                    .app_policy(a.id)
                    .ok_or_else(DoorFailure::boundless_unavailable)?;
                if a.agent
                    || p.local_only
                    || p.route.unwrap_or(cfg.default_route) != ROUTE
                    || p.model_override
                        .as_deref()
                        .is_some_and(|m| !m.is_empty() && m != model)
                {
                    return Err(stopped("Choose the permitted Boundless model."));
                }
                Ok((a.id, p))
            })
            .transpose()?;
        let wallet = checkout.cloud.boundless_payer()?;
        self.current(&cfg, &caller, &wallet)?;
        if self
            .all_spend_receipts()
            .iter()
            .any(|r| r.blocks_boundless_for(&wallet))
        {
            return Err(stopped("Checking your last Boundless payment."));
        }
        let (via_tor, cap) = (via_tor(&cfg), cap.unwrap_or(MAX_UPFRONT).min(MAX_UPFRONT));
        let env = Envelope {
            attempt_id: attempt,
            caller: app.map_or_else(|| "chat".to_owned(), |a| a.id.to_string()),
            model: model.into(),
            payer: wallet.clone(),
            network: SURPLUS_BASE_NETWORK.into(),
            transport: if via_tor { "tor" } else { "direct" }.into(),
            policy_revision: cloak_core::jcs::sha256_prefixed_jcs(&(&cfg.spend_policy, &caller))
                .map_err(|_| DoorFailure::invalid("Invalid spending settings."))?,
            cap_micro_usd: cap,
            agent: app.is_some_and(|a| a.agent),
        };
        let body = std::str::from_utf8(raw)
            .map_err(|_| DoorFailure::invalid("Expected a text request."))?;
        let request = env.prepare(body.to_owned()).map_err(DoorFailure::invalid)?;
        let json: Value =
            serde_json::from_slice(raw).map_err(|_| DoorFailure::invalid("Invalid request."))?;
        let messages: Vec<_> = json["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| {
                (
                    m["role"].as_str().unwrap_or_default().to_owned(),
                    m["content"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let bytes: usize = messages.iter().map(|(_, t)| t.len()).sum();
        let output = json["max_tokens"]
            .as_u64()
            .or_else(|| json["max_completion_tokens"].as_u64())
            .unwrap_or_default();
        let mut review = BoundlessReview {
            id: Uuid::new_v4(),
            app_id: app.map(|a| a.id),
            app_name: app.map(|a| a.name.clone()),
            model: model.into(),
            messages,
            payer: wallet.clone(),
            via_tor,
            cap_micro_usd: cap,
            step: BoundlessReviewStep::SendForQuote,
        };
        let now = Utc::now().timestamp();
        let active_session = app.and_then(|a| {
            checkout
                .task_sessions
                .lock()
                .ok()?
                .iter()
                .find(|s| {
                    s.app_id == a.id
                        && s.model == model
                        && s.payer.eq_ignore_ascii_case(&wallet)
                        && s.expires_at_unix > now
                        && s.spent_micro_usd < s.cap_micro_usd
                })
                .cloned()
        });
        if active_session.is_none() {
            checkout
                .confirm(review.clone(), QUOTE_LIFETIME, &mut session)
                .await?;
        }
        let sender = checkout.cloud.provider_sender(via_tor).await?;
        self.current(&cfg, &caller, &wallet)?;
        let identity = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let (status, headers, response) = race_session(
            &mut session,
            async {
                sender
                    .provider_whole(
                        "boundless_x402",
                        &identity,
                        "POST",
                        &chat_url(),
                        request_headers(None),
                        Some(raw),
                    )
                    .await
                    .map_err(|_| stopped("Couldn’t get a quote. No payment sent."))
            },
            review_cancelled(),
        )
        .await?;
        if status != 402 {
            let mut err = stopped(format!(
                "Boundless returned HTTP {status}. No payment sent."
            ));
            err.retry_after = headers.get("retry-after").and_then(|v| v.parse().ok());
            return Err(err);
        }
        let mut quote = Quote {
            envelope: env,
            body: request.body,
            request_hash: request.request_hash,
            required: headers
                .get("payment-required")
                .cloned()
                .ok_or_else(DoorFailure::invalid_upstream)?,
            challenge_body: String::from_utf8(response)
                .map_err(|_| DoorFailure::invalid_upstream())?,
            reservation_id: Uuid::new_v4().to_string(),
            reserved_micro_usd: cap,
        };
        let amount = quote.review().map_err(stopped)?.amount_micro_usd;
        quote.reserved_micro_usd = amount;
        let approval = quote.review().map_err(stopped)?;
        #[derive(Deserialize)]
        struct Funds {
            block: u64,
            balance: u64,
        }
        self.current(&cfg, &caller, &wallet)?;
        let bal = sender.boundless_read(json!({"kind": "balance", "payer": wallet}));
        let funds: Funds = race_session(&mut session, bal, review_cancelled()).await?;
        if funds.balance < amount {
            return Err(stopped("Insufficient USDC on Base."));
        }
        self.current(&cfg, &caller, &wallet)?;
        let covered = active_session
            .as_ref()
            .is_some_and(|s| s.spent_micro_usd.saturating_add(amount) <= s.cap_micro_usd);
        let mut task_session_app = covered.then(|| app.map(|a| a.id)).flatten();
        if !covered {
            review.id = Uuid::new_v4();
            review.step = BoundlessReviewStep::Pay {
                upfront: amount,
                estimate: price.and_then(|p| p.boundless_estimate(bytes, output, amount)),
                expires: approval.valid_before,
                recipient: approval.pay_to.clone(),
            };
            let rem = approval
                .valid_before
                .saturating_sub(Utc::now().timestamp() as u64);
            let choice = checkout
                .confirm(review, Duration::from_secs(rem), &mut session)
                .await?;
            if let (BoundlessApprovalChoice::ApproveTaskSession { cap_micro_usd }, Some(admitted)) =
                (choice, app)
                && cap_micro_usd >= amount
                && cap_micro_usd <= MAX_UPFRONT
            {
                if let Ok(mut list) = checkout.task_sessions.lock() {
                    list.retain(|s| s.app_id != admitted.id);
                    list.push(BoundlessTaskSession {
                        app_id: admitted.id,
                        app_name: admitted.name.clone(),
                        model: model.into(),
                        payer: wallet.clone(),
                        cap_micro_usd,
                        spent_micro_usd: 0,
                        expires_at_unix: Utc::now().timestamp().saturating_add(TASK_SESSION_SECS),
                    });
                    task_session_app = Some(admitted.id);
                }
                self.changes.send_replace(());
            }
        }
        Ok(Reviewed {
            session,
            approval: Approved { quote, approval },
            from_block: funds.block,
            sender,
            cfg,
            caller,
            identity,
            task_session_app,
        })
    }
    pub(super) async fn submit_boundless(
        &self,
        payment: Reviewed,
    ) -> Result<response::PaidResponse, DoorFailure> {
        let Reviewed {
            mut session,
            approval,
            sender,
            from_block,
            cfg,
            caller,
            identity,
            task_session_app,
        } = payment;
        let (raw, model, payer, cap_micro_usd, amount) = (
            approval.quote.body.clone(),
            approval.quote.envelope.model.clone(),
            approval.quote.envelope.payer.clone(),
            approval.quote.envelope.cap_micro_usd,
            approval.approval.amount_micro_usd,
        );
        let checkout = self.checkout()?;
        let busy = checkout
            .busy
            .try_lock()
            .map_err(|_| stopped("Another Boundless request is in progress."))?;
        self.current(&cfg, &caller, &payer)?;
        let app = caller.as_ref().map(|(id, _)| *id);
        let caps = caller
            .as_ref()
            .map(|(_, p)| AppLimits {
                daily: p.daily_limit_micro_usd,
                monthly: p.monthly_limit_micro_usd,
                per_call: p.per_request_limit_micro_usd,
            })
            .unwrap_or_default();
        let id = self
            .try_lock_inner()?
            .spend_ledger
            .reserve_boundless(&approval, app, caps, &cfg.spend_policy, from_block)
            .map_err(stopped)?;
        self.changes.send_replace(());
        let check_task_session = |commit: bool| -> Result<(), DoorFailure> {
            let Some(app_id) = task_session_app else {
                return Ok(());
            };
            let mut list = checkout
                .task_sessions
                .lock()
                .map_err(|_| DoorFailure::boundless_unavailable())?;
            let now = Utc::now().timestamp();
            let Some(s) = list.iter_mut().find(|s| {
                s.app_id == app_id
                    && s.model == model
                    && s.payer.eq_ignore_ascii_case(&payer)
                    && s.expires_at_unix > now
                    && s.spent_micro_usd.saturating_add(amount) <= s.cap_micro_usd
            }) else {
                return Err(stopped(
                    "Boundless task session expired, was revoked, or exceeded its cap. Review again.",
                ));
            };
            if commit {
                s.spent_micro_usd = s.spent_micro_usd.saturating_add(amount);
            }
            Ok(())
        };
        let sign = || {
            if session.has_changed().unwrap_or(true) {
                return Err(review_cancelled());
            }
            self.current(&cfg, &caller, &payer)?;
            check_task_session(false)?;
            // Durably mark PossiblySent BEFORE creating signed payment bytes.
            self.record(id, BoundlessProof::MarkPossiblySent)?;
            checkout.cloud.sign_boundless(approval)
        };
        let signature = match sign() {
            Ok(sig) => sig,
            Err(error) => {
                self.record(id, BoundlessProof::NotSigned)?;
                return Err(error);
            }
        };
        let _ = check_task_session(true);
        drop(busy);
        let response = match race_session(
            &mut session,
            async {
                sender
                    .provider_stream(
                        "boundless_x402",
                        &identity,
                        "POST",
                        &chat_url(),
                        request_headers(Some(&signature)),
                        Some(raw.as_bytes()),
                    )
                    .await
                    .map_err(|_| response::uncertain())
            },
            response::uncertain(),
        )
        .await
        {
            Ok(resp) => resp,
            Err(err) => {
                if let Err(rec_err) = self.record(id, BoundlessProof::NeedsReconciliation) {
                    return Err(err.with_detail(rec_err.message));
                }
                return Err(err);
            }
        };
        match response::PaidResponse::new(
            self.clone(),
            sender,
            id,
            cap_micro_usd,
            response,
            session,
        ) {
            Ok(paid) => Ok(paid),
            Err(err) => {
                if let Err(rec_err) = self.record(id, BoundlessProof::NeedsReconciliation) {
                    return Err(err.with_detail(rec_err.message));
                }
                Err(err)
            }
        }
    }

    pub fn restore_mac_boundless(&self, journal: &[u8]) -> Result<usize, String> {
        let mut g = self.lock_inner();
        let tor = via_tor(&g.config);
        let count = g.spend_ledger.restore_mac_boundless(journal, tor)?;
        drop(g);
        if count > 0 {
            self.changes.send_replace(());
        }
        Ok(count)
    }

    /// Explicit startup-only reconciliation for `SpendLedger` (never runs on reads).
    pub fn reconcile_boundless_startup(&self) -> Result<usize, DoorFailure> {
        let count = self
            .try_lock_inner()?
            .spend_ledger
            .reconcile_startup()
            .map_err(stopped)?;
        if count > 0 {
            self.changes.send_replace(());
        }
        Ok(count)
    }

    /// Executes one Nanocode agent turn on Boundless Base x402 through CloakDoor's single
    /// durable `SpendLedger` + `BoundlessProof` + `ApprovalBindingV3` lifecycle.
    pub async fn boundless_agent_complete(
        &self,
        req: BoundlessAgentRequest,
        mut cancel: watch::Receiver<bool>,
        hooks: &dyn BoundlessAgentHooks,
    ) -> Result<BoundlessAgentOutcome, DoorFailure> {
        let checkout = self.checkout()?;
        let mut session = checkout.session.subscribe();
        let _busy = checkout
            .busy
            .try_lock()
            .map_err(|_| stopped("Another Boundless request is in progress."))?;
        if *cancel.borrow() {
            return Err(DoorFailure::cancelled(
                "Nanocode Boundless run was stopped.",
            ));
        }
        let cfg = self.config();
        check_route(&cfg)?;
        let expected_via_tor = req.transport == "tor";
        if via_tor(&cfg) != expected_via_tor {
            return Err(stopped(
                "Tor transport setting changed since the Boundless session began. Review again.",
            ));
        }
        let wallet = checkout.cloud.boundless_payer()?;
        if !wallet.eq_ignore_ascii_case(&req.expected_payer) {
            return Err(stopped("Boundless wallet changed. Start a new session."));
        }
        self.current(&cfg, &None, &wallet)?;

        let has_blocking = || {
            self.all_spend_receipts()
                .iter()
                .any(|r| r.blocks_boundless_for(&wallet))
        };
        if has_blocking() {
            let can_quick_check = self.all_spend_receipts().iter().any(|r| {
                r.status == SpendReceiptStatus::Ambiguous
                    && r.boundless.as_ref().is_some_and(|p| {
                        p.payer.eq_ignore_ascii_case(&wallet)
                            && p.answered
                            && p.debit.is_none()
                            && p.reported_debit.is_some()
                    })
            });
            if can_quick_check {
                self.reconcile_boundless().await?;
            }
            if has_blocking() {
                return Err(stopped(
                    "Checking your previous Boundless payment. See Boundless activity.",
                ));
            }
        }

        hooks
            .revalidate_before_quote()
            .map_err(|msg| DoorFailure::payment_required("boundless_pass_revoked", msg))?;

        let cap = req.cap_micro_usd.min(MAX_UPFRONT);
        // Fit an unspecified worker output length before requesting a quote. The
        // exact upfront quote is still checked against the approved ceiling.
        let pricing = self
            .cached_models(DoorRoute::BoundlessX402)
            .and_then(|list| Pricing::for_request(&list, &req.model, None));
        let (body, _) = hold::plan(req.raw_body, pricing, Some(cap));
        let body_json = normalize_boundless_x402_body(&body, &req.model, false, 4096, true)?;
        let env = Envelope {
            attempt_id: req.attempt_id,
            caller: "nanocode".into(),
            model: req.model.clone(),
            payer: wallet.clone(),
            network: SURPLUS_BASE_NETWORK.into(),
            transport: req.transport.clone(),
            policy_revision: format!("policy:epoch-{}", req.policy_epoch),
            cap_micro_usd: cap,
            agent: true,
        };
        let prepared = env.prepare(body_json).map_err(DoorFailure::invalid)?;
        let sender = checkout.cloud.provider_sender(expected_via_tor).await?;
        self.current(&cfg, &None, &wallet)?;
        let identity = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let (status, headers, response) = race_session_cancel(
            &mut session,
            &mut cancel,
            async {
                sender
                    .provider_whole(
                        "boundless_x402",
                        &identity,
                        "POST",
                        &chat_url(),
                        request_headers(None),
                        Some(prepared.body.as_bytes()),
                    )
                    .await
                    .map_err(|_| stopped("Couldn’t get a quote. No payment sent."))
            },
            review_cancelled(),
        )
        .await?;
        if status != 402 {
            let mut err = stopped(format!(
                "Boundless returned HTTP {status}. No payment sent."
            ));
            err.retry_after = headers.get("retry-after").and_then(|v| v.parse().ok());
            return Err(err);
        }
        let reservation_uuid = Uuid::new_v4();
        let mut quote = Quote {
            envelope: env,
            body: prepared.body,
            request_hash: prepared.request_hash.clone(),
            required: headers
                .get("payment-required")
                .or_else(|| headers.get("x-payment-required"))
                .cloned()
                .ok_or_else(DoorFailure::invalid_upstream)?,
            challenge_body: String::from_utf8(response)
                .map_err(|_| DoorFailure::invalid_upstream())?,
            reservation_id: reservation_uuid.to_string(),
            reserved_micro_usd: cap,
        };
        let amount = quote.review().map_err(stopped)?.amount_micro_usd;
        quote.reserved_micro_usd = amount;
        let approval = quote.review().map_err(stopped)?;

        #[derive(Deserialize)]
        struct Funds {
            block: u64,
            balance: u64,
        }
        self.current(&cfg, &None, &wallet)?;
        let funds: Funds = race_session_cancel(
            &mut session,
            &mut cancel,
            sender.boundless_read(json!({"kind": "balance", "payer": wallet})),
            review_cancelled(),
        )
        .await?;
        if funds.balance < amount {
            return Err(stopped("Insufficient USDC on Base. No payment sent."));
        }

        let expires_at = DateTime::from_timestamp(approval.valid_before as i64, 0)
            .ok_or_else(|| stopped("Invalid payment quote expiry. No payment sent."))?;
        let binding = ApprovalBindingV3 {
            schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
            approval_id: reservation_uuid,
            operation_kind: "boundless.base_x402.agent_turn".into(),
            stage: ApprovalStage::ClaimOrFund,
            destination: format!("{}|payTo={}", chat_url(), approval.pay_to),
            artifact_or_args_sha256: quote.request_hash.clone(),
            max_cost_micro_usd: amount,
            currency: "USDC".into(),
            expires_at_rfc3339: expires_at.to_rfc3339(),
            policy_epoch: req.policy_epoch,
            posture_hash: req.posture_hash,
            challenge_nonce: approval.nonce.clone(),
            approving_principal_id: req.approving_principal_id,
            approving_device_id: req.approving_device_id,
        };

        hooks
            .revalidate_before_reserve(&binding, amount)
            .map_err(|msg| DoorFailure::payment_required("boundless_budget_exceeded", msg))?;

        let raw = quote.body.clone();
        let request_hash = quote.request_hash.clone();
        let approved = Approved { quote, approval };
        let ctx = BoundlessReservationContext {
            caller_override: Some("nanocode".into()),
            task_id: Some(req.task_id),
            policy_epoch: Some(req.policy_epoch),
            approval_binding: Some(binding.clone()),
        };
        let id = self
            .try_lock_inner()?
            .spend_ledger
            .reserve_boundless_with_context(
                &approved,
                None,
                AppLimits::default(),
                &cfg.spend_policy,
                funds.block,
                ctx,
            )
            .map_err(stopped)?;
        self.changes.send_replace(());

        if let Err(err_msg) = hooks.on_reserved(id, &binding, &request_hash, amount) {
            self.record(id, BoundlessProof::NotSigned)?;
            return Err(DoorFailure::unavailable(
                "boundless_ledger_persist_failed",
                err_msg,
            ));
        }

        let cancel_before_sign = |reason: String| -> Result<(), DoorFailure> {
            self.record(id, BoundlessProof::NotSigned)?;
            hooks
                .on_cancelled(id, &reason)
                .map_err(|e| DoorFailure::unavailable("boundless_ledger_persist_failed", e))
        };

        if *cancel.borrow() || session.has_changed().unwrap_or(true) {
            cancel_before_sign("Stopped before signing.".into())?;
            return Err(DoorFailure::cancelled(
                "Nanocode Boundless run was stopped.",
            ));
        }
        if let Err(err) = self.current(&cfg, &None, &wallet) {
            cancel_before_sign(err.message.clone())?;
            return Err(err);
        }
        if let Err(msg) = hooks.revalidate_before_sign(&binding, amount) {
            cancel_before_sign(msg.clone())?;
            return Err(DoorFailure::payment_required("boundless_pass_revoked", msg));
        }

        // Durably mark PossiblySent in BOTH SpendLedger and HostLedger BEFORE signing.
        if let Err(err) = self.record(id, BoundlessProof::MarkPossiblySent) {
            if let Err(cancel_err) = cancel_before_sign(err.message.clone()) {
                return Err(err.with_detail(cancel_err.message));
            }
            return Err(err);
        }
        if let Err(msg) = hooks.on_possibly_sent(id) {
            if let Err(cancel_err) = cancel_before_sign(msg.clone()) {
                return Err(
                    DoorFailure::unavailable("boundless_ledger_persist_failed", msg)
                        .with_detail(cancel_err.message),
                );
            }
            return Err(DoorFailure::unavailable(
                "boundless_ledger_persist_failed",
                msg,
            ));
        }

        let signature = match checkout.cloud.sign_boundless(approved) {
            Ok(sig) => sig,
            Err(err) => {
                cancel_before_sign(err.message.clone())?;
                return Err(err);
            }
        };

        let mark_reconcile = |err: DoorFailure, reason: &str| -> DoorFailure {
            let mut details = Vec::new();
            if let Err(rec_err) = self.record(id, BoundlessProof::NeedsReconciliation) {
                details.push(format!("spend ledger: {}", rec_err.message));
            }
            if let Err(hook_err) = hooks.on_needs_reconciliation(id, reason) {
                details.push(format!("host ledger: {hook_err}"));
            }
            self.changes.send_replace(());
            if details.is_empty() {
                err
            } else {
                err.with_detail(details.join("; "))
            }
        };

        let response = match race_session_cancel(
            &mut session,
            &mut cancel,
            async {
                sender
                    .provider_stream(
                        "boundless_x402",
                        &identity,
                        "POST",
                        &chat_url(),
                        request_headers(Some(&signature)),
                        Some(raw.as_bytes()),
                    )
                    .await
                    .map_err(|_| response::uncertain())
            },
            response::uncertain(),
        )
        .await
        {
            Ok(resp) => resp,
            Err(err) => {
                return Err(mark_reconcile(
                    err,
                    "Payment was submitted or interrupted before confirmation.",
                ));
            }
        };

        let paid = match response::PaidResponse::new(
            self.clone(),
            Arc::clone(&sender),
            id,
            cap,
            response,
            session,
        ) {
            Ok(p) => p,
            Err(err) => {
                return Err(mark_reconcile(
                    err,
                    "Boundless returned a non-200 or unreadable payment response.",
                ));
            }
        };
        let reported_debit_tx = paid.reported_debit().map(str::to_owned);
        let body = match paid
            .whole_for_mode_cancellable(&req.model, true, Some(&mut cancel))
            .await
        {
            Ok(b) => b,
            Err(err) => {
                return Err(mark_reconcile(
                    err,
                    "Boundless reply ended before a valid completion arrived.",
                ));
            }
        };

        hooks
            .on_answered(id, reported_debit_tx.as_deref())
            .map_err(|e| DoorFailure::unavailable("boundless_ledger_persist_failed", e))?;

        // One immediate read-only on-chain probe; never invents settlement if unfinalized.
        if self.check_payment_by_id(&sender, id).await.is_err() {
            // Background reconciler retries read-only verification on schedule.
        }
        let observed = self
            .all_spend_receipts()
            .into_iter()
            .find(|r| r.id == id)
            .and_then(|r| r.boundless)
            .and_then(|p| p.debit);
        let debit_finalized = observed.as_ref().is_some_and(|d| d.finalized);
        let verified_debit_tx = observed.map(|d| d.transaction);
        if debit_finalized && let Some(ref tx_hash) = verified_debit_tx {
            hooks
                .on_verified_debit(id, tx_hash, amount)
                .map_err(|e| DoorFailure::unavailable("boundless_ledger_persist_failed", e))?;
        }
        self.changes.send_replace(());

        Ok(BoundlessAgentOutcome {
            reservation_id: id,
            request_hash,
            gross_micro_usd: amount,
            body,
            reported_debit_tx,
            verified_debit_tx,
            debit_finalized,
        })
    }
    pub async fn boundless_chat(
        &self,
        body: &[u8],
        model: &str,
        attempt: String,
        map: RedactionMap,
    ) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
        let list = self.boundless_models().await?;
        if !ordered_ids(&list).is_some_and(|ids| ids.iter().any(|entry| entry == model)) {
            return Err(stopped("Choose an available Boundless model."));
        }
        let policy = self.config().spend_policy;
        let cap = policy.enabled.then_some(policy.per_call_limit_micro_usd);
        let pay = self
            .review_boundless(
                body,
                model,
                attempt,
                None,
                Pricing::in_list(&list, model),
                cap,
            )
            .await?;
        self.submit_boundless(pay).await?.stream(model, Some(map))
    }
    fn record(&self, id: Uuid, event: BoundlessProof) -> Result<(), DoorFailure> {
        self.try_lock_inner()?
            .spend_ledger
            .record_boundless(id, event)
            .map_err(stopped)?;
        self.changes.send_replace(());
        Ok(())
    }
}

fn request_headers(signature: Option<&str>) -> std::collections::BTreeMap<String, String> {
    let mut headers = cloak_core::build_boundless_x402_headers(signature);
    headers.insert(
        "accept".into(),
        "text/event-stream, application/json".into(),
    );
    headers
}
