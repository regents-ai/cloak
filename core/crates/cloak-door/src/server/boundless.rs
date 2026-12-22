//! One checkout for native Chat and Connected Apps. Only the desktop can answer
//! a review. The HTTP client cannot supply a wallet, a signature or an approval.
use super::*;
use crate::cloud::CompositeUpstreamAdapter;
use crate::sender::{SenderSidecarClient, VeniceAnswer};
use cloak_core::boundless::{self as protocol, Approved, Envelope, Quote};
use cloak_core::spend_guard::{AppLimits, BoundlessProof, SpendReceiptStatus, VerifiedTransfer};
use cloak_core::surplus::{BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH, SURPLUS_BASE_NETWORK};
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
pub enum BoundlessApprovalChoice { Cancel, ApproveOnce, ApproveTaskSession { cap_micro_usd: u64 } }
#[derive(Clone, PartialEq, Eq)]
pub enum BoundlessReviewStep {
    SendForQuote,
    Pay { upfront: u64, estimate: Option<u64>, expires: u64, recipient: String },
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
    cloud: Arc<CompositeUpstreamAdapter>, changes: watch::Sender<()>,
    review: Mutex<Option<(Arc<BoundlessReview>, oneshot::Sender<BoundlessApprovalChoice>)>>,
    task_sessions: Mutex<Vec<BoundlessTaskSession>>, session: watch::Sender<()>,
    busy: tokio::sync::Mutex<()>, reconciling: tokio::sync::Mutex<()>,
}
pub(super) struct Reviewed {
    approval: Approved, session: watch::Receiver<()>, from_block: u64, sender: Arc<SenderSidecarClient>,
    cfg: CloakConfig, caller: Option<(Uuid, ConnectedAppPolicy)>, identity: String, task_session_app: Option<Uuid>,
}
impl Reviewed { pub(super) fn amount(&self) -> u64 { self.approval.approval.amount_micro_usd } }

fn stopped(message: impl Into<String>) -> DoorFailure { DoorFailure::payment_required("boundless_review", message) }
fn review_cancelled() -> DoorFailure { stopped("Review cancelled. No payment sent.") }
fn chat_url() -> String { format!("{BOUNDLESS_X402_API_ORIGIN}{BOUNDLESS_X402_CHAT_PATH}") }
fn via_tor(cfg: &CloakConfig) -> bool {
    cfg.firewall_snapshot.token_tor || cfg.effective_security_profile() == cloak_core::SecurityProfile::AnonCloud
}
fn check_route(cfg: &CloakConfig) -> Result<(), DoorFailure> {
    if cfg.offline_session_enforced { return Err(stopped("Cloak is offline.")); }
    if let Some(reason) = cfg.effective_security_profile().route_refusal(ROUTE) {
        return Err(DoorFailure::security_profile_blocked(reason));
    }
    Ok(())
}
async fn race_session<T>(
    session: &mut watch::Receiver<()>, fut: impl Future<Output = Result<T, DoorFailure>>, on_cancel: DoorFailure,
) -> Result<T, DoorFailure> {
    tokio::select! { biased; _ = session.changed() => Err(on_cancel), result = fut => result }
}

impl Checkout {
    async fn confirm(
        &self, view: BoundlessReview, wait: Duration, session: &mut watch::Receiver<()>,
    ) -> Result<BoundlessApprovalChoice, DoorFailure> {
        struct Pending<'a>(&'a Checkout, Uuid);
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                if let Ok(mut slot) = self.0.review.lock() { slot.take_if(|(r, _)| r.id == self.1); }
                self.0.changes.send_replace(());
            }
        }
        let (id, (tx, rx)) = (view.id, oneshot::channel());
        {
            let mut cur = self.review.lock().map_err(|_| DoorFailure::boundless_unavailable())?;
            if cur.as_ref().is_some_and(|(_, a)| !a.is_closed()) { return Err(stopped("Finish the current Boundless review first.")); }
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
            Ok(Ok(BoundlessApprovalChoice::Cancel)) | Ok(Err(_)) => Err(stopped("Request cancelled. No payment sent.")),
            Ok(Ok(choice)) => Ok(choice),
            Err(_) => Err(stopped("Review expired. No payment sent.")),
        }
    }
}

