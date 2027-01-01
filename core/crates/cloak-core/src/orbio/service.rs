//! Unified cross-platform [`OrbioService`] coordinating OAuth 2.1, attested Incognito
//! private text, 737-model Standard Gateway discovery, Hosted Tools, and Managed Infra.

#[cfg(test)]
use std::fs;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::Notify;
use uuid::Uuid;

use super::{
    AMBIGUOUS_CHARGE_NOTICE, DEFAULT_ORBIO_PHALA_MODEL, ORBIO_API_V1_BASE, OrbioAccountKeyInfo,
    OrbioConnectionStatus, OrbioError, OrbioGatewayModel, OrbioGatewayPricing,
    OrbioInfraCallRequest,
    OrbioInfraCallResult, OrbioInfraToolSpec, OrbioPendingOAuth, OrbioPrivateModel,
    OrbioPrivateTextRequest, OrbioPrivateTextResult, OrbioProgressStage, OrbioServingProvider,
    OrbioSpendSink, OrbioSuiteStatus, OrbioToolCallRequest, OrbioToolCallResult, OrbioToolSpec,
    OrbioVerificationOutcome, OrbioVerificationReceipt, ReservationDropGuard,
    authorize_orbio_spend, begin_orbio_journal,
    broker::{ORBIO_BROKER_SENTINEL_TOKEN, OrbioNetworkBroker},
    infra,
    oauth::OrbioOAuthManager,
    policy, require_private_cloud, settle_tool_cost, tools, transition_orbio_journal,
    worker::{SandboxedOrbioWorker, locate_incognito_worker},
};
use crate::{
    integration_kit::{JsonParams, checked_micro_usd_from_f64},
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{SpendLedger, SpendPolicy},
    state::sha256,
    storage::ReceiptHistory,
    task_grant::{CostStatus, OperationJournal, OperationState},
};

const RECEIPTS_FILENAME: &str = "orbio-receipts.json";
const JOURNAL_FILENAME: &str = "orbio-operations.json";
const MAX_STORED_RECEIPTS: usize = 60;

struct ActiveOpCancel {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

pub struct OrbioService {
    data_dir: PathBuf,
    oauth: OrbioOAuthManager,
    broker: OrbioNetworkBroker,
    api_v1_base: String,
    journal: Mutex<OperationJournal>,
    receipts: ReceiptHistory<OrbioVerificationReceipt>,
    cancelled_ops: Arc<Mutex<BTreeSet<Uuid>>>,
    active_ops: Arc<Mutex<HashMap<Uuid, ActiveOpCancel>>>,
    #[allow(clippy::type_complexity)]
    private_model_rates: Arc<Mutex<HashMap<(OrbioServingProvider, String), (Option<f64>, Option<f64>)>>>,
    infra_mutates_cache: Arc<Mutex<HashMap<String, bool>>>,
}

impl OrbioService {
    /// Returns the single process-wide `OrbioService` authority for `data_dir`.
    pub fn shared(data_dir: PathBuf) -> Arc<Self> {
        static SERVICES: crate::storage::PathKeyedCache<OrbioService> = crate::storage::PathKeyedCache::new();
        SERVICES.get_or_init(&data_dir, || Self::new(data_dir.clone(), None))
    }

    pub fn new(data_dir: PathBuf, tor_socks_proxy: Option<String>) -> Self {
        let receipts = ReceiptHistory::load(data_dir.join(RECEIPTS_FILENAME), MAX_STORED_RECEIPTS);
        let journal = OperationJournal::open(data_dir.join(JOURNAL_FILENAME));
        let broker = OrbioNetworkBroker::new(tor_socks_proxy);
        let oauth = OrbioOAuthManager::with_broker(data_dir.clone(), broker.clone());
        Self {
            oauth, broker, api_v1_base: ORBIO_API_V1_BASE.to_string(), data_dir,
            journal: Mutex::new(journal), receipts,
            cancelled_ops: Arc::new(Mutex::new(BTreeSet::new())),
            active_ops: Arc::new(Mutex::new(HashMap::new())),
            private_model_rates: Arc::new(Mutex::new(HashMap::new())),
            infra_mutates_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn set_tor_socks_proxy(&self, tor_socks_proxy: Option<String>) { self.broker.set_tor_socks_proxy(tor_socks_proxy); }
    pub fn oauth(&self) -> &OrbioOAuthManager { &self.oauth }
    pub fn broker(&self) -> &OrbioNetworkBroker { &self.broker }
    pub fn recent_receipts(&self) -> Vec<OrbioVerificationReceipt> { self.receipts.recent() }
    fn resolved_worker_paths(&self) -> (Option<PathBuf>, Option<PathBuf>) { locate_incognito_worker(&self.data_dir) }
    fn record_receipt(&self, receipt: OrbioVerificationReceipt) { self.receipts.record(receipt); }

    pub fn suite_status(&self, profile: SecurityProfile) -> OrbioSuiteStatus {
        let (node, script) = self.resolved_worker_paths();
        let format_worker = |prefix: &str| match (node.as_ref(), script.as_ref()) {
            (Some(n), Some(s)) => (true, format!("{prefix}Node ({}) + worker ({})", n.display(), s.display())),
            (None, _) => (false, "Install Orbio Incognito runtime pack (Node >=22.15) to run attested private text.".into()),
            (_, None) => (false, "Pinned Orbio Incognito worker script not installed yet.".into()),
        };
        #[cfg(target_os = "windows")]
        let (worker_ready, worker_detail) = {
            let probe = cloak_win_sandbox::probe_appcontainer_support();
            if !probe.supported { (false, probe.detail) } else { format_worker("Windows AppContainer (zero-network): ") }
        };
        #[cfg(not(target_os = "windows"))]
        let (worker_ready, worker_detail) = format_worker("Pinned ");
        let unresolved_operations = self.journal.lock().map(|j| j.unresolved_count()).unwrap_or(0);
        OrbioSuiteStatus {
            connection: self.oauth.status(profile), incognito_worker_ready: worker_ready,
            incognito_worker_detail: worker_detail, tor_qualified: self.broker.tor_qualified(),
            recent_receipts: self.recent_receipts(), unresolved_operations,
        }
    }

    fn transition_journal(&self, op_id: Uuid, state: OperationState, cost: Option<CostStatus>) {
        transition_orbio_journal(&self.journal, op_id, state, cost);
    }

    fn take_cancelled(&self, cancel_op_id: Uuid, journal_op_id: Uuid) -> bool {
        self.cancelled_ops.lock().map(|mut s| s.remove(&cancel_op_id) || s.remove(&journal_op_id)).unwrap_or(false)
    }

    fn require_worker_paths(&self, missing_msg: &str) -> Result<(PathBuf, PathBuf), OrbioError> {
        match self.resolved_worker_paths() {
            (Some(n), Some(s)) => Ok((n, s)),
            _ => Err(OrbioError::WorkerUnavailable(missing_msg.into())),
        }
    }

    fn spawn_incognito_worker(&self, node_bin: &Path, worker_script: &Path) -> Result<SandboxedOrbioWorker, OrbioError> {
        SandboxedOrbioWorker::spawn(node_bin, worker_script, self.data_dir.join("orbio-worker-stderr.log"))
    }

    pub async fn start_oauth(
        &self, profile: SecurityProfile, redirect_uri: &str, extra_scopes: &[String],
    ) -> Result<OrbioPendingOAuth, OrbioError> {
        self.oauth.start_oauth(profile, redirect_uri, extra_scopes, Utc::now()).await
    }

    pub async fn complete_oauth(
        &self, profile: SecurityProfile, state: &str, code: &str, iss: Option<&str>, via_tor: bool,
    ) -> Result<OrbioConnectionStatus, OrbioError> {
        self.oauth.complete_oauth(profile, state, code, iss, via_tor, Utc::now()).await
    }

    pub async fn refresh_key_info(&self, profile: SecurityProfile, via_tor: bool) -> Result<OrbioAccountKeyInfo, OrbioError> {
        self.oauth.refresh_key_info(profile, via_tor, Utc::now()).await
    }
    pub async fn disconnect_local(&self) -> Result<(), OrbioError> { self.oauth.disconnect_local().await }
    pub async fn revoke_upstream(&self, profile: SecurityProfile, via_tor: bool) -> Result<bool, OrbioError> {
        self.oauth.revoke_upstream(profile, via_tor).await
    }

    pub async fn gateway_http(
        &self, profile: SecurityProfile, method: &str, suffix: &str, body: Option<&[u8]>, via_tor: bool,
    ) -> Result<Vec<u8>, OrbioError> {
        let mut headers = BTreeMap::from([("accept".into(), "application/json".into())]);
        if body.is_some() { headers.insert("content-type".into(), "application/json".into()); }
        super::worker_request_bytes(
            profile, "Orbio Gateway", &self.oauth, &self.broker, Some(&self.api_v1_base),
            method, suffix, headers, body, !method.eq_ignore_ascii_case("GET"), "orbio_gateway_http_error", via_tor,
        ).await
    }

    pub fn cancel_operation(&self, operation_id: Uuid) -> bool {
        if let Ok(mut set) = self.cancelled_ops.lock() { set.insert(operation_id); }
        if let Ok(active) = self.active_ops.lock() && let Some(h) = active.get(&operation_id) {
            h.cancelled.store(true, Ordering::SeqCst);
            h.notify.notify_waiters();
            return true;
        }
        false
    }

    pub fn cancel_all_active(&self) -> usize {
        let handles: Vec<(Uuid, Arc<AtomicBool>, Arc<Notify>)> = self.active_ops.lock()
            .map(|g| g.iter().map(|(id, h)| (*id, Arc::clone(&h.cancelled), Arc::clone(&h.notify))).collect())
            .unwrap_or_default();
        if let Ok(mut set) = self.cancelled_ops.lock() {
            for (id, _, _) in &handles { set.insert(*id); }
        }
        for (_, flag, notify) in &handles {
            flag.store(true, Ordering::SeqCst);
            notify.notify_waiters();
        }
        handles.len()
    }

    pub async fn list_private_models(&self, profile: SecurityProfile, via_tor: bool) -> Result<Vec<OrbioPrivateModel>, OrbioError> {
        let bytes = super::worker_get_bytes(
            profile, "Orbio Incognito", &self.oauth, &self.broker, Some(&self.api_v1_base),
            "/incognito/models", false, "incognito_models_failed", via_tor,
        ).await?;
        let models = parse_incognito_models(&bytes)?;
        if let Ok(mut cache) = self.private_model_rates.lock() {
            for m in &models { cache.insert((m.provider, m.id.clone()), (m.input_usd_per_mtok, m.output_usd_per_mtok)); }
        }
        Ok(models)
    }

    pub async fn list_gateway_models(&self, profile: SecurityProfile, via_tor: bool) -> Result<Vec<OrbioGatewayModel>, OrbioError> {
        let bytes = super::worker_get_bytes(
            profile, "Orbio Gateway", &self.oauth, &self.broker, Some(&self.api_v1_base),
            "/models", false, "gateway_models_failed", via_tor,
        ).await?;
        parse_gateway_models(&bytes)
    }

    pub async fn doctor(
        &self, profile: SecurityProfile, provider: OrbioServingProvider, model: &str, via_tor: bool,
    ) -> Result<Value, OrbioError> {
        require_private_cloud(profile, "Orbio Incognito")?;
        let token = self.oauth.access_token(profile, via_tor, Utc::now()).await?;
        let (node_bin, worker_script) = self.require_worker_paths(
            "Pinned Node runtime (>=22.15) or workers/orbio-incognito/src/worker.mjs not found.",
        )?;
        let mut worker = self.spawn_incognito_worker(&node_bin, &worker_script)?;
        worker.call(
            profile, "doctor",
            json!({
                "baseUrl": self.api_v1_base, "provider": provider.as_str(),
                "model": model, "sentinelToken": ORBIO_BROKER_SENTINEL_TOKEN,
            }),
            &self.broker, Some(token.as_str()), via_tor, |_| {},
        ).await
    }

    pub async fn run_private_text<F>(
        &self, profile: SecurityProfile, req: &OrbioPrivateTextRequest,
        spend_policy: &SpendPolicy, spend_ledger: &mut SpendLedger, on_stage: F,
    ) -> Result<OrbioPrivateTextResult, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        let guard = super::TempLedgerSink::new(spend_ledger);
        self.run_private_text_with_sink(profile, req, spend_policy, &guard.sink, on_stage).await
    }

    pub async fn run_private_text_with_sink<F>(
        &self, profile: SecurityProfile, req: &OrbioPrivateTextRequest,
        spend_policy: &SpendPolicy, spend_sink: &dyn OrbioSpendSink, mut on_stage: F,
    ) -> Result<OrbioPrivateTextResult, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        require_private_cloud(profile, "Orbio Incognito")?;
        if req.prompt.trim().is_empty() { return Err(OrbioError::CapabilityUnsupported("empty prompt text".into())); }
        if req.model.trim().is_empty() { return Err(OrbioError::CapabilityUnsupported("empty model identifier".into())); }
        let (node_bin, worker_script) = self.require_worker_paths("Orbio Incognito runtime pack is not installed yet.")?;
        let now = Utc::now();
        let token = self.oauth.access_token(profile, req.via_tor, now).await?;
        let prompt_hash = hex::encode(sha256(req.prompt.as_bytes()));
        let est_micro = req.estimated_cost_micro_usd.unwrap_or(100_000);
        let idem_key = format!("orbio-incognito-{}", Uuid::new_v4());
        let app_id = match req.caller { crate::task_grant::GrantCaller::App(id) => Some(id), _ => None };
        let reservation_id = authorize_orbio_spend(
            spend_sink, spend_policy, &idem_key, app_id, "orbio_incognito",
            format!("orbio.incognito.{}", req.provider.as_str()), est_micro,
            format!("Encrypted prompt to {} ({}) via Orbio Incognito.", req.provider.display_name(), req.model),
            "Duplicate request already settled.", now,
        )?;
        let journal_op_id = begin_orbio_journal(
            &self.journal, req.grant_id, ProviderId::OrbioIncognito, Some(reservation_id), prompt_hash,
            now, spend_sink, |e| OrbioError::WorkerUnavailable(format!("journal begin failed: {e}")),
        )?;
        let cancel_op_id = req.operation_id.unwrap_or(journal_op_id);
        let mut run_drop_guard = ReservationDropGuard::new(Some((&self.journal, journal_op_id)), spend_sink, Some(reservation_id));
        let reached_enclave_flag = run_drop_guard.dispatched_flag();
        let cancel_flag = Arc::new(AtomicBool::new(self.take_cancelled(cancel_op_id, journal_op_id)));
        let cancel_notify = Arc::new(Notify::new());
        if let Ok(mut active) = self.active_ops.lock() {
            for id in [cancel_op_id, journal_op_id] {
                active.insert(id, ActiveOpCancel { cancelled: Arc::clone(&cancel_flag), notify: Arc::clone(&cancel_notify) });
            }
        }
        struct ActiveOpGuard { active_ops: Arc<Mutex<HashMap<Uuid, ActiveOpCancel>>>, ids: [Uuid; 2] }
        impl Drop for ActiveOpGuard {
            fn drop(&mut self) {
                if let Ok(mut a) = self.active_ops.lock() { a.remove(&self.ids[0]); a.remove(&self.ids[1]); }
            }
        }
        let _active_guard = ActiveOpGuard { active_ops: Arc::clone(&self.active_ops), ids: [cancel_op_id, journal_op_id] };
        let mut worker = self.spawn_incognito_worker(&node_bin, &worker_script)?;
        let call_res = worker.call_cancellable(
            profile, "private_text",
            json!({
                "baseUrl": self.api_v1_base, "provider": req.provider.as_str(), "model": req.model,
                "prompt": req.prompt, "maxTokens": req.max_tokens, "sentinelToken": ORBIO_BROKER_SENTINEL_TOKEN,
            }),
            &self.broker, Some(token.as_str()), req.via_tor, Some((cancel_flag.as_ref(), &cancel_notify)),
            |stage| {
                if matches!(stage, OrbioProgressStage::Enclave | OrbioProgressStage::Verifying) {
                    reached_enclave_flag.store(true, Ordering::SeqCst);
                    self.transition_journal(journal_op_id, OperationState::Accepted, Some(CostStatus::CostPending));
                }
                on_stage(stage);
            },
        ).await;
        let reached_enclave = reached_enclave_flag.load(Ordering::SeqCst);
        let was_cancelled = cancel_flag.load(Ordering::SeqCst) || self.take_cancelled(cancel_op_id, journal_op_id);
        run_drop_guard.disarm();

        let mut fail = |reached: bool, msg: &str, emit: bool| -> OrbioError {
            if emit { on_stage(OrbioProgressStage::OutcomeUnknown); }
            self.handle_post_or_pre_failure(journal_op_id, reservation_id, reached, req.provider, &req.model, msg, spend_sink)
        };
        let raw = match call_res {
            Ok(val) if !was_cancelled => val,
            Ok(_) => return Err(fail(reached_enclave, "Cancelled by user.", true)),
            Err(err) => {
                if reached_enclave { return Err(fail(true, &err.to_string(), true)); }
                spend_sink.release(reservation_id, true);
                self.transition_journal(journal_op_id, OperationState::Cancelled, None);
                return Err(err);
            }
        };
        let mut receipt = match policy::verify_worker_evidence_payload(journal_op_id, req.provider, &req.model, &raw) {
            Ok(r) => r,
            Err(verr) => return Err(fail(true, &verr.to_string(), true)),
        };
        let text = raw.get("text").and_then(Value::as_str)
            .ok_or_else(|| fail(true, "Verified payload missing answer text.", false))?.to_string();
        let reasoning = raw.get("reasoning").and_then(Value::as_str).map(str::to_string);
        let fallback_est = self
            .estimate_token_cost_micro_usd(req.provider, &req.model, receipt.prompt_tokens, receipt.completion_tokens)
            .or(req.estimated_cost_micro_usd);
        let cost_status = settle_tool_cost(spend_sink, reservation_id, &raw, fallback_est, receipt.receipt_id.clone());
        receipt.cost_status = cost_status;
        self.transition_journal(journal_op_id, OperationState::Completed, Some(cost_status));
        self.record_receipt(receipt.clone());
        on_stage(OrbioProgressStage::Verified);
        Ok(OrbioPrivateTextResult {
            operation_id: cancel_op_id, provider: req.provider, model: req.model.clone(), text, reasoning, receipt,
        })
    }