impl DoorState {
    pub fn with_boundless(mut self, cloud: Arc<CompositeUpstreamAdapter>) -> Self {
        self.boundless = Some(Arc::new(Checkout {
            cloud, changes: self.changes.clone(), review: Mutex::new(None),
            task_sessions: Mutex::new(Vec::new()), session: watch::channel(()).0,
            busy: tokio::sync::Mutex::new(()), reconciling: tokio::sync::Mutex::new(()),
        }));
        self
    }
    fn checkout(&self) -> Result<&Checkout, DoorFailure> { self.boundless.as_deref().ok_or_else(DoorFailure::boundless_unavailable) }
    pub fn boundless_review(&self) -> Option<Arc<BoundlessReview>> {
        self.boundless.as_ref()?.review.lock().ok()?.as_ref().filter(|(_, r)| !r.is_closed()).map(|(v, _)| Arc::clone(v))
    }
    pub fn answer_boundless_review(&self, id: Uuid, approved: bool) -> bool {
        let choice = if approved { BoundlessApprovalChoice::ApproveOnce } else { BoundlessApprovalChoice::Cancel };
        self.answer_boundless_review_choice(id, choice)
    }
    pub fn answer_boundless_review_choice(&self, id: Uuid, choice: BoundlessApprovalChoice) -> bool {
        let Ok(mut slot) = self.checkout().ok().and_then(|c| c.review.lock().ok()).ok_or(()) else { return false };
        slot.take_if(|(r, _)| r.id == id).is_some_and(|(_, a)| a.send(choice).is_ok())
    }
    pub fn boundless_task_sessions(&self) -> Vec<BoundlessTaskSession> {
        let Some(mut list) = self.boundless.as_ref().and_then(|c| c.task_sessions.lock().ok()) else { return Vec::new() };
        let now = Utc::now().timestamp();
        list.retain(|s| s.expires_at_unix > now && s.spent_micro_usd < s.cap_micro_usd);
        list.clone()
    }
    pub fn revoke_boundless_task_session(&self, app_id: Uuid) {
        if let Some(c) = &self.boundless && let Ok(mut list) = c.task_sessions.lock() {
            list.retain(|s| s.app_id != app_id);
            self.changes.send_replace(());
        }
    }
    pub fn cancel_boundless_review(&self) {
        if let Some(c) = &self.boundless {
            c.session.send_replace(());
            if let Ok(mut slot) = c.review.lock() { slot.take(); }
            if let Ok(mut list) = c.task_sessions.lock() { list.clear(); }
            self.changes.send_replace(());
        }
    }
    pub async fn boundless_models(&self) -> Result<Vec<u8>, DoorFailure> { check_route(&self.config())?; self.models(ROUTE).await }
    fn current(&self, cfg: &CloakConfig, caller: &Option<(Uuid, ConnectedAppPolicy)>, payer: &str) -> Result<(), DoorFailure> {
        check_route(cfg)?;
        if let Some((id, policy)) = caller {
            if let Some(err) = self.refusal_before_send(*id, ROUTE) { return Err(err); }
            if self.app_policy(*id).as_ref() != Some(policy) { return Err(stopped("App permissions changed.")); }
        }
        if &self.config() != cfg || self.checkout()?.cloud.boundless_payer()? != payer {
            return Err(stopped("Wallet or settings changed. Review again."));
        }
        Ok(())
    }
    pub(super) async fn review_boundless(
        &self, raw: &[u8], model: &str, attempt: String,
        app: Option<&AdmittedApp>, price: Option<Pricing>, cap: Option<u64>,
    ) -> Result<Reviewed, DoorFailure> {
        let checkout = self.checkout()?;
        let mut session = checkout.session.subscribe();
        let _busy = checkout.busy.try_lock().map_err(|_| stopped("Another Boundless request is in review."))?;
        let cfg = self.config();
        check_route(&cfg)?;
        let caller = app.map(|a| {
            let p = self.app_policy(a.id).ok_or_else(DoorFailure::boundless_unavailable)?;
            if a.agent || p.local_only || p.route.unwrap_or(cfg.default_route) != ROUTE
                || p.model_override.as_deref().is_some_and(|m| !m.is_empty() && m != model)
            { return Err(stopped("Choose the permitted Boundless model.")); }
            Ok((a.id, p))
        }).transpose()?;
        let wallet = checkout.cloud.boundless_payer()?;
        self.current(&cfg, &caller, &wallet)?;
        if self.all_spend_receipts().iter().any(|r| r.status == SpendReceiptStatus::Ambiguous
            && r.boundless.as_ref().is_some_and(|p| p.payer.eq_ignore_ascii_case(&wallet) && p.blocks_next_payment()))
        { return Err(stopped("Checking your last Boundless payment.")); }
        let (via_tor, cap) = (via_tor(&cfg), cap.unwrap_or(MAX_UPFRONT).min(MAX_UPFRONT));
        let env = Envelope {
            attempt_id: attempt, caller: app.map_or_else(|| "chat".to_owned(), |a| a.id.to_string()),
            model: model.into(), payer: wallet.clone(), network: SURPLUS_BASE_NETWORK.into(),
            transport: if via_tor { "tor" } else { "direct" }.into(),
            policy_revision: cloak_core::jcs::sha256_prefixed_jcs(&(&cfg.spend_policy, &caller))
                .map_err(|_| DoorFailure::invalid("Invalid spending settings."))?,
            cap_micro_usd: cap, agent: app.is_some_and(|a| a.agent),
        };
        let body = std::str::from_utf8(raw).map_err(|_| DoorFailure::invalid("Expected a text request."))?;
        let request = env.prepare(body.to_owned()).map_err(DoorFailure::invalid)?;
        let json: Value = serde_json::from_slice(raw).map_err(|_| DoorFailure::invalid("Invalid request."))?;
        let messages: Vec<_> = json["messages"].as_array().into_iter().flatten()
            .map(|m| (m["role"].as_str().unwrap_or_default().to_owned(), m["content"].as_str().unwrap_or_default().to_owned())).collect();
        let bytes: usize = messages.iter().map(|(_, t)| t.len()).sum();
        let output = json["max_tokens"].as_u64().or_else(|| json["max_completion_tokens"].as_u64()).unwrap_or_default();
        let mut review = BoundlessReview {
            id: Uuid::new_v4(), app_id: app.map(|a| a.id), app_name: app.map(|a| a.name.clone()),
            model: model.into(), messages, payer: wallet.clone(), via_tor, cap_micro_usd: cap, step: BoundlessReviewStep::SendForQuote,
        };
        let now = Utc::now().timestamp();
        let active_session = app.and_then(|a| checkout.task_sessions.lock().ok()?.iter().find(|s| {
            s.app_id == a.id && s.model == model && s.payer.eq_ignore_ascii_case(&wallet)
                && s.expires_at_unix > now && s.spent_micro_usd < s.cap_micro_usd
        }).cloned());
        if active_session.is_none() { checkout.confirm(review.clone(), QUOTE_LIFETIME, &mut session).await?; }
        let sender = checkout.cloud.boundless_sender(via_tor).await?;
        self.current(&cfg, &caller, &wallet)?;
        let identity = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let (status, headers, response) = race_session(&mut session, async {
            sender.provider_whole("boundless_x402", &identity, "POST", &chat_url(), request_headers(None), Some(raw))
                .await.map_err(|_| stopped("Couldn’t get a quote. No payment sent."))
        }, review_cancelled()).await?;
        if status != 402 {
            let mut err = stopped(format!("Boundless returned HTTP {status}. No payment sent."));
            err.retry_after = headers.get("retry-after").and_then(|v| v.parse().ok());
            return Err(err);
        }
        let mut quote = Quote {
            envelope: env, body: request.body, request_hash: request.request_hash,
            required: headers.get("payment-required").cloned().ok_or_else(DoorFailure::invalid_upstream)?,
            challenge_body: String::from_utf8(response).map_err(|_| DoorFailure::invalid_upstream())?,
            reservation_id: Uuid::new_v4().to_string(), reserved_micro_usd: cap,
        };
        let amount = quote.review().map_err(stopped)?.amount_micro_usd;
        quote.reserved_micro_usd = amount;
        let approval = quote.review().map_err(stopped)?;
        #[derive(Deserialize)]
        struct Funds { block: u64, balance: u64 }
        self.current(&cfg, &caller, &wallet)?;
        let bal = sender.boundless_read(json!({"kind": "balance", "payer": wallet}));
        let funds: Funds = race_session(&mut session, bal, review_cancelled()).await?;
        if funds.balance < amount { return Err(stopped("Insufficient USDC on Base.")); }
        self.current(&cfg, &caller, &wallet)?;
        let covered = active_session.as_ref().is_some_and(|s| s.spent_micro_usd.saturating_add(amount) <= s.cap_micro_usd);
        let mut task_session_app = covered.then(|| app.map(|a| a.id)).flatten();
        if !covered {
            review.id = Uuid::new_v4();
            review.step = BoundlessReviewStep::Pay {
                upfront: amount, estimate: price.and_then(|p| p.boundless_estimate(bytes, output, amount)),
                expires: approval.valid_before, recipient: approval.pay_to.clone(),
            };
            let rem = approval.valid_before.saturating_sub(Utc::now().timestamp() as u64);
            let choice = checkout.confirm(review, Duration::from_secs(rem), &mut session).await?;
            if let (BoundlessApprovalChoice::ApproveTaskSession { cap_micro_usd }, Some(admitted)) = (choice, app)
                && cap_micro_usd >= amount && cap_micro_usd <= MAX_UPFRONT
            {
                if let Ok(mut list) = checkout.task_sessions.lock() {
                    list.retain(|s| s.app_id != admitted.id);
                    list.push(BoundlessTaskSession {
                        app_id: admitted.id, app_name: admitted.name.clone(), model: model.into(), payer: wallet.clone(),
                        cap_micro_usd, spent_micro_usd: 0, expires_at_unix: Utc::now().timestamp().saturating_add(TASK_SESSION_SECS),
                    });
                    task_session_app = Some(admitted.id);
                }
                self.changes.send_replace(());
            }
        }
        Ok(Reviewed {
            session, approval: Approved { quote, approval }, from_block: funds.block,
            sender, cfg, caller, identity, task_session_app,
        })
    }
    pub(super) async fn submit_boundless(&self, payment: Reviewed) -> Result<response::PaidResponse, DoorFailure> {
        let Reviewed { mut session, approval, sender, from_block, cfg, caller, identity, task_session_app } = payment;
        let (raw, payer, cap_micro_usd, amount) = (
            approval.quote.body.clone(), approval.quote.envelope.payer.clone(),
            approval.quote.envelope.cap_micro_usd, approval.approval.amount_micro_usd,
        );
        self.current(&cfg, &caller, &payer)?;
        let app = caller.as_ref().map(|(id, _)| *id);
        let caps = caller.as_ref().map(|(_, p)| AppLimits {
            daily: p.daily_limit_micro_usd, monthly: p.monthly_limit_micro_usd, per_call: p.per_request_limit_micro_usd,
        }).unwrap_or_default();
        let id = self.try_lock_inner()?.spend_ledger
            .reserve_boundless(&approval, app, caps, &cfg.spend_policy, from_block).map_err(stopped)?;
        self.changes.send_replace(());
        let sign = || {
            if session.has_changed().unwrap_or(true) { return Err(review_cancelled()); }
            self.current(&cfg, &caller, &payer)?;
            self.checkout()?.cloud.sign_boundless(approval)
        };
        let signature = match sign() {
            Ok(sig) => sig,
            Err(error) => { self.record(id, BoundlessProof::NotSigned)?; return Err(error); }
        };
        if let Some(app_id) = task_session_app && let Ok(c) = self.checkout()
            && let Ok(mut list) = c.task_sessions.lock() && let Some(s) = list.iter_mut().find(|s| s.app_id == app_id)
        { s.spent_micro_usd = s.spent_micro_usd.saturating_add(amount); }
        let response = race_session(&mut session, async {
            sender.provider_stream(
                "boundless_x402", &identity, "POST", &chat_url(), request_headers(Some(&signature)), Some(raw.as_bytes()),
            ).await.map_err(|_| response::uncertain())
        }, response::uncertain()).await?;
        response::PaidResponse::new(self.clone(), sender, id, cap_micro_usd, response, session)
    }
    pub async fn boundless_chat(
        &self, body: &[u8], model: &str, attempt: String, map: RedactionMap,
    ) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
        let list = self.boundless_models().await?;
        if !ordered_ids(&list).is_some_and(|ids| ids.iter().any(|entry| entry == model)) {
            return Err(stopped("Choose an available Boundless model."));
        }
        let policy = self.config().spend_policy;
        let cap = policy.enabled.then_some(policy.per_call_limit_micro_usd);
        let pay = self.review_boundless(body, model, attempt, None, Pricing::in_list(&list, model), cap).await?;
        self.submit_boundless(pay).await?.stream(model, Some(map))
    }
    fn record(&self, id: Uuid, event: BoundlessProof) -> Result<(), DoorFailure> {
        self.try_lock_inner()?.spend_ledger.record_boundless(id, event).map_err(stopped)?;
        self.changes.send_replace(());
        Ok(())
    }
}

fn request_headers(signature: Option<&str>) -> std::collections::BTreeMap<String, String> {
    let mut headers = cloak_core::build_boundless_x402_headers(signature);
    headers.insert("accept".into(), "text/event-stream, application/json".into());
    headers
}