    fn estimate_token_cost_micro_usd(
        &self, provider: OrbioServingProvider, model: &str, prompt_tokens: Option<u64>, completion_tokens: Option<u64>,
    ) -> Option<u64> {
        let (pt, ct) = match (prompt_tokens, completion_tokens) { (None, None) => return None, (p, c) => (p.unwrap_or(0), c.unwrap_or(0)) };
        let (in_mtok, out_mtok) = self.private_model_rates.lock().ok()?.get(&(provider, model.to_string())).copied()?;
        let in_rate = in_mtok?;
        let usd = (pt as f64) * in_rate / 1_000_000.0 + (ct as f64) * out_mtok.unwrap_or(in_rate) / 1_000_000.0;
        checked_micro_usd_from_f64(usd)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_post_or_pre_failure(
        &self, op_id: Uuid, reservation_id: Uuid, reached_enclave: bool, provider: OrbioServingProvider,
        model: &str, detail: &str, spend_sink: &dyn OrbioSpendSink,
    ) -> OrbioError {
        if reached_enclave {
            self.transition_journal(op_id, OperationState::OutcomeUnknown, Some(CostStatus::CostPending));
            spend_sink.mark_ambiguous(reservation_id, None);
            self.record_receipt(OrbioVerificationReceipt {
                operation_id: op_id, receipt_id: None, serving_provider: provider, model: model.to_string(),
                protocol: provider.protocol_label().to_string(), outcome: OrbioVerificationOutcome::UnverifiedOutcomeUnknown,
                scope: policy::trust_scope_for(provider), attestation_checks: Vec::new(), receipt_checks: Vec::new(),
                prompt_tokens: None, completion_tokens: None, cost_status: CostStatus::CostPending,
                charge_notice: Some(AMBIGUOUS_CHARGE_NOTICE.to_string()), recorded_at: Utc::now(),
            });
            OrbioError::ChargeStatusPending { notice: AMBIGUOUS_CHARGE_NOTICE.to_string(), detail: detail.to_string(), operation_id: op_id }
        } else {
            spend_sink.release(reservation_id, true);
            self.transition_journal(op_id, OperationState::Cancelled, None);
            OrbioError::VerificationFailed(detail.to_string())
        }
    }

    pub async fn list_tools(&self, profile: SecurityProfile, via_tor: bool) -> Result<Vec<OrbioToolSpec>, OrbioError> {
        tools::list_tools(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), via_tor).await
    }

    pub async fn call_tool(
        &self, profile: SecurityProfile, req: &OrbioToolCallRequest, spend_policy: &SpendPolicy, spend_ledger: &mut SpendLedger,
    ) -> Result<OrbioToolCallResult, OrbioError> {
        tools::call_tool(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), req, spend_policy, spend_ledger).await
    }

    pub async fn call_tool_with_sink(
        &self, profile: SecurityProfile, req: &OrbioToolCallRequest, spend_policy: &SpendPolicy, spend_sink: &dyn OrbioSpendSink,
    ) -> Result<OrbioToolCallResult, OrbioError> {
        tools::call_tool_with_sink(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), req, spend_policy, spend_sink).await
    }

    pub async fn list_infra_tools(&self, profile: SecurityProfile, via_tor: bool) -> Result<Vec<OrbioInfraToolSpec>, OrbioError> {
        let list = infra::list_infra_tools(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), via_tor).await?;
        if let Ok(mut cache) = self.infra_mutates_cache.lock() {
            for item in &list { cache.insert(item.name.clone(), item.mutates_remote_state); }
        }
        Ok(list)
    }

    pub async fn call_infra_tool(
        &self, profile: SecurityProfile, req: &OrbioInfraCallRequest, spend_policy: &SpendPolicy, spend_ledger: &mut SpendLedger,
    ) -> Result<OrbioInfraCallResult, OrbioError> {
        let guard = super::TempLedgerSink::new(spend_ledger);
        self.call_infra_tool_with_sink(profile, req, spend_policy, &guard.sink).await
    }

    pub async fn call_infra_tool_with_sink(
        &self, profile: SecurityProfile, req: &OrbioInfraCallRequest, spend_policy: &SpendPolicy, spend_sink: &dyn OrbioSpendSink,
    ) -> Result<OrbioInfraCallResult, OrbioError> {
        let cached = self.infra_mutates_cache.lock().ok().and_then(|c| c.get(req.tool_name.trim()).copied());
        infra::call_infra_tool_with_sink(
            profile, &self.oauth, &self.broker, Some(&self.api_v1_base), req, &self.journal, spend_policy, spend_sink, cached,
        ).await
    }
}

fn parse_rate_scaled(pricing: Option<&serde_json::Map<String, Value>>, key: &str, scale: f64) -> Option<f64> {
    let raw = pricing.and_then(|p| p.get(key))
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
        .filter(|x| x.is_finite() && *x >= 0.0)?;
    Some(raw * scale)
}

fn fold_max_rate(acc: &mut Option<f64>, candidate: Option<f64>) {
    if let Some(v) = candidate.filter(|x| x.is_finite() && *x >= 0.0) {
        *acc = Some(acc.map_or(v, |cur| cur.max(v)));
    }
}

fn collect_override_rates(val: &Value, depth: u8, scale: f64, out: &mut OrbioGatewayPricing) {
    if depth == 0 {
        return;
    }
    match val {
        Value::Array(arr) => {
            if !arr.is_empty() {
                out.has_scheduled_overrides = true;
            }
            for entry in arr {
                collect_override_rates(entry, depth - 1, scale, out);
            }
        }
        Value::Object(obj) => {
            let nested = obj.get("pricing").and_then(Value::as_object);
            for src in [Some(obj), nested].into_iter().flatten() {
                let inp = parse_rate_scaled(Some(src), "prompt", scale)
                    .or_else(|| parse_rate_scaled(Some(src), "input", scale));
                let out_r = parse_rate_scaled(Some(src), "completion", scale)
                    .or_else(|| parse_rate_scaled(Some(src), "output", scale));
                let cache = parse_rate_scaled(Some(src), "input_cache_read", scale)
                    .or_else(|| parse_rate_scaled(Some(src), "cache_read", scale));
                if inp.is_some() || out_r.is_some() || cache.is_some() {
                    out.has_scheduled_overrides = true;
                }
                fold_max_rate(&mut out.max_input_usd_per_mtok, inp);
                fold_max_rate(&mut out.max_output_usd_per_mtok, out_r);
                fold_max_rate(&mut out.max_cache_read_usd_per_mtok, cache);
            }
            for (_, child) in obj {
                if child.is_array() || child.is_object() {
                    collect_override_rates(child, depth - 1, scale, out);
                }
            }
        }
        _ => {}
    }
}

/// Parses Gateway per-million pricing conservatively across base rates and every scheduled
/// override window (`overrides`, `pricing_overrides`, `scheduled_overrides`, `schedule`,
/// `windows`, `tiers`). Idempotent on both raw per-token JSON and Door-normalized `usd_per_mtok`
/// JSON; never under-quotes when base < override.
pub fn parse_gateway_max_mtok_pricing(item: &Value) -> OrbioGatewayPricing {
    const OVERRIDE_KEYS: &[&str] = &[
        "overrides",
        "pricing_overrides",
        "scheduled_overrides",
        "schedule",
        "windows",
        "tiers",
        "pricing_tiers",
    ];
    let p = item.get("pricing").and_then(Value::as_object);
    let already_mtok = p
        .and_then(|obj| obj.get("cloak_units"))
        .and_then(Value::as_str)
        == Some("usd_per_mtok");
    let scale = if already_mtok { 1.0 } else { 1_000_000.0 };
    let base_in = parse_rate_scaled(p, "prompt", scale)
        .or_else(|| parse_rate_scaled(p, "input", scale));
    let base_out = parse_rate_scaled(p, "completion", scale)
        .or_else(|| parse_rate_scaled(p, "output", scale));
    let base_cache = parse_rate_scaled(p, "input_cache_read", scale)
        .or_else(|| parse_rate_scaled(p, "cache_read", scale));
    let mut pricing = OrbioGatewayPricing {
        max_input_usd_per_mtok: base_in,
        max_output_usd_per_mtok: base_out,
        max_cache_read_usd_per_mtok: base_cache,
        base_input_usd_per_mtok: base_in,
        base_output_usd_per_mtok: base_out,
        has_scheduled_overrides: p
            .and_then(|obj| obj.get("has_scheduled_overrides"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    if let Some(p_obj) = p {
        for key in OVERRIDE_KEYS {
            if let Some(ov) = p_obj.get(*key) {
                collect_override_rates(ov, 3, scale, &mut pricing);
            }
        }
    }
    for key in OVERRIDE_KEYS {
        if let Some(ov) = item.get(*key) {
            collect_override_rates(ov, 3, scale, &mut pricing);
        }
    }
    pricing
}

/// Computes a conservative worst-case micro-USD quote assuming cache miss and maximum scheduled rates.
/// Returns `None` when input or output pricing is absent (unknown price is never treated as free).
pub fn estimate_gateway_max_cost_micro_usd(
    model: &OrbioGatewayModel, prompt_tokens: u64, max_output_tokens: u64,
) -> Option<u64> {
    let (in_rate, out_rate) = (model.input_usd_per_mtok?, model.output_usd_per_mtok?);
    if !in_rate.is_finite() || in_rate < 0.0 || !out_rate.is_finite() || out_rate < 0.0 {
        return None;
    }
    let usd = (prompt_tokens as f64) * in_rate / 1_000_000.0 + (max_output_tokens as f64) * out_rate / 1_000_000.0;
    if !usd.is_finite() || usd < 0.0 {
        return None;
    }
    Some((usd * 1_000_000.0).ceil() as u64)
}

fn parse_mtok_pricing(item: &Value) -> (Option<f64>, Option<f64>) {
    let p = parse_gateway_max_mtok_pricing(item);
    (p.max_input_usd_per_mtok, p.max_output_usd_per_mtok)
}

fn json_string_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// Validates an outbound Orbio Gateway chat request against the exact refreshed model metadata:
/// refuses oversized prompts without truncating, rejects unsupported parameters (e.g. removed
/// `logprobs`), and blocks unadvertised media modalities before upstream dispatch.
pub fn validate_gateway_request_against_model(model: &OrbioGatewayModel, body: &Value) -> Result<(), OrbioError> {
    let Some(obj) = body.as_object() else {
        return Err(OrbioError::InvalidRequest("Orbio Gateway request body must be a JSON object.".into()));
    };
    let mut text_chars: u64 = 0;
    let mut has_image = false;
    let mut has_video = false;
    let mut has_audio = false;
    if let Some(msgs) = obj.get("messages").and_then(Value::as_array) {
        for msg in msgs {
            match msg.get("content") {
                Some(Value::String(s)) => text_chars = text_chars.saturating_add(s.chars().count() as u64),
                Some(Value::Array(parts)) => {
                    for part in parts {
                        let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
                        match kind {
                            "text" => {
                                if let Some(t) = part.get("text").and_then(Value::as_str) {
                                    text_chars = text_chars.saturating_add(t.chars().count() as u64);
                                }
                            }
                            "image_url" | "input_image" => has_image = true,
                            "video_url" | "input_video" => has_video = true,
                            "input_audio" | "audio" => has_audio = true,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let lower_bound_prompt_tokens = text_chars / 4;
    if let Some(ctx_len) = model.context_length
        && ctx_len > 0
        && lower_bound_prompt_tokens > ctx_len
    {
        return Err(OrbioError::InvalidRequest(format!(
            "Orbio Gateway prompt (~{lower_bound_prompt_tokens} tokens minimum) exceeds '{}' \
             context limit of {ctx_len} tokens (draft preserved without truncation).",
            model.id
        )));
    }
    let req_max_out = obj
        .get("max_completion_tokens")
        .or_else(|| obj.get("max_tokens"))
        .and_then(Value::as_u64);
    if let (Some(req_out), Some(limit_out)) = (req_max_out, model.max_output_tokens)
        && limit_out > 0
        && req_out > limit_out
    {
        return Err(OrbioError::InvalidRequest(format!(
            "Orbio Gateway requested max output tokens ({req_out}) exceeds '{}' limit ({limit_out}).",
            model.id
        )));
    }
    let has_mod = |needle: &str| {
        model.input_modalities.iter().any(|m| m.eq_ignore_ascii_case(needle))
    };
    if has_image && !model.supports_vision && !has_mod("image") {
        return Err(OrbioError::InvalidRequest(format!(
            "Orbio Gateway model '{}' does not advertise image input support.",
            model.id
        )));
    }
    if has_video && !has_mod("video") {
        return Err(OrbioError::InvalidRequest(format!(
            "Orbio Gateway model '{}' does not advertise video input support.",
            model.id
        )));
    }
    if has_audio && !has_mod("audio") {
        return Err(OrbioError::InvalidRequest(format!(
            "Orbio Gateway model '{}' does not advertise audio input support.",
            model.id
        )));
    }
    let has_tools = obj.get("tools").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    if has_tools && !model.supports_tools {
        return Err(OrbioError::InvalidRequest(format!(
            "Orbio Gateway model '{}' does not advertise tool calling support.",
            model.id
        )));
    }
    if !model.supported_parameters.is_empty() {
        for param in ["logprobs", "top_logprobs", "response_format", "structured_outputs"] {
            if obj.get(param).is_some_and(|v| !v.is_null() && v != false)
                && !model.supported_parameters.iter().any(|p| p.eq_ignore_ascii_case(param))
            {
                return Err(OrbioError::InvalidRequest(format!(
                    "Orbio Gateway model '{}' does not support parameter '{param}'.",
                    model.id
                )));
            }
        }
    }
    Ok(())
}

pub fn parse_incognito_models(body: &[u8]) -> Result<Vec<OrbioPrivateModel>, OrbioError> {
    let items = super::parse_json_items(body, "incognito_models_parse", "data", "models")?;
    Ok(items.into_iter().filter_map(|item| {
        let id = item.get("id").and_then(Value::as_str)?;
        let provider = item.get("provider").or_else(|| item.get("confidential_provider"))
            .and_then(Value::as_str).and_then(OrbioServingProvider::parse).unwrap_or(OrbioServingProvider::Phala);
        let (input_usd_per_mtok, output_usd_per_mtok) = parse_mtok_pricing(&item);
        Some(OrbioPrivateModel {
            provider, id: id.to_string(), name: item.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
            context_length: item.get("context").or_else(|| item.get("context_length"))
                .or_else(|| item.get("contextWindow")).and_then(Value::as_u64),
            max_output_tokens: item.get("maxOutput").or_else(|| item.get("max_output_tokens")).and_then(Value::as_u64),
            input_usd_per_mtok, output_usd_per_mtok,
        })
    }).collect())
}

pub fn parse_gateway_models(body: &[u8]) -> Result<Vec<OrbioGatewayModel>, OrbioError> {
    let items = super::parse_json_items(body, "gateway_models_parse", "data", "models")?;
    Ok(items.into_iter().filter_map(|item| {
        let id = item.get("id").and_then(Value::as_str)?;
        let pricing = parse_gateway_max_mtok_pricing(&item);
        let input_modalities = json_string_list(item.pointer("/architecture/input_modalities"));
        let output_modalities = json_string_list(item.pointer("/architecture/output_modalities"));
        let supported_parameters = json_string_list(item.get("supported_parameters"));
        let supports_vision = input_modalities.iter().any(|m| m.eq_ignore_ascii_case("image"));
        let supports_tools = supported_parameters.is_empty()
            || supported_parameters.iter().any(|p| p == "tools");
        let max_output_tokens = item
            .get("max_output_tokens")
            .or_else(|| item.pointer("/top_provider/max_completion_tokens"))
            .and_then(Value::as_u64);
        Some(OrbioGatewayModel {
            id: id.to_string(),
            name: item.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
            context_length: item.get("context_length").or_else(|| item.get("context")).and_then(Value::as_u64),
            supports_tools,
            supports_vision,
            input_usd_per_mtok: pricing.max_input_usd_per_mtok,
            output_usd_per_mtok: pricing.max_output_usd_per_mtok,
            cache_read_usd_per_mtok: pricing.max_cache_read_usd_per_mtok,
            base_input_usd_per_mtok: pricing.base_input_usd_per_mtok,
            base_output_usd_per_mtok: pricing.base_output_usd_per_mtok,
            max_output_tokens,
            input_modalities,
            output_modalities,
            supported_parameters,
            has_scheduled_overrides: pricing.has_scheduled_overrides,
        })
    }).collect())
}

/// Host-supplied trust boundary for shared cross-host Orbio action dispatch.
pub struct OrbioDispatchCtx<'a> {
    pub profile: SecurityProfile,
    pub via_tor: bool,
    pub spend_policy: &'a SpendPolicy,
    pub spend_sink: &'a dyn crate::SpendSink,
    pub allow_param_via_tor: bool,
    pub allow_param_spend_policy: bool,
}

impl<'a> OrbioDispatchCtx<'a> {
    pub fn fail_closed(
        profile: SecurityProfile, via_tor: bool, spend_policy: &'a SpendPolicy, spend_sink: &'a dyn crate::SpendSink,
    ) -> Self {
        Self { profile, via_tor, spend_policy, spend_sink, allow_param_via_tor: false, allow_param_spend_policy: false }
    }
}

fn orbio_to_val<T: serde::Serialize>(v: T) -> Result<Value, OrbioError> {
    serde_json::to_value(v).map_err(|e| OrbioError::InvalidRequest(e.to_string()))
}

fn parse_orbio_dispatch_req<T: serde::de::DeserializeOwned>(params: &Value, label: &str) -> Result<T, OrbioError> {
    serde_json::from_value(params.get("request").unwrap_or(params).clone())
        .map_err(|e| OrbioError::InvalidRequest(format!("invalid {label} request: {e}")))
}

impl OrbioService {
    /// Shared cross-host dispatcher for Orbio actions used by both `cloak-ffi` and `windows/src-tauri`.
    pub async fn dispatch_shared_action(
        &self, action: &str, params: &Value, ctx: &OrbioDispatchCtx<'_>,
    ) -> Result<Option<Value>, OrbioError> {
        let p = JsonParams(params);
        let via_tor = crate::storage::resolve_param_override(ctx.allow_param_via_tor, params, "viaTor", ctx.via_tor);
        let eff_policy = || crate::storage::resolve_param_override(
            ctx.allow_param_spend_policy, params, "spendPolicy", ctx.spend_policy.clone(),
        );
        let out = match action {
            "complete_oauth" => orbio_to_val(self.complete_oauth(
                ctx.profile, p.opt_str_raw("state").unwrap_or(""), p.opt_str_raw("code").unwrap_or(""),
                p.opt_str_raw("iss"), via_tor,
            ).await?)?,
            "refresh_key_info" => orbio_to_val(self.refresh_key_info(ctx.profile, via_tor).await?)?,
            "disconnect_local" => {
                self.disconnect_local().await?;
                json!({ "disconnected": true, "status": self.suite_status(ctx.profile) })
            }
            "revoke_upstream" => {
                let revoked = self.revoke_upstream(ctx.profile, via_tor).await?;
                json!({ "revoked": revoked, "status": self.suite_status(ctx.profile) })
            }
            "list_private_models" => orbio_to_val(self.list_private_models(ctx.profile, via_tor).await?)?,
            "list_gateway_models" => orbio_to_val(self.list_gateway_models(ctx.profile, via_tor).await?)?,
            "doctor" => {
                let prov = p.opt_str_raw("provider").and_then(OrbioServingProvider::parse).unwrap_or(OrbioServingProvider::Phala);
                self.doctor(ctx.profile, prov, p.opt_str_raw("model").unwrap_or(DEFAULT_ORBIO_PHALA_MODEL), via_tor).await?
            }
            "run_private_text" => {
                let mut req: OrbioPrivateTextRequest = parse_orbio_dispatch_req(params, "private text")?;
                if !ctx.allow_param_via_tor { req.via_tor = ctx.via_tor; }
                let pol = eff_policy();
                orbio_to_val(self.run_private_text_with_sink(ctx.profile, &req, &pol, ctx.spend_sink, |_| {}).await?)?
            }
            "cancel" => {
                let op_id = p.opt_str_raw("operationId").and_then(|s| Uuid::parse_str(s).ok());
                json!({ "cancelled": op_id.map_or_else(|| self.cancel_all_active() > 0, |id| self.cancel_operation(id)) })
            }
            "list_tools" => orbio_to_val(self.list_tools(ctx.profile, via_tor).await?)?,
            "call_tool" => {
                let mut req: OrbioToolCallRequest = parse_orbio_dispatch_req(params, "tool")?;
                if !ctx.allow_param_via_tor { req.via_tor = ctx.via_tor; }
                let pol = eff_policy();
                orbio_to_val(self.call_tool_with_sink(ctx.profile, &req, &pol, ctx.spend_sink).await?)?
            }
            "list_infra_tools" => orbio_to_val(self.list_infra_tools(ctx.profile, via_tor).await?)?,
            "call_infra" => {
                let mut req: OrbioInfraCallRequest = parse_orbio_dispatch_req(params, "infra")?;
                if !ctx.allow_param_via_tor { req.via_tor = ctx.via_tor; }
                let pol = eff_policy();
                orbio_to_val(self.call_infra_tool_with_sink(ctx.profile, &req, &pol, ctx.spend_sink).await?)?
            }
            "recent_receipts" => orbio_to_val(self.recent_receipts())?,
            _ => return Ok(None),
        };
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbio::broker::WorkerHttpRequest;
    use axum::{Router, extract::State, http::HeaderMap, routing::{get, post}};
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn spawn_router(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        format!("http://{addr}")
    }

    async fn connect_oauth(oauth: &OrbioOAuthManager, code: &str, iss: &str, now: chrono::DateTime<Utc>) -> OrbioConnectionStatus {
        let p = oauth.start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await.unwrap();
        oauth.complete_oauth(SecurityProfile::PrivateCloud, &p.state, code, Some(iss), false, now).await.unwrap()
    }

    fn tool_req(tool_name: &str, arguments: Value, max_cost_micro_usd: Option<u64>, idempotency_key: Option<&str>) -> OrbioToolCallRequest {
        OrbioToolCallRequest { tool_name: tool_name.into(), arguments, publish_confirmed: false, max_cost_micro_usd, idempotency_key: idempotency_key.map(str::to_string), via_tor: false }
    }

    fn infra_req(tool_name: &str, arguments: Value, max_cost_micro_usd: Option<u64>, idempotency_key: Option<&str>, accepted: bool) -> OrbioInfraCallRequest {
        OrbioInfraCallRequest { tool_name: tool_name.into(), arguments, idempotency_key: idempotency_key.map(str::to_string), max_cost_micro_usd, expiry_deletion_accepted: accepted, non_abortable_accepted: accepted, via_tor: false }
    }

    #[tokio::test]
    async fn dispatch_orbio_fail_closed_blocks_param_via_tor_override() {
        let dir = std::env::temp_dir().join(format!("cloak-orbio-fc-{}", Uuid::new_v4()));
        let svc = OrbioService::new(dir.clone(), None);
        let pol = SpendPolicy::default();
        let ctx = OrbioDispatchCtx::fail_closed(
            SecurityProfile::PrivateCloud,
            true,
            &pol,
            &super::super::NoopOrbioSpendSink,
        );
        // Untrusted JSON attempts to downgrade viaTor to false; fail-closed host ctx must reject without Tor.
        let err = svc
            .dispatch_shared_action("list_private_models", &json!({ "viaTor": false }), &ctx)
            .await
            .unwrap_err();
        assert!(matches!(err, OrbioError::TorNotQualified(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn policy_enforces_incognito_capability_gate_and_distinct_provider_scopes() {
        for bad_req in [
            json!({"stream": true, "messages": [{"role": "user", "content": "hi"}]}),
            json!({"tools": [{"type": "function"}], "messages": [{"role": "user", "content": "hi"}]}),
            json!({"messages": [{"role": "system", "content": "sys"}, {"role": "user", "content": "hi"}]}),
            json!({"messages": [{"role": "user", "content": [{"type": "image_url"}]}]}),
        ] {
            assert!(matches!(policy::validate_incognito_openai_compat_request(&bad_req), Err(OrbioError::CapabilityUnsupported(_))));
        }
        let (prompt, max_tok) = policy::validate_incognito_openai_compat_request(&json!({"messages": [{"role": "user", "content": "Explain TDX"}], "max_tokens": 512})).unwrap();
        assert_eq!((prompt.as_str(), max_tok), ("Explain TDX", Some(512)));

        let (phala, near, orbio) = (policy::trust_scope_for(OrbioServingProvider::Phala), policy::trust_scope_for(OrbioServingProvider::Near), policy::trust_scope_for(OrbioServingProvider::OrbioPrivate));
        assert_eq!((phala.upstream_evidence.as_str(), near.upstream_evidence.as_str()), ("attested-gateway-assertion", "model-enclave-signature"));
        assert!(orbio.compose_pinned && !near.compose_pinned && !phala.key_custody_appraised && !near.key_custody_appraised && !orbio.key_custody_appraised);

        let phala_sdk = json!({"receiptId": "rcpt_phala_1", "model": "deepseek/deepseek-v3.2", "usage": {"promptTokens": 120, "completionTokens": 45}, "evidence": {"provider": "phala", "attestationChecks": [{"id": "id-1", "section": "9.1(1)", "title": "Hardware quote", "status": "pass", "detail": "Intel TDX verified"}, {"id": "id-5", "section": "9.1(5)", "title": "Key custody", "status": "skip", "reason": "not appraised"}], "receiptChecks": [{"id": "receipt-1", "section": "9.3(1)", "title": "Receipt signature", "status": "pass"}], "scope": {"upstreamEvidence": "attested-gateway-assertion", "composePinned": false, "keyCustodyAppraised": false}}});
        let phala_rcpt = policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Phala, "deepseek/deepseek-v3.2", &phala_sdk).unwrap();
        assert_eq!((phala_rcpt.attestation_checks.len(), phala_rcpt.receipt_checks.len(), phala_rcpt.scope.key_custody_appraised), (2, 1, false));

        let near_sdk = json!({"receiptId": "rcpt_near_1", "model": "deepseek-ai/DeepSeek-V4.1-Flash-1017", "evidence": {"provider": "near", "attestationChecks": [{"id": "tdx_quote", "status": "pass", "detail": "UpToDate"}, {"id": "nvidia_gpu", "status": "pass"}], "receiptChecks": [{"id": "sig", "status": "pass"}], "scope": {"upstreamEvidence": "model-enclave-signature", "composePinned": false, "keyCustodyAppraised": false}}});
        assert_eq!(policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "deepseek-ai/DeepSeek-V4.1-Flash-1017", &near_sdk).unwrap().attestation_checks.len(), 2);

        for bad_ev in [
            json!({"evidence": {"provider": "phala", "attestationChecks": ["ok"]}}),
            json!({"evidence": {"provider": "near", "attestationChecks": []}}),
            json!({"evidence": {"provider": "near", "attestationChecks": [{"id": "tdx_quote", "status": "pass"}, {"id": "nvidia_gpu", "status": "fail", "detail": "expired nonce"}]}}),
            json!({"evidence": {"provider": "near", "attestationChecks": ["FAIL: compose mismatch"], "receiptChecks": ["ok"]}}),
            json!({"evidence": {"provider": "near", "attestationChecks": [{"id": "x"}], "receiptChecks": [{"id": "r", "status": "pass"}]}}),
            json!({"evidence": {"provider": "near", "attestationChecks": [{"id": "x", "status": "pass"}]}}),
        ] {
            assert!(matches!(policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "m", &bad_ev), Err(OrbioError::VerificationFailed(_))));
        }
    }

    #[tokio::test]
    async fn broker_partitions_bearer_strictly_to_orbio_api_and_strips_on_collateral() {
        let (seen_api_auth, seen_col_auth) = (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
        let (api_ref, col_ref) = (seen_api_auth.clone(), seen_col_auth.clone());
        let api_base = spawn_router(Router::new().route("/api/v1/incognito/models", get(move |h: HeaderMap| {
            *api_ref.lock().unwrap() = h.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
            async { r#"{"data":[{"id":"deepseek/deepseek-v3.2","provider":"phala"}]}"# }
        }))).await;
        let col_base = spawn_router(Router::new().route("/sgx/certification/v4/tcb", get(move |h: HeaderMap| {
            *col_ref.lock().unwrap() = h.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
            async { "{}" }
        }))).await;

        let broker = OrbioNetworkBroker::with_test_origins(Some(api_base.clone()), Some(col_base.clone()));
        let req_api = WorkerHttpRequest { method: "GET".into(), url: format!("{api_base}/api/v1/incognito/models"), headers: BTreeMap::new(), body_base64: None };
        for prof in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            assert!(matches!(broker.execute_worker_request(prof, &req_api, Some("tok-123"), false).await, Err(OrbioError::ProfileBlocked(_))));
        }
        assert!(matches!(broker.execute_worker_request(SecurityProfile::PrivateCloud, &req_api, Some("tok-123"), true).await, Err(OrbioError::TorNotQualified(_))));

        assert_eq!(broker.execute_worker_request(SecurityProfile::PrivateCloud, &req_api, Some("tok-123"), false).await.unwrap().status, 200);
        assert_eq!(seen_api_auth.lock().unwrap().as_deref(), Some("Bearer tok-123"));

        let req_col = WorkerHttpRequest { method: "GET".into(), url: format!("{col_base}/sgx/certification/v4/tcb"), headers: BTreeMap::from([("authorization".into(), "Bearer leaked-attempt".into())]), body_base64: None };
        assert_eq!(broker.execute_worker_request(SecurityProfile::PrivateCloud, &req_col, Some("tok-123"), false).await.unwrap().status, 200);
        assert_eq!(*seen_col_auth.lock().unwrap(), None, "Bearer MUST NEVER reach collateral hosts");

        let evil = WorkerHttpRequest { method: "GET".into(), url: "https://evil.example/steal".into(), headers: BTreeMap::new(), body_base64: None };
        assert!(matches!(broker.execute_worker_request(SecurityProfile::PrivateCloud, &evil, Some("tok-123"), false).await, Err(OrbioError::BrokerBlocked(_))));
    }

    #[tokio::test]
    async fn oauth_single_refresh_authority_prevents_replay_and_recovers_safely() {
        #[derive(Clone)]
        struct MockState { refresh_calls: Arc<AtomicUsize>, fail_next_refresh: Arc<Mutex<bool>> }
        let st = MockState { refresh_calls: Arc::new(AtomicUsize::new(0)), fail_next_refresh: Arc::new(Mutex::new(false)) };
        let app = Router::new()
            .route("/api/oauth/token", post(|State(s): State<MockState>, body: String| async move {
                if body.contains("grant_type=authorization_code") {
                    return (axum::http::StatusCode::OK, axum::Json(json!({"access_token": "acc_v1", "refresh_token": "ref_v1", "expires_in": 60, "scope": "balance inference tools infra"})));
                }
                let n = s.refresh_calls.fetch_add(1, Ordering::SeqCst) + 1;
                if *s.fail_next_refresh.lock().unwrap() {
                    return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({"error": "server_error"})));
                }
                (axum::http::StatusCode::OK, axum::Json(json!({"access_token": format!("acc_v{}", n + 1), "refresh_token": format!("ref_v{}", n + 1), "expires_in": 3600, "scope": "balance inference tools infra"})))
            }))
            .route("/api/v1/key", get(|| async { axum::Json(json!({"balance_usd": 14.50, "usage_usd": 1.25, "app": { "fee_bps": 50 }, "scopes": ["balance", "inference", "tools", "infra"]})) }))
            .route("/api/oauth/revoke", post(|| async { axum::http::StatusCode::OK }))
            .with_state(st.clone());

        let base = spawn_router(app).await;
        let dir = tempfile::tempdir().unwrap();
        let oauth = Arc::new(OrbioOAuthManager::with_endpoints(dir.path().to_path_buf(), base.clone(), format!("{base}/api/v1")));
        let now = Utc::now();

        assert!(matches!(oauth.start_oauth(SecurityProfile::LocalOnly, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await, Err(OrbioError::ProfileBlocked(_))));
        assert!(matches!(oauth.start_oauth(SecurityProfile::PrivateCloud, "https://evil.example/cb", &[], now).await, Err(OrbioError::OAuthFailed(_))));

        let pending = oauth.start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await.unwrap();
        assert!(matches!(oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", None, false, now).await, Err(OrbioError::OAuthFailed(_))));
        assert!(matches!(oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some("https://evil.orbio.so"), false, now).await, Err(OrbioError::OAuthFailed(_))));
        assert!(matches!(oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some(&base), true, now).await, Err(OrbioError::TorNotQualified(_))));

        let status = connect_oauth(&oauth, "code1", &base, now).await;
        assert_eq!(status.state, super::super::OrbioConnectionState::Connected);
        assert_eq!(status.key_info.as_ref().and_then(|k| k.app_fee_bps), Some(50));

        let later = now + chrono::Duration::seconds(120);
        let o2 = Arc::new(OrbioOAuthManager::with_endpoints(dir.path().to_path_buf(), base.clone(), format!("{base}/api/v1")));
        let (t1, t2) = tokio::join!(oauth.access_token(SecurityProfile::PrivateCloud, false, later), o2.access_token(SecurityProfile::PrivateCloud, false, later));
        assert_eq!((t1.unwrap().as_str(), t2.unwrap().as_str(), st.refresh_calls.load(Ordering::SeqCst)), ("acc_v2", "acc_v2", 1));

        let much_later = later + chrono::Duration::seconds(4000);
        assert!(matches!(oauth.access_token(SecurityProfile::PrivateCloud, true, much_later).await, Err(OrbioError::TorNotQualified(_))));
        assert_eq!(oauth.status(SecurityProfile::PrivateCloud).state, super::super::OrbioConnectionState::Connected);

        *st.fail_next_refresh.lock().unwrap() = true;
        assert!(matches!(oauth.access_token(SecurityProfile::PrivateCloud, false, much_later).await, Err(OrbioError::RefreshUncertain(_))));
        let calls_after_fail = st.refresh_calls.load(Ordering::SeqCst);
        assert!(matches!(oauth.access_token(SecurityProfile::PrivateCloud, false, much_later).await, Err(OrbioError::RefreshUncertain(_))));
        assert_eq!(st.refresh_calls.load(Ordering::SeqCst), calls_after_fail);

        oauth.disconnect_local().await.unwrap();
        assert_eq!(oauth.status(SecurityProfile::LocalOnly).state, super::super::OrbioConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn broker_allows_aci_receipts_and_query_encoded_slashes_but_blocks_path_traversal() {
        use super::super::broker::{OrbioBrokerClass, classify_url};
        for (url, expected) in [
            ("https://api.orbio.so/api/v1/aci/receipts/rcpt_123", OrbioBrokerClass::OrbioApi),
            ("https://api.orbio.so/api/v1/aci/sessions/sess_456", OrbioBrokerClass::OrbioApi),
            ("https://cloud-api.near.ai/v1/attestation/report?model=deepseek-ai%2FDeepSeek-V4.1-Flash-1017&nonce=abc", OrbioBrokerClass::AttestationCollateral),
            ("https://api.orbio.so/api/v1/incognito/orbio/attestation?model=orbio%2Fdeepseek-v4.1-flash-uncensored&nonce=abc", OrbioBrokerClass::OrbioApi),
        ] {
            assert_eq!(classify_url(url, None, None).unwrap().1, expected);
        }
        for bad in ["https://api.orbio.so/api/v1/incognito/..%2Fadmin", "https://api.orbio.so/api/v1/%2e%2e/secret", "https://api.orbio.so/api/v1/incognito/foo%2fbar"] {
            assert!(classify_url(bad, None, None).is_err());
        }
    }

    #[test]
    fn model_pricing_context_qualification_and_runtime_pack_discovery_match_live_schemas() {
        let inc = parse_incognito_models(br#"{"data":[{"id":"phala/deepseek-v4.1-flash-1017-uncensored","provider":"phala","context":1048576,"maxOutput":262144,"pricing":{"prompt":"0.0000003","completion":"0.0000012"}},{"id":"orbio/deepseek-v4.1-flash-uncensored","provider":"orbio-private","context":262144,"maxOutput":24576,"pricing":{"prompt":"0.00000027","completion":"0.0000011"}}]}"#).unwrap();
        assert_eq!((inc.len(), inc[0].context_length), (2, Some(1_048_576)));
        assert!((inc[0].input_usd_per_mtok.unwrap() - 0.30).abs() < 1e-6 && (inc[0].output_usd_per_mtok.unwrap() - 1.20).abs() < 1e-6);
        assert_eq!(super::super::qualified_incognito_model_id(inc[0].provider, &inc[0].id), "phala/deepseek-v4.1-flash-1017-uncensored");
        assert_eq!(super::super::split_incognito_model_id("phala/deepseek-v4.1-flash-1017-uncensored"), (OrbioServingProvider::Phala, "phala/deepseek-v4.1-flash-1017-uncensored".into()));
        assert_eq!(super::super::split_incognito_model_id("orbio-private/orbio/deepseek-v4.1-flash-uncensored"), (OrbioServingProvider::OrbioPrivate, "orbio/deepseek-v4.1-flash-uncensored".into()));

        let gw = parse_gateway_models(br#"{"data":[{"id":"deepseek/deepseek-v3.2","context_length":163840,"pricing":{"prompt":"0.00000013","completion":"0.0000005"}}]}"#).unwrap();
        assert!((gw[0].input_usd_per_mtok.unwrap() - 0.13).abs() < 1e-6 && (gw[0].output_usd_per_mtok.unwrap() - 0.50).abs() < 1e-6);

        let parsed_tools = tools::parse_tools_list(br#"{"object":"list","data":[{"name":"social.accounts","description":"List accounts","price":{"credit_per_unit":"0.000000"}},{"name":"social.instagram","description":"IG","price":{"credit_per_unit":"0.002530","credit_to_start":"0.006600"}}]}"#).unwrap();
        assert!(parsed_tools[0].requires_social_scope && !parsed_tools[0].requires_publish_consent && parsed_tools[1].estimated_cost_micro_usd == Some(9_130));

        let parsed_infra = infra::parse_infra_tools(br#"{"version":1,"tools":[{"name":"resource.list","description":"List","permission":"infra.read","inputSchema":{"type":"object","required":[]}},{"name":"workspace.create","description":"Create","permission":"workspace.manage","inputSchema":{"type":"object","required":["idempotency_key","max_cost","name"]}}]}"#).unwrap();
        assert!(!parsed_infra[0].mutates_remote_state && parsed_infra[0].input_schema.is_some() && parsed_infra[1].mutates_remote_state);

        let tmp = tempfile::tempdir().unwrap();
        let node_path = tmp.path().join("runtime-packs/orbio_incognito").join(if cfg!(windows) { "node.exe" } else { "node" });
        let script_path = tmp.path().join("runtime-packs/orbio_incognito/worker/src/worker.mjs");
        fs::create_dir_all(script_path.parent().unwrap()).unwrap();
        fs::write(&node_path, b"bin").unwrap();
        fs::write(&script_path, b"// worker").unwrap();
        let (found_node, found_script) = locate_incognito_worker(tmp.path());
        assert_eq!((found_node.as_deref(), found_script.as_deref()), (Some(node_path.as_path()), Some(script_path.as_path())));
    }

    #[tokio::test]
    async fn oauth_revoked_missing_refresh_token_and_loopback_favicon_skip() {
        let base = spawn_router(Router::new()
            .route("/api/oauth/token", post(|body: String| async move {
                if body.contains("grant_type=authorization_code") {
                    let ref_tok = if body.contains("code=c_rev") { "ref_revoked" } else { "ref_1" };
                    return (axum::http::StatusCode::OK, axum::Json(json!({"access_token": "acc_1", "refresh_token": ref_tok, "expires_in": 60, "scope": "balance inference tools social infra"})));
                }
                if body.contains("refresh_token=ref_1") {
                    return (axum::http::StatusCode::OK, axum::Json(json!({ "access_token": "acc_2", "expires_in": 3600 })));
                }
                (axum::http::StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "invalid_grant", "error_description": "revoked" })))
            }))
            .route("/api/v1/key", get(|| async { axum::Json(json!({"balance_usd": 5.0})) }))
            .route("/api/oauth/revoke", post(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }))
        ).await;

        let dir = tempfile::tempdir().unwrap();
        let oauth = OrbioOAuthManager::with_endpoints(dir.path().to_path_buf(), base.clone(), format!("{base}/api/v1"));
        let now = Utc::now();
        let later = now + chrono::Duration::seconds(120);

        connect_oauth(&oauth, "c1", &base, now).await;
        assert!(matches!(oauth.access_token(SecurityProfile::PrivateCloud, false, later).await, Err(OrbioError::RefreshUncertain(_))));

        connect_oauth(&oauth, "c_rev", &base, now).await;
        assert!(matches!(oauth.access_token(SecurityProfile::PrivateCloud, false, later).await, Err(OrbioError::OAuthFailed(_))));
        assert_eq!(oauth.status(SecurityProfile::PrivateCloud).state, super::super::OrbioConnectionState::Revoked);

        let svc_a = OrbioService::shared(dir.path().to_path_buf());
        svc_a.set_tor_socks_proxy(Some("socks5h://127.0.0.1:9050".into()));
        let svc_b = OrbioService::shared(dir.path().to_path_buf());
        assert!(Arc::ptr_eq(&svc_a, &svc_b) && svc_b.broker().tor_qualified());
        svc_b.set_tor_socks_proxy(None);
        assert!(!svc_a.broker().tor_qualified());

        connect_oauth(&oauth, "c2", &base, now).await;
        assert!(!oauth.revoke_upstream(SecurityProfile::PrivateCloud, false).await.unwrap(), "HTTP 500 from /api/oauth/revoke must report false");
        assert_eq!(oauth.status(SecurityProfile::PrivateCloud).state, super::super::OrbioConnectionState::Disconnected);

        let cb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cb_addr = cb_listener.local_addr().unwrap();
        let wait_task = tokio::spawn(async move { OrbioOAuthManager::await_loopback_callback_on(cb_listener, std::time::Duration::from_secs(5)).await });
        let client = reqwest::Client::new();
        assert_eq!(client.get(format!("http://{cb_addr}/favicon.ico")).send().await.unwrap().status().as_u16(), 404);
        assert_eq!(client.get(format!("http://{cb_addr}/oauth/orbio/callback?code=abc&state=st1&iss=https%3A%2F%2Fwww.orbio.so")).send().await.unwrap().status().as_u16(), 200);
        let (code, state, iss) = wait_task.await.unwrap().unwrap();
        assert_eq!((code.as_str(), state.as_str(), iss.as_deref()), ("abc", "st1", Some("https://www.orbio.so")));
    }

    #[tokio::test]
    async fn tools_and_infra_inject_body_max_cost_idempotency_key_and_settle_reported_cost() {
        let (seen_tool_body, seen_infra_body) = (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
        let (tb, ib) = (seen_tool_body.clone(), seen_infra_body.clone());
        let base = spawn_router(Router::new()
            .route("/api/oauth/token", post(|| async { axum::Json(json!({"access_token": "acc_live", "refresh_token": "ref_live", "expires_in": 3600, "scope": "balance inference tools social infra"})) }))
            .route("/api/v1/key", get(|| async { axum::Json(json!({"balance_usd": 20.0})) }))
            .route("/api/v1/tools/web.search", post(move |axum::Json(b): axum::Json<Value>| { *tb.lock().unwrap() = Some(b); async { axum::Json(json!({"result": {"hits": 3}, "charged_credits": "0.004200"})) } }))
            .route("/api/v1/infra/tools/workspace.create", post(move |axum::Json(b): axum::Json<Value>| { *ib.lock().unwrap() = Some(b); async { axum::Json(json!({"result": {"id": "ws_1"}, "cost_usd": "0.012500"})) } }))
        ).await;

        let dir = tempfile::tempdir().unwrap();
        let api_base = format!("{base}/api/v1");
        let oauth = OrbioOAuthManager::with_endpoints(dir.path().to_path_buf(), base.clone(), api_base.clone());
        connect_oauth(&oauth, "c", &base, Utc::now()).await;

        let broker = OrbioNetworkBroker::with_test_origins(Some(base), None);
        let (mut ledger, journal, policy) = (SpendLedger::in_memory(), Mutex::new(OperationJournal::in_memory()), SpendPolicy::enabled_defaults());

        let tool_res = tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, Some(&api_base), &tool_req("web.search", json!({"query": "cloak"}), Some(50_000), Some("idem-tool-1")), &policy, &mut ledger).await.unwrap();
        assert_eq!((tool_res.cost_status, &seen_tool_body.lock().unwrap().as_ref().unwrap()["max_cost"]), (CostStatus::Settled, &json!("0.050000")));

        let infra_res = infra::call_infra_tool(SecurityProfile::PrivateCloud, &oauth, &broker, Some(&api_base), &infra_req("workspace.create", json!({"name": "sbx"}), Some(250_000), Some("idem-infra-1"), true), &journal, &policy, &mut ledger).await.unwrap();
        let ib_val = seen_infra_body.lock().unwrap().clone().unwrap();
        assert_eq!((infra_res.cost_status, &ib_val["idempotency_key"], &ib_val["max_cost"], ledger.snapshot(Utc::now()).spent_today_micro_usd), (CostStatus::Settled, &json!("idem-infra-1"), &json!("0.250000"), 16_700));

        let nested_api = format!("{api_base}/api/v1");
        let bypass_tool = tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, Some(&nested_api), &tool_req("web.search", json!({"query": "cloak", "max_cost": "50.000000"}), None, Some("idem-bypass-1")), &policy, &mut ledger).await;
        assert!(matches!(bypass_tool, Err(OrbioError::BudgetRejected(_))), "body max_cost bypassed SpendPolicy: {bypass_tool:?}");

        let bad_args = tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, Some(&nested_api), &tool_req("web.search", json!(["not", "an", "object"]), None, None), &policy, &mut ledger).await;
        assert!(matches!(bad_args, Err(OrbioError::BrokerBlocked(_))));

        let conflict_infra = infra::call_infra_tool(SecurityProfile::PrivateCloud, &oauth, &broker, Some(&nested_api), &infra_req("workspace.create", json!({"name": "sbx", "idempotency_key": "body-key"}), Some(250_000), Some("req-key"), true), &journal, &policy, &mut ledger).await;
        assert!(matches!(conflict_infra, Err(OrbioError::BrokerBlocked(_))));
    }

    #[tokio::test]
    async fn tools_and_infra_enforce_scopes_and_explicit_consent() {
        let dir = tempfile::tempdir().unwrap();
        let (oauth, broker, mut ledger, journal, policy) = (OrbioOAuthManager::new(dir.path().to_path_buf()), OrbioNetworkBroker::new(None), SpendLedger::in_memory(), Mutex::new(OperationJournal::in_memory()), SpendPolicy::enabled_defaults());
        for req in [tool_req("social.post", json!({"text": "hello"}), Some(10_000), None), tool_req("social.accounts", json!({}), Some(0), None)] {
            assert!(matches!(tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &req, &policy, &mut ledger).await, Err(OrbioError::ScopeRequired(s)) if s == "social"));
        }
        assert!(matches!(infra::call_infra_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &infra_req("workspace.create", json!({"provider": "e2b"}), Some(100_000), None, false), &journal, &policy, &mut ledger).await, Err(OrbioError::ScopeRequired(s)) if s == "infra"));
    }

    #[tokio::test]
    async fn sandboxed_incognito_worker_runs_under_zero_network_containment() {
        let worker_script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../workers/orbio-incognito/src/worker.mjs");
        if !worker_script.is_file() { return; }
        let dir = tempfile::tempdir().unwrap();
        let Some(node_bin) = locate_incognito_worker(dir.path()).0 else { return; };

        #[cfg(target_os = "linux")]
        if crate::linux_sandbox::probe_linux_sandbox_capabilities().unprivileged_userns_allowed != Some(true) { return; }
        let mut worker = SandboxedOrbioWorker::spawn(&node_bin, &worker_script, dir.path().join("orbio-sandbox-test.log")).expect("sandboxed worker should spawn cleanly under zero-network sandbox");
        let pong = worker.call(SecurityProfile::PrivateCloud, "ping", json!({}), &OrbioNetworkBroker::new(None), None, false, |_| {}).await.expect("sandboxed worker ping must succeed");
        assert_eq!((&pong["ok"], &pong["fetchPatched"], &pong["packageVersion"]), (&json!(true), &json!(true), &json!("0.1.0-alpha.9")));
    }

    #[tokio::test]
    async fn complete_oauth_tor_preflight_failure_preserves_pending_pkce_state() {
        let dir = tempfile::tempdir().unwrap();
        let oauth = OrbioOAuthManager::with_broker(dir.path().to_path_buf(), OrbioNetworkBroker::new(None));
        let now = Utc::now();
        let pending = oauth.start_oauth(SecurityProfile::PrivateCloud, "cloak://oauth/orbio/callback", &[], now).await.expect("start_oauth should succeed");
        let err = oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "test-code", Some("https://www.orbio.so"), true, now).await.expect_err("via_tor=true with no Tor proxy must fail closed");
        assert!(matches!(err, OrbioError::TorNotQualified(_)));
        let fresh_mgr = OrbioOAuthManager::with_broker(dir.path().to_path_buf(), OrbioNetworkBroker::new(None));
        for mgr in [&fresh_mgr, &oauth] {
            let e = mgr.complete_oauth(SecurityProfile::PrivateCloud, "wrong-state", "test-code", Some("https://www.orbio.so"), false, now).await.expect_err("wrong state should reject with CSRF mismatch");
            assert!(e.to_string().contains("state mismatch"), "unexpected error: {e}");
        }
    }
}
