//! Unified cross-platform [`OrbioService`] coordinating OAuth 2.1, attested Incognito
//! private text, 737-model Standard Gateway discovery, Hosted Tools, and Managed Infra.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::Notify;
use uuid::Uuid;

use super::{
    AMBIGUOUS_CHARGE_NOTICE, ORBIO_API_V1_BASE, OrbioAccountKeyInfo, OrbioConnectionStatus,
    OrbioError, OrbioGatewayModel, OrbioInfraCallRequest, OrbioInfraCallResult,
    OrbioInfraToolSpec, OrbioPendingOAuth, OrbioPrivateModel, OrbioPrivateTextRequest,
    OrbioPrivateTextResult, OrbioProgressStage, OrbioServingProvider, OrbioSpendSink,
    OrbioSuiteStatus, OrbioToolCallRequest, OrbioToolCallResult, OrbioToolSpec,
    OrbioVerificationOutcome, OrbioVerificationReceipt,
    broker::{ORBIO_BROKER_SENTINEL_TOKEN, OrbioNetworkBroker, WorkerHttpRequest},
    extract_reported_cost_micro_usd, infra,
    oauth::{OrbioOAuthManager, canonical_data_dir_key},
    policy, tools,
    worker::{SandboxedOrbioWorker, locate_incognito_worker},
};
use crate::{
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{
        SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote,
    },
    state::sha256,
    storage::write_owner_only_atomically,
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
    node_bin_override: Option<PathBuf>,
    worker_script_override: Option<PathBuf>,
    journal: Mutex<OperationJournal>,
    receipts: Mutex<Vec<OrbioVerificationReceipt>>,
    cancelled_ops: Arc<Mutex<BTreeSet<Uuid>>>,
    active_ops: Arc<Mutex<HashMap<Uuid, ActiveOpCancel>>>,
    #[allow(clippy::type_complexity)]
    private_model_rates: Arc<Mutex<HashMap<(OrbioServingProvider, String), (Option<f64>, Option<f64>)>>>,
    infra_mutates_cache: Arc<Mutex<HashMap<String, bool>>>,
}

impl OrbioService {
    /// Returns the single process-wide `OrbioService` authority for `data_dir` (keyed strictly by
    /// canonicalized `data_dir`, NEVER by Tor proxy URL, so OAuth refresh locks and pending PKCE
    /// state are never split across callers or Tor toggles).
    pub fn shared(data_dir: PathBuf) -> Arc<Self> {
        static SERVICES: OnceLock<Mutex<HashMap<PathBuf, Arc<OrbioService>>>> = OnceLock::new();
        let key = canonical_data_dir_key(&data_dir);
        let mut g = SERVICES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = g.get(&key) {
            return Arc::clone(existing);
        }
        let svc = Arc::new(Self::new(data_dir, None));
        g.insert(key, Arc::clone(&svc));
        svc
    }

    pub fn new(data_dir: PathBuf, tor_socks_proxy: Option<String>) -> Self {
        let receipts_path = data_dir.join(RECEIPTS_FILENAME);
        let loaded_receipts: Vec<OrbioVerificationReceipt> = fs::read(&receipts_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let journal = OperationJournal::open(data_dir.join(JOURNAL_FILENAME));
        let broker = OrbioNetworkBroker::new(tor_socks_proxy);
        let oauth = OrbioOAuthManager::with_broker(data_dir.clone(), broker.clone());
        Self {
            oauth,
            broker,
            api_v1_base: ORBIO_API_V1_BASE.to_string(),
            data_dir,
            node_bin_override: None,
            worker_script_override: None,
            journal: Mutex::new(journal),
            receipts: Mutex::new(loaded_receipts),
            cancelled_ops: Arc::new(Mutex::new(BTreeSet::new())),
            active_ops: Arc::new(Mutex::new(HashMap::new())),
            private_model_rates: Arc::new(Mutex::new(HashMap::new())),
            infra_mutates_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn set_tor_socks_proxy(&self, tor_socks_proxy: Option<String>) {
        self.broker.set_tor_socks_proxy(tor_socks_proxy);
    }

    pub fn with_worker_paths(mut self, node_bin: Option<PathBuf>, worker_script: Option<PathBuf>) -> Self {
        self.node_bin_override = node_bin;
        self.worker_script_override = worker_script;
        self
    }

    pub fn oauth(&self) -> &OrbioOAuthManager { &self.oauth }
    pub fn broker(&self) -> &OrbioNetworkBroker { &self.broker }

    fn resolved_worker_paths(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let (found_node, found_script) = locate_incognito_worker(&self.data_dir);
        (
            self.node_bin_override.clone().or(found_node),
            self.worker_script_override.clone().or(found_script),
        )
    }

    pub fn suite_status(&self, profile: SecurityProfile) -> OrbioSuiteStatus {
        let (node, script) = self.resolved_worker_paths();
        #[cfg(target_os = "windows")]
        let (worker_ready, worker_detail) = {
            let _ = (node, script);
            (
                false,
                "Orbio Incognito zero-network worker requires Windows AppContainer isolation (pending). Use Orbio Gateway on Windows."
                    .into(),
            )
        };
        #[cfg(not(target_os = "windows"))]
        let (worker_ready, worker_detail) = match (node, script) {
            (Some(n), Some(s)) => (true, format!("Pinned Node ({}) + worker ({})", n.display(), s.display())),
            (None, _) => (false, "Install Orbio Incognito runtime pack (Node >=22.15) to run attested private text.".into()),
            (_, None) => (false, "Pinned Orbio Incognito worker script not installed yet.".into()),
        };
        let unresolved_operations = self
            .journal
            .lock()
            .map(|j| {
                j.records()
                    .iter()
                    .filter(|r| r.state == OperationState::OutcomeUnknown || r.cost_status == CostStatus::CostPending)
                    .count()
            })
            .unwrap_or(0);
        OrbioSuiteStatus {
            connection: self.oauth.status(profile),
            incognito_worker_ready: worker_ready,
            incognito_worker_detail: worker_detail,
            tor_qualified: self.broker.tor_qualified(),
            recent_receipts: self.recent_receipts(),
            unresolved_operations,
        }
    }

    pub fn recent_receipts(&self) -> Vec<OrbioVerificationReceipt> {
        self.receipts.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn record_receipt(&self, receipt: OrbioVerificationReceipt) {
        if let Ok(mut g) = self.receipts.lock() {
            g.insert(0, receipt);
            g.truncate(MAX_STORED_RECEIPTS);
            if let Ok(bytes) = serde_json::to_vec_pretty(&*g) {
                let _ = write_owner_only_atomically(&self.data_dir.join(RECEIPTS_FILENAME), &bytes);
            }
        }
    }

    pub async fn start_oauth(
        &self,
        profile: SecurityProfile,
        redirect_uri: &str,
        extra_scopes: &[String],
    ) -> Result<OrbioPendingOAuth, OrbioError> {
        self.oauth.start_oauth(profile, redirect_uri, extra_scopes, Utc::now()).await
    }

    pub async fn complete_oauth(
        &self,
        profile: SecurityProfile,
        state: &str,
        code: &str,
        iss: Option<&str>,
        via_tor: bool,
    ) -> Result<OrbioConnectionStatus, OrbioError> {
        self.oauth
            .complete_oauth(profile, state, code, iss, via_tor, Utc::now())
            .await
    }

    pub async fn refresh_key_info(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<OrbioAccountKeyInfo, OrbioError> {
        self.oauth.refresh_key_info(profile, via_tor, Utc::now()).await
    }

    pub async fn disconnect_local(&self) -> Result<(), OrbioError> {
        self.oauth.disconnect_local().await
    }

    pub async fn revoke_upstream(&self, profile: SecurityProfile, via_tor: bool) -> Result<bool, OrbioError> {
        self.oauth.revoke_upstream(profile, via_tor).await
    }

    /// Executes an allowlisted Standard Cloud Gateway HTTP call (`GET /models`,
    /// `POST /chat/completions`, `POST /messages`) through Cloak's broker + Tor transport so
    /// native macOS/FFI callers never bypass Tor or handle raw OAuth Bearer tokens.
    pub async fn gateway_http(
        &self,
        profile: SecurityProfile,
        method: &str,
        suffix: &str,
        body: Option<&[u8]>,
        via_tor: bool,
    ) -> Result<Vec<u8>, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Gateway")));
        }
        let require_auth = !method.eq_ignore_ascii_case("GET");
        let token = match self.oauth.access_token(profile, via_tor, Utc::now()).await {
            Ok(t) => Some(t),
            Err(e) if require_auth => return Err(e),
            Err(_) => None,
        };
        let suffix = if suffix.starts_with('/') {
            suffix.to_string()
        } else {
            format!("/{suffix}")
        };
        let url = format!("{}{suffix}", self.api_v1_base.trim_end_matches('/'));
        let mut headers = BTreeMap::new();
        headers.insert("accept".into(), "application/json".into());
        if body.is_some() {
            headers.insert("content-type".into(), "application/json".into());
        }
        let req = WorkerHttpRequest {
            method: method.to_ascii_uppercase(),
            url,
            headers,
            body_base64: body.map(|b| BASE64.encode(b)),
        };
        let resp = self
            .broker
            .execute_worker_request(profile, &req, token.as_deref().map(String::as_str), via_tor)
            .await?;
        let bytes = BASE64.decode(&resp.body_base64).unwrap_or_default();
        if !(200..300).contains(&resp.status) {
            return Err(OrbioError::UpstreamError {
                status: resp.status,
                code: "orbio_gateway_http_error".into(),
                message: String::from_utf8_lossy(&bytes).into_owned(),
                retryable: resp.status >= 500,
            });
        }
        Ok(bytes)
    }

    pub fn active_operation_ids(&self) -> Vec<Uuid> {
        self.active_ops
            .lock()
            .map(|g| g.keys().copied().collect())
            .unwrap_or_default()
    }

    pub fn cancel_operation(&self, operation_id: Uuid) -> bool {
        if let Ok(mut set) = self.cancelled_ops.lock() {
            set.insert(operation_id);
        }
        if let Ok(active) = self.active_ops.lock()
            && let Some(handle) = active.get(&operation_id)
        {
            handle.cancelled.store(true, Ordering::SeqCst);
            handle.notify.notify_waiters();
            return true;
        }
        false
    }

    pub fn cancel_all_active(&self) -> usize {
        let handles: Vec<(Uuid, Arc<AtomicBool>, Arc<Notify>)> = self
            .active_ops
            .lock()
            .map(|g| {
                g.iter()
                    .map(|(id, h)| (*id, Arc::clone(&h.cancelled), Arc::clone(&h.notify)))
                    .collect()
            })
            .unwrap_or_default();
        if let Ok(mut set) = self.cancelled_ops.lock() {
            for (id, _, _) in &handles {
                set.insert(*id);
            }
        }
        for (_, flag, notify) in &handles {
            flag.store(true, Ordering::SeqCst);
            notify.notify_waiters();
        }
        handles.len()
    }

    /// Fetches Orbio's live attested Incognito model list (`GET /api/v1/incognito/models`).
    pub async fn list_private_models(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioPrivateModel>, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Incognito")));
        }
        let token = self.oauth.access_token(profile, via_tor, Utc::now()).await.ok();
        let req = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("{}/incognito/models", self.api_v1_base.trim_end_matches('/')),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        let resp = self
            .broker
            .execute_worker_request(profile, &req, token.as_deref().map(String::as_str), via_tor)
            .await?;
        let bytes = BASE64.decode(&resp.body_base64).unwrap_or_default();
        if !(200..300).contains(&resp.status) {
            return Err(OrbioError::UpstreamError {
                status: resp.status,
                code: "incognito_models_failed".into(),
                message: String::from_utf8_lossy(&bytes).into_owned(),
                retryable: resp.status >= 500,
            });
        }
        let models = parse_incognito_models(&bytes)?;
        if let Ok(mut cache) = self.private_model_rates.lock() {
            for m in &models {
                cache.insert((m.provider, m.id.clone()), (m.input_usd_per_mtok, m.output_usd_per_mtok));
            }
        }
        Ok(models)
    }

    /// Fetches Orbio's live 737-model Standard Gateway list (`GET /api/v1/models`).
    pub async fn list_gateway_models(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioGatewayModel>, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Gateway")));
        }
        let token = self.oauth.access_token(profile, via_tor, Utc::now()).await.ok();
        let req = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("{}/models", self.api_v1_base.trim_end_matches('/')),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        let resp = self
            .broker
            .execute_worker_request(profile, &req, token.as_deref().map(String::as_str), via_tor)
            .await?;
        let bytes = BASE64.decode(&resp.body_base64).unwrap_or_default();
        if !(200..300).contains(&resp.status) {
            return Err(OrbioError::UpstreamError {
                status: resp.status,
                code: "gateway_models_failed".into(),
                message: String::from_utf8_lossy(&bytes).into_owned(),
                retryable: resp.status >= 500,
            });
        }
        parse_gateway_models(&bytes)
    }

    /// Runs attested readiness check (`doctor`) against a serving provider + model inside the
    /// zero-network sandboxed Incognito worker.
    pub async fn doctor(
        &self,
        profile: SecurityProfile,
        provider: OrbioServingProvider,
        model: &str,
        via_tor: bool,
    ) -> Result<Value, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Incognito")));
        }
        let token = self.oauth.access_token(profile, via_tor, Utc::now()).await?;
        let (node_bin, worker_script) = self.resolved_worker_paths();
        let (Some(node_bin), Some(worker_script)) = (node_bin, worker_script) else {
            return Err(OrbioError::WorkerUnavailable(
                "Pinned Node runtime (>=22.15) or workers/orbio-incognito/src/worker.mjs not found.".into(),
            ));
        };
        let mut worker = SandboxedOrbioWorker::spawn(
            &node_bin,
            &worker_script,
            self.data_dir.join("orbio-worker-stderr.log"),
        )?;
        worker
            .call(
                profile,
                "doctor",
                json!({
                    "baseUrl": self.api_v1_base,
                    "provider": provider.as_str(),
                    "model": model,
                    "sentinelToken": ORBIO_BROKER_SENTINEL_TOKEN,
                }),
                &self.broker,
                Some(token.as_str()),
                via_tor,
                |_| {},
            )
            .await
    }

    /// Executes a verified Orbio Incognito private-text request:
    /// - Enforces `SecurityProfile::PrivateCloud`
    /// - Reserves against `SpendLedger` + persists pre-dispatch `OperationJournal`
    /// - Launches zero-network `SandboxedOrbioWorker` bridged via `OrbioNetworkBroker`
    /// - Transitions `OperationJournal` to `Accepted` upon `'enclave'` stage (point of no return)
    /// - Verifies provider trust scope + cryptographic receipt before releasing plaintext
    /// - On any failure after `'enclave'`, records `OutcomeUnknown` + `CostPending` + `"Answer unavailable. Charge status pending."`
    /// - NEVER silently falls back to `OrbioGateway`.
    pub async fn run_private_text<F>(
        &self,
        profile: SecurityProfile,
        req: &OrbioPrivateTextRequest,
        spend_policy: &SpendPolicy,
        spend_ledger: &mut SpendLedger,
        on_stage: F,
    ) -> Result<OrbioPrivateTextResult, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        let sink = Mutex::new(std::mem::replace(spend_ledger, SpendLedger::in_memory()));
        let res = self
            .run_private_text_with_sink(profile, req, spend_policy, &sink, on_stage)
            .await;
        *spend_ledger = sink.into_inner().unwrap_or_else(|e| e.into_inner());
        res
    }

    pub async fn run_private_text_with_sink<F>(
        &self,
        profile: SecurityProfile,
        req: &OrbioPrivateTextRequest,
        spend_policy: &SpendPolicy,
        spend_sink: &dyn OrbioSpendSink,
        mut on_stage: F,
    ) -> Result<OrbioPrivateTextResult, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Incognito")));
        }
        if req.prompt.trim().is_empty() {
            return Err(OrbioError::CapabilityUnsupported("empty prompt text".into()));
        }
        if req.model.trim().is_empty() {
            return Err(OrbioError::CapabilityUnsupported("empty model identifier".into()));
        }

        let (node_bin, worker_script) = self.resolved_worker_paths();
        let (Some(node_bin), Some(worker_script)) = (node_bin, worker_script) else {
            return Err(OrbioError::WorkerUnavailable(
                "Orbio Incognito runtime pack is not installed yet.".into(),
            ));
        };

        let now = Utc::now();
        let token = self.oauth.access_token(profile, req.via_tor, now).await?;
        let prompt_hash = hex::encode(sha256(req.prompt.as_bytes()));
        let est_micro = req.estimated_cost_micro_usd.unwrap_or(100_000);
        let idem_key = format!("orbio-incognito-{}", Uuid::new_v4());

        let quote = SpendQuote {
            idempotency_key: idem_key,
            app_id: match req.caller {
                crate::task_grant::GrantCaller::App(id) => Some(id),
                crate::task_grant::GrantCaller::NativeChat => None,
            },
            service: format!("orbio.incognito.{}", req.provider.as_str()),
            provider: "orbio_incognito".into(),
            recipient: None,
            network: None,
            expected_chain_id: None,
            asset: "Orbio USD".into(),
            max_micro_usd: est_micro,
            leaves_this_device: format!(
                "Encrypted prompt to {} ({}) via Orbio Incognito.",
                req.provider.display_name(),
                req.model
            ),
            funding_kind: SpendFundingKind::AccountCredit,
        };
        let reservation_id = match spend_sink.authorize(&quote, spend_policy, now) {
            SpendDecision::Approved { reservation_id } => reservation_id,
            SpendDecision::IdempotentReplay { .. } => {
                return Err(OrbioError::BudgetRejected("Duplicate request already settled.".into()));
            }
            SpendDecision::Rejected(rej) => return Err(OrbioError::BudgetRejected(rej.to_string())),
        };

        let op_rec = match self
            .journal
            .lock()
            .map_err(|_| OrbioError::WorkerUnavailable("journal lock poisoned".into()))
            .and_then(|mut j| {
                j.begin(req.grant_id, ProviderId::OrbioIncognito, Some(reservation_id), prompt_hash, now)
                    .map_err(|e| OrbioError::WorkerUnavailable(format!("journal begin failed: {e}")))
            }) {
            Ok(r) => r,
            Err(e) => {
                spend_sink.release(reservation_id, true);
                return Err(e);
            }
        };
        let journal_op_id = op_rec.operation_id;
        let cancel_op_id = req.operation_id.unwrap_or(journal_op_id);

        let reached_enclave_flag = Arc::new(AtomicBool::new(false));
        struct PrivateRunDropGuard<'a> {
            journal: &'a Mutex<OperationJournal>,
            spend_sink: &'a dyn OrbioSpendSink,
            journal_op_id: Uuid,
            reservation_id: Uuid,
            reached_enclave: Arc<AtomicBool>,
            armed: bool,
        }
        impl Drop for PrivateRunDropGuard<'_> {
            fn drop(&mut self) {
                if !self.armed { return; }
                if self.reached_enclave.load(Ordering::SeqCst) {
                    self.spend_sink.mark_ambiguous(self.reservation_id, Some(SpendCostSource::Unknown));
                    if let Ok(mut j) = self.journal.lock() {
                        let _ = j.transition(self.journal_op_id, OperationState::OutcomeUnknown, Some(CostStatus::CostPending), Utc::now());
                    }
                } else {
                    self.spend_sink.release(self.reservation_id, true);
                    if let Ok(mut j) = self.journal.lock() {
                        let _ = j.transition(self.journal_op_id, OperationState::Cancelled, None, Utc::now());
                    }
                }
            }
        }
        let mut run_drop_guard = PrivateRunDropGuard {
            journal: &self.journal,
            spend_sink,
            journal_op_id,
            reservation_id,
            reached_enclave: Arc::clone(&reached_enclave_flag),
            armed: true,
        };

        let pre_cancelled = self
            .cancelled_ops
            .lock()
            .map(|mut s| s.remove(&cancel_op_id) || s.remove(&journal_op_id))
            .unwrap_or(false);
        let cancel_flag = Arc::new(AtomicBool::new(pre_cancelled));
        let cancel_notify = Arc::new(Notify::new());
        if let Ok(mut active) = self.active_ops.lock() {
            active.insert(
                cancel_op_id,
                ActiveOpCancel {
                    cancelled: Arc::clone(&cancel_flag),
                    notify: Arc::clone(&cancel_notify),
                },
            );
            if journal_op_id != cancel_op_id {
                active.insert(
                    journal_op_id,
                    ActiveOpCancel {
                        cancelled: Arc::clone(&cancel_flag),
                        notify: Arc::clone(&cancel_notify),
                    },
                );
            }
        }
        struct ActiveOpGuard {
            active_ops: Arc<Mutex<HashMap<Uuid, ActiveOpCancel>>>,
            ids: [Uuid; 2],
        }
        impl Drop for ActiveOpGuard {
            fn drop(&mut self) {
                if let Ok(mut active) = self.active_ops.lock() {
                    active.remove(&self.ids[0]);
                    active.remove(&self.ids[1]);
                }
            }
        }
        let _active_guard = ActiveOpGuard {
            active_ops: Arc::clone(&self.active_ops),
            ids: [cancel_op_id, journal_op_id],
        };

        let mut worker = match SandboxedOrbioWorker::spawn(
            &node_bin,
            &worker_script,
            self.data_dir.join("orbio-worker-stderr.log"),
        ) {
            Ok(w) => w,
            Err(e) => {
                run_drop_guard.armed = false;
                spend_sink.release(reservation_id, true);
                if let Ok(mut j) = self.journal.lock() {
                    let _ = j.transition(journal_op_id, OperationState::Cancelled, None, Utc::now());
                }
                return Err(e);
            }
        };

        let mut reached_enclave = false;
        let call_res = worker
            .call_cancellable(
                profile,
                "private_text",
                json!({
                    "baseUrl": self.api_v1_base,
                    "provider": req.provider.as_str(),
                    "model": req.model,
                    "prompt": req.prompt,
                    "maxTokens": req.max_tokens,
                    "sentinelToken": ORBIO_BROKER_SENTINEL_TOKEN,
                }),
                &self.broker,
                Some(token.as_str()),
                req.via_tor,
                Some((cancel_flag.as_ref(), &cancel_notify)),
                |stage| {
                    if matches!(stage, OrbioProgressStage::Enclave | OrbioProgressStage::Verifying) {
                        reached_enclave = true;
                        reached_enclave_flag.store(true, Ordering::SeqCst);
                        if let Ok(mut j) = self.journal.lock() {
                            let _ = j.transition(
                                journal_op_id,
                                OperationState::Accepted,
                                Some(CostStatus::CostPending),
                                Utc::now(),
                            );
                        }
                    }
                    on_stage(stage);
                },
            )
            .await;

        let was_cancelled = cancel_flag.load(Ordering::SeqCst)
            || self
                .cancelled_ops
                .lock()
                .map(|mut s| s.remove(&cancel_op_id) || s.remove(&journal_op_id))
                .unwrap_or(false);

        run_drop_guard.armed = false;

        let raw = match call_res {
            Ok(val) if !was_cancelled => val,
            Ok(_) => {
                on_stage(OrbioProgressStage::OutcomeUnknown);
                return Err(self.handle_post_or_pre_failure(
                    journal_op_id,
                    reservation_id,
                    reached_enclave,
                    req.provider,
                    &req.model,
                    "Cancelled by user.",
                    spend_sink,
                ));
            }
            Err(err) => {
                if reached_enclave {
                    on_stage(OrbioProgressStage::OutcomeUnknown);
                    return Err(self.handle_post_or_pre_failure(
                        journal_op_id,
                        reservation_id,
                        true,
                        req.provider,
                        &req.model,
                        &err.to_string(),
                        spend_sink,
                    ));
                }
                spend_sink.release(reservation_id, true);
                if let Ok(mut j) = self.journal.lock() {
                    let _ = j.transition(journal_op_id, OperationState::Cancelled, None, Utc::now());
                }
                return Err(err);
            }
        };

        // Cryptographic evidence & scope verification BEFORE releasing answer text.
        let mut receipt = match policy::verify_worker_evidence_payload(journal_op_id, req.provider, &req.model, &raw) {
            Ok(r) => r,
            Err(verr) => {
                on_stage(OrbioProgressStage::OutcomeUnknown);
                return Err(self.handle_post_or_pre_failure(
                    journal_op_id,
                    reservation_id,
                    true,
                    req.provider,
                    &req.model,
                    &verr.to_string(),
                    spend_sink,
                ));
            }
        };

        let text = raw
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                self.handle_post_or_pre_failure(
                    journal_op_id,
                    reservation_id,
                    true,
                    req.provider,
                    &req.model,
                    "Verified payload missing answer text.",
                    spend_sink,
                )
            })?
            .to_string();
        let reasoning = raw.get("reasoning").and_then(Value::as_str).map(str::to_string);

        // Settle from actual reported cost when available, otherwise verified token usage × cached
        // per-Mtok model rates; never silently settle a hardcoded fallback estimate as real spend.
        let cost_status = if let Some(reported) = extract_reported_cost_micro_usd(&raw) {
            spend_sink.settle(
                reservation_id,
                reported,
                SpendCostSource::Reported,
                receipt.receipt_id.clone(),
            );
            CostStatus::Settled
        } else if let Some(computed) = self.estimate_token_cost_micro_usd(
            req.provider,
            &req.model,
            receipt.prompt_tokens,
            receipt.completion_tokens,
        ) {
            spend_sink.settle(
                reservation_id,
                computed,
                SpendCostSource::Estimated,
                receipt.receipt_id.clone(),
            );
            CostStatus::Estimated
        } else if let Some(explicit_est) = req.estimated_cost_micro_usd {
            spend_sink.settle(
                reservation_id,
                explicit_est,
                SpendCostSource::Estimated,
                receipt.receipt_id.clone(),
            );
            CostStatus::Estimated
        } else {
            spend_sink.mark_ambiguous(reservation_id, Some(SpendCostSource::Unknown));
            CostStatus::CostPending
        };
        receipt.cost_status = cost_status;

        if let Ok(mut j) = self.journal.lock() {
            let _ = j.transition(journal_op_id, OperationState::Completed, Some(cost_status), Utc::now());
        }
        self.record_receipt(receipt.clone());
        on_stage(OrbioProgressStage::Verified);

        Ok(OrbioPrivateTextResult {
            operation_id: cancel_op_id,
            provider: req.provider,
            model: req.model.clone(),
            text,
            reasoning,
            receipt,
        })
    }

    fn estimate_token_cost_micro_usd(
        &self,
        provider: OrbioServingProvider,
        model: &str,
        prompt_tokens: Option<u64>,
        completion_tokens: Option<u64>,
    ) -> Option<u64> {
        let (pt, ct) = match (prompt_tokens, completion_tokens) {
            (None, None) => return None,
            (p, c) => (p.unwrap_or(0), c.unwrap_or(0)),
        };
        let (in_mtok, out_mtok) = self
            .private_model_rates
            .lock()
            .ok()
            .and_then(|m| m.get(&(provider, model.to_string())).copied())?;
        let in_rate = in_mtok?;
        let out_rate = out_mtok.unwrap_or(in_rate);
        let usd = (pt as f64) * in_rate / 1_000_000.0 + (ct as f64) * out_rate / 1_000_000.0;
        if !usd.is_finite() || usd < 0.0 {
            return None;
        }
        Some((usd * 1_000_000.0).round() as u64)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_post_or_pre_failure(
        &self,
        op_id: Uuid,
        reservation_id: Uuid,
        reached_enclave: bool,
        provider: OrbioServingProvider,
        model: &str,
        detail: &str,
        spend_sink: &dyn OrbioSpendSink,
    ) -> OrbioError {
        if reached_enclave {
            if let Ok(mut j) = self.journal.lock() {
                let _ = j.transition(
                    op_id,
                    OperationState::OutcomeUnknown,
                    Some(CostStatus::CostPending),
                    Utc::now(),
                );
            }
            spend_sink.mark_ambiguous(reservation_id, None);
            self.record_receipt(OrbioVerificationReceipt {
                operation_id: op_id,
                receipt_id: None,
                serving_provider: provider,
                model: model.to_string(),
                protocol: provider.protocol_label().to_string(),
                outcome: OrbioVerificationOutcome::UnverifiedOutcomeUnknown,
                scope: policy::trust_scope_for(provider),
                attestation_checks: Vec::new(),
                receipt_checks: Vec::new(),
                prompt_tokens: None,
                completion_tokens: None,
                cost_status: CostStatus::CostPending,
                charge_notice: Some(AMBIGUOUS_CHARGE_NOTICE.to_string()),
                recorded_at: Utc::now(),
            });
            OrbioError::ChargeStatusPending {
                notice: AMBIGUOUS_CHARGE_NOTICE.to_string(),
                detail: detail.to_string(),
                operation_id: op_id,
            }
        } else {
            spend_sink.release(reservation_id, true);
            if let Ok(mut j) = self.journal.lock() {
                let _ = j.transition(op_id, OperationState::Cancelled, None, Utc::now());
            }
            OrbioError::VerificationFailed(detail.to_string())
        }
    }

    pub async fn list_tools(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioToolSpec>, OrbioError> {
        tools::list_tools(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), via_tor).await
    }

    pub async fn call_tool(
        &self,
        profile: SecurityProfile,
        req: &OrbioToolCallRequest,
        spend_policy: &SpendPolicy,
        spend_ledger: &mut SpendLedger,
    ) -> Result<OrbioToolCallResult, OrbioError> {
        tools::call_tool(
            profile,
            &self.oauth,
            &self.broker,
            Some(&self.api_v1_base),
            req,
            spend_policy,
            spend_ledger,
        )
        .await
    }

    pub async fn call_tool_with_sink(
        &self,
        profile: SecurityProfile,
        req: &OrbioToolCallRequest,
        spend_policy: &SpendPolicy,
        spend_sink: &dyn OrbioSpendSink,
    ) -> Result<OrbioToolCallResult, OrbioError> {
        tools::call_tool_with_sink(
            profile,
            &self.oauth,
            &self.broker,
            Some(&self.api_v1_base),
            req,
            spend_policy,
            spend_sink,
        )
        .await
    }

    pub async fn list_infra_tools(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioInfraToolSpec>, OrbioError> {
        let list = infra::list_infra_tools(
            profile,
            &self.oauth,
            &self.broker,
            Some(&self.api_v1_base),
            via_tor,
        )
        .await?;
        if let Ok(mut cache) = self.infra_mutates_cache.lock() {
            for item in &list {
                cache.insert(item.name.clone(), item.mutates_remote_state);
            }
        }
        Ok(list)
    }

    pub async fn call_infra_tool(
        &self,
        profile: SecurityProfile,
        req: &OrbioInfraCallRequest,
        spend_policy: &SpendPolicy,
        spend_ledger: &mut SpendLedger,
    ) -> Result<OrbioInfraCallResult, OrbioError> {
        let sink = Mutex::new(std::mem::replace(spend_ledger, SpendLedger::in_memory()));
        let res = self
            .call_infra_tool_with_sink(profile, req, spend_policy, &sink)
            .await;
        *spend_ledger = sink.into_inner().unwrap_or_else(|e| e.into_inner());
        res
    }

    pub async fn call_infra_tool_with_sink(
        &self,
        profile: SecurityProfile,
        req: &OrbioInfraCallRequest,
        spend_policy: &SpendPolicy,
        spend_sink: &dyn OrbioSpendSink,
    ) -> Result<OrbioInfraCallResult, OrbioError> {
        let cached_mutates = self
            .infra_mutates_cache
            .lock()
            .ok()
            .and_then(|c| c.get(req.tool_name.trim()).copied());
        infra::call_infra_tool_with_sink(
            profile,
            &self.oauth,
            &self.broker,
            Some(&self.api_v1_base),
            req,
            &self.journal,
            spend_policy,
            spend_sink,
            cached_mutates,
        )
        .await
    }
}

/// Converts Orbio's live per-token USD string/number (e.g. `"0.00000013"`) to USD per 1M tokens (`0.13`).
fn parse_per_token_to_mtok(pricing: Option<&serde_json::Map<String, Value>>, key: &str) -> Option<f64> {
    let per_tok = pricing
        .and_then(|p| p.get(key))
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
        .filter(|x| x.is_finite() && *x >= 0.0)?;
    Some(per_tok * 1_000_000.0)
}

pub fn parse_incognito_models(body: &[u8]) -> Result<Vec<OrbioPrivateModel>, OrbioError> {
    let v: Value = serde_json::from_slice(body).map_err(|e| OrbioError::UpstreamError {
        status: 502,
        code: "incognito_models_parse".into(),
        message: e.to_string(),
        retryable: false,
    })?;
    let items = v
        .get("data")
        .or_else(|| v.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
        let provider = item
            .get("provider")
            .or_else(|| item.get("confidential_provider"))
            .and_then(Value::as_str)
            .and_then(OrbioServingProvider::parse)
            .unwrap_or(OrbioServingProvider::Phala);
        let pricing = item.get("pricing").and_then(Value::as_object);
        out.push(OrbioPrivateModel {
            provider,
            id: id.to_string(),
            name: item.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
            context_length: item
                .get("context")
                .or_else(|| item.get("context_length"))
                .or_else(|| item.get("contextWindow"))
                .and_then(Value::as_u64),
            max_output_tokens: item
                .get("maxOutput")
                .or_else(|| item.get("max_output_tokens"))
                .and_then(Value::as_u64),
            input_usd_per_mtok: parse_per_token_to_mtok(pricing, "prompt")
                .or_else(|| parse_per_token_to_mtok(pricing, "input")),
            output_usd_per_mtok: parse_per_token_to_mtok(pricing, "completion")
                .or_else(|| parse_per_token_to_mtok(pricing, "output")),
        });
    }
    Ok(out)
}

pub fn parse_gateway_models(body: &[u8]) -> Result<Vec<OrbioGatewayModel>, OrbioError> {
    let v: Value = serde_json::from_slice(body).map_err(|e| OrbioError::UpstreamError {
        status: 502,
        code: "gateway_models_parse".into(),
        message: e.to_string(),
        retryable: false,
    })?;
    let items = v
        .get("data")
        .or_else(|| v.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
        let pricing = item.get("pricing").and_then(Value::as_object);
        let modalities: Vec<String> = item
            .get("architecture")
            .and_then(|a| a.get("input_modalities"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        out.push(OrbioGatewayModel {
            id: id.to_string(),
            name: item.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
            context_length: item
                .get("context_length")
                .or_else(|| item.get("context"))
                .and_then(Value::as_u64),
            supports_tools: item
                .get("supported_parameters")
                .and_then(Value::as_array)
                .is_none_or(|p| p.iter().any(|v| v.as_str() == Some("tools"))),
            supports_vision: modalities.iter().any(|m| m.eq_ignore_ascii_case("image")),
            input_usd_per_mtok: parse_per_token_to_mtok(pricing, "prompt")
                .or_else(|| parse_per_token_to_mtok(pricing, "input")),
            output_usd_per_mtok: parse_per_token_to_mtok(pricing, "completion")
                .or_else(|| parse_per_token_to_mtok(pricing, "output")),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::State, http::HeaderMap, routing::{get, post}};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn policy_enforces_incognito_capability_gate_and_distinct_provider_scopes() {
        // Streaming, tools, multi-role, and vision MUST fail closed before dispatch.
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"stream": true, "messages": [{"role": "user", "content": "hi"}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"tools": [{"type": "function"}], "messages": [{"role": "user", "content": "hi"}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"messages": [{"role": "system", "content": "sys"}, {"role": "user", "content": "hi"}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"messages": [{"role": "user", "content": [{"type": "image_url"}]}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        let (prompt, max_tok) = policy::validate_incognito_openai_compat_request(
            &json!({"messages": [{"role": "user", "content": "Explain TDX"}], "max_tokens": 512}),
        )
        .unwrap();
        assert_eq!((prompt.as_str(), max_tok), ("Explain TDX", Some(512)));

        // Provider trust scopes are distinct and strictly preserve keyCustodyAppraised = false.
        let phala = policy::trust_scope_for(OrbioServingProvider::Phala);
        let near = policy::trust_scope_for(OrbioServingProvider::Near);
        let orbio = policy::trust_scope_for(OrbioServingProvider::OrbioPrivate);
        assert_eq!(phala.upstream_evidence, "attested-gateway-assertion");
        assert_eq!(near.upstream_evidence, "model-enclave-signature");
        assert!(orbio.compose_pinned && !near.compose_pinned);
        assert!(!phala.key_custody_appraised && !near.key_custody_appraised && !orbio.key_custody_appraised);

        // Tampered or mismatched evidence fails closed.
        let bad = json!({"evidence": {"provider": "phala", "attestationChecks": ["ok"]}});
        assert!(matches!(
            policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "m", &bad),
            Err(OrbioError::VerificationFailed(_))
        ));
        let empty = json!({"evidence": {"provider": "near", "attestationChecks": []}});
        assert!(matches!(
            policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "m", &empty),
            Err(OrbioError::VerificationFailed(_))
        ));

        // Real @orbiodotso/incognito SDK object shapes (Phala TranscriptLine & NEAR NearCheck) MUST parse.
        let phala_sdk = json!({
            "receiptId": "rcpt_phala_1",
            "model": "deepseek/deepseek-v3.2",
            "usage": {"promptTokens": 120, "completionTokens": 45},
            "evidence": {
                "provider": "phala",
                "attestationChecks": [
                    {"id": "id-1", "section": "9.1(1)", "title": "Hardware quote", "status": "pass", "detail": "Intel TDX verified"},
                    {"id": "id-5", "section": "9.1(5)", "title": "Key custody", "status": "skip", "reason": "not appraised"}
                ],
                "receiptChecks": [
                    {"id": "receipt-1", "section": "9.3(1)", "title": "Receipt signature", "status": "pass"}
                ],
                "scope": {"upstreamEvidence": "attested-gateway-assertion", "composePinned": false, "keyCustodyAppraised": false}
            }
        });
        let phala_rcpt = policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Phala, "deepseek/deepseek-v3.2", &phala_sdk).unwrap();
        assert_eq!(phala_rcpt.attestation_checks.len(), 2);
        assert_eq!(phala_rcpt.receipt_checks.len(), 1);
        assert!(!phala_rcpt.scope.key_custody_appraised);

        let near_sdk = json!({
            "receiptId": "rcpt_near_1",
            "model": "deepseek-ai/DeepSeek-V4.1-Flash-1017",
            "evidence": {
                "provider": "near",
                "attestationChecks": [
                    {"id": "tdx_quote", "status": "pass", "detail": "UpToDate"},
                    {"id": "nvidia_gpu", "status": "pass"}
                ],
                "receiptChecks": [
                    {"id": "sig", "status": "pass"}
                ],
                "scope": {"upstreamEvidence": "model-enclave-signature", "composePinned": false, "keyCustodyAppraised": false}
            }
        });
        let near_rcpt = policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "deepseek-ai/DeepSeek-V4.1-Flash-1017", &near_sdk).unwrap();
        assert_eq!(near_rcpt.attestation_checks.len(), 2);

        // Any check object with status: "fail" MUST fail closed.
        let near_fail = json!({
            "evidence": {
                "provider": "near",
                "attestationChecks": [
                    {"id": "tdx_quote", "status": "pass"},
                    {"id": "nvidia_gpu", "status": "fail", "detail": "expired nonce"}
                ]
            }
        });
        assert!(matches!(
            policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "m", &near_fail),
            Err(OrbioError::VerificationFailed(_))
        ));
    }

    #[tokio::test]
    async fn broker_partitions_bearer_strictly_to_orbio_api_and_strips_on_collateral() {
        let seen_api_auth = Arc::new(Mutex::new(Option::<String>::None));
        let seen_col_auth = Arc::new(Mutex::new(Option::<String>::None));

        let api_auth_ref = seen_api_auth.clone();
        let api_app = Router::new().route(
            "/api/v1/incognito/models",
            get(move |headers: HeaderMap| {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
                *api_auth_ref.lock().unwrap() = auth;
                async { r#"{"data":[{"id":"deepseek/deepseek-v3.2","provider":"phala"}]}"# }
            }),
        );
        let col_auth_ref = seen_col_auth.clone();
        let col_app = Router::new().route(
            "/sgx/certification/v4/tcb",
            get(move |headers: HeaderMap| {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
                *col_auth_ref.lock().unwrap() = auth;
                async { "{}" }
            }),
        );

        let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_addr = api_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(api_listener, api_app).await.unwrap(); });

        let col_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let col_addr = col_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(col_listener, col_app).await.unwrap(); });

        let broker = OrbioNetworkBroker::with_test_origins(
            Some(format!("http://{api_addr}")),
            Some(format!("http://{col_addr}")),
        );

        // LocalOnly and AnonCloud MUST block every broker call.
        let req_api = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("http://{api_addr}/api/v1/incognito/models"),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::LocalOnly, &req_api, Some("tok-123"), false).await,
            Err(OrbioError::ProfileBlocked(_))
        ));
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::AnonCloud, &req_api, Some("tok-123"), false).await,
            Err(OrbioError::ProfileBlocked(_))
        ));

        // Tor requested without configured proxy MUST fail closed.
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::PrivateCloud, &req_api, Some("tok-123"), true).await,
            Err(OrbioError::TorNotQualified(_))
        ));

        // PrivateCloud injects Bearer on OrbioApi...
        let resp = broker
            .execute_worker_request(SecurityProfile::PrivateCloud, &req_api, Some("tok-123"), false)
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(seen_api_auth.lock().unwrap().as_deref(), Some("Bearer tok-123"));

        // ...and STRIPS Authorization even if the worker tried to pass one on AttestationCollateral!
        let mut hostile_headers = BTreeMap::new();
        hostile_headers.insert("authorization".into(), "Bearer leaked-attempt".into());
        let req_col = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("http://{col_addr}/sgx/certification/v4/tcb"),
            headers: hostile_headers,
            body_base64: None,
        };
        let col_resp = broker
            .execute_worker_request(SecurityProfile::PrivateCloud, &req_col, Some("tok-123"), false)
            .await
            .unwrap();
        assert_eq!(col_resp.status, 200);
        assert_eq!(*seen_col_auth.lock().unwrap(), None, "Bearer MUST NEVER reach collateral hosts");

        // Unallowlisted external host MUST fail closed.
        let evil = WorkerHttpRequest {
            method: "GET".into(),
            url: "https://evil.example/steal".into(),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::PrivateCloud, &evil, Some("tok-123"), false).await,
            Err(OrbioError::BrokerBlocked(_))
        ));
    }

    #[tokio::test]
    async fn oauth_single_refresh_authority_prevents_replay_and_recovers_safely() {
        #[derive(Clone)]
        struct MockState {
            refresh_calls: Arc<AtomicUsize>,
            fail_next_refresh: Arc<Mutex<bool>>,
        }
        let st = MockState {
            refresh_calls: Arc::new(AtomicUsize::new(0)),
            fail_next_refresh: Arc::new(Mutex::new(false)),
        };

        let app = Router::new()
            .route(
                "/api/oauth/token",
                post(|State(s): State<MockState>, body: String| async move {
                    if body.contains("grant_type=authorization_code") {
                        return (
                            axum::http::StatusCode::OK,
                            axum::Json(json!({
                                "access_token": "acc_v1",
                                "refresh_token": "ref_v1",
                                "expires_in": 60,
                                "scope": "balance inference tools infra"
                            })),
                        );
                    }
                    let n = s.refresh_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    if *s.fail_next_refresh.lock().unwrap() {
                        return (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(json!({"error": "server_error"})),
                        );
                    }
                    (
                        axum::http::StatusCode::OK,
                        axum::Json(json!({
                            "access_token": format!("acc_v{}", n + 1),
                            "refresh_token": format!("ref_v{}", n + 1),
                            "expires_in": 3600,
                            "scope": "balance inference tools infra"
                        })),
                    )
                }),
            )
            .route(
                "/api/v1/key",
                get(|| async {
                    axum::Json(json!({
                        "balance_usd": 14.50,
                        "usage_usd": 1.25,
                        "app": { "fee_bps": 50 },
                        "scopes": ["balance", "inference", "tools", "infra"]
                    }))
                }),
            )
            .route("/api/oauth/revoke", post(|| async { axum::http::StatusCode::OK }))
            .with_state(st.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let dir = tempfile::tempdir().unwrap();
        let base = format!("http://{addr}");
        let oauth = Arc::new(OrbioOAuthManager::with_endpoints(
            dir.path().to_path_buf(),
            base.clone(),
            format!("{base}/api/v1"),
        ));
        let now = Utc::now();

        // Restricted profile blocks start_oauth.
        assert!(matches!(
            oauth.start_oauth(SecurityProfile::LocalOnly, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await,
            Err(OrbioError::ProfileBlocked(_))
        ));
        // Unregistered redirect URI rejected.
        assert!(matches!(
            oauth.start_oauth(SecurityProfile::PrivateCloud, "https://evil.example/cb", &[], now).await,
            Err(OrbioError::OAuthFailed(_))
        ));

        let pending = oauth
            .start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now)
            .await
            .unwrap();
        // Wrong iss rejected; missing iss ALSO rejected per RFC 9207.
        assert!(matches!(
            oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", None, false, now).await,
            Err(OrbioError::OAuthFailed(_))
        ));
        assert!(matches!(
            oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some("https://evil.orbio.so"), false, now).await,
            Err(OrbioError::OAuthFailed(_))
        ));
        // Tor requested without configured proxy MUST fail closed without consuming pending challenge.
        assert!(matches!(
            oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some(&base), true, now).await,
            Err(OrbioError::TorNotQualified(_))
        ));

        // Re-start because Tor check occurred after consuming single-use pending challenge.
        let pending = oauth
            .start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now)
            .await
            .unwrap();
        let status = oauth
            .complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some(&base), false, now)
            .await
            .unwrap();
        assert_eq!(status.state, super::super::OrbioConnectionState::Connected);
        assert_eq!(status.key_info.as_ref().and_then(|k| k.app_fee_bps), Some(50));

        // Two concurrent callers requesting expired token (even via two separate manager handles
        // pointing at the same data_dir) MUST serialize to exactly ONE refresh call!
        let later = now + chrono::Duration::seconds(120);
        let o1 = oauth.clone();
        let o2 = Arc::new(OrbioOAuthManager::with_endpoints(
            dir.path().to_path_buf(),
            base.clone(),
            format!("{base}/api/v1"),
        ));
        let (t1, t2) = tokio::join!(
            o1.access_token(SecurityProfile::PrivateCloud, false, later),
            o2.access_token(SecurityProfile::PrivateCloud, false, later),
        );
        assert_eq!(t1.unwrap().as_str(), "acc_v2");
        assert_eq!(t2.unwrap().as_str(), "acc_v2");
        assert_eq!(st.refresh_calls.load(Ordering::SeqCst), 1, "concurrent refresh must execute exactly once");

        // Requesting expired token with via_tor=true and no Tor proxy fails closed BEFORE marking uncertain.
        let much_later = later + chrono::Duration::seconds(4000);
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, true, much_later).await,
            Err(OrbioError::TorNotQualified(_))
        ));
        assert_eq!(oauth.status(SecurityProfile::PrivateCloud).state, super::super::OrbioConnectionState::Connected);

        // Failed/uncertain refresh transitions to RefreshUncertain and blocks subsequent replays!
        *st.fail_next_refresh.lock().unwrap() = true;
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, false, much_later).await,
            Err(OrbioError::RefreshUncertain(_))
        ));
        let calls_after_fail = st.refresh_calls.load(Ordering::SeqCst);
        // Subsequent call MUST NOT hit /api/oauth/token again while RefreshUncertain!
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, false, much_later).await,
            Err(OrbioError::RefreshUncertain(_))
        ));
        assert_eq!(st.refresh_calls.load(Ordering::SeqCst), calls_after_fail);

        // Offline local disconnect works even under LocalOnly.
        oauth.disconnect_local().await.unwrap();
        assert_eq!(oauth.status(SecurityProfile::LocalOnly).state, super::super::OrbioConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn broker_allows_aci_receipts_and_query_encoded_slashes_but_blocks_path_traversal() {
        use super::super::broker::{OrbioBrokerClass, classify_url};

        // Phala ACI receipt & session endpoints MUST be allowlisted on api.orbio.so.
        let (_, cls1) = classify_url("https://api.orbio.so/api/v1/aci/receipts/rcpt_123", None, None).unwrap();
        assert_eq!(cls1, OrbioBrokerClass::OrbioApi);
        let (_, cls2) = classify_url("https://api.orbio.so/api/v1/aci/sessions/sess_456", None, None).unwrap();
        assert_eq!(cls2, OrbioBrokerClass::OrbioApi);

        // NEAR & Orbio-Private attestation URLs carry `%2F` in query params (`?model=org%2Fname`).
        let (_, cls3) = classify_url(
            "https://cloud-api.near.ai/v1/attestation/report?model=deepseek-ai%2FDeepSeek-V4.1-Flash-1017&nonce=abc",
            None,
            None,
        )
        .unwrap();
        assert_eq!(cls3, OrbioBrokerClass::AttestationCollateral);
        let (_, cls4) = classify_url(
            "https://api.orbio.so/api/v1/incognito/orbio/attestation?model=orbio%2Fdeepseek-v4.1-flash-uncensored&nonce=abc",
            None,
            None,
        )
        .unwrap();
        assert_eq!(cls4, OrbioBrokerClass::OrbioApi);

        // Traversal sequences in the PATH component MUST remain blocked.
        assert!(classify_url("https://api.orbio.so/api/v1/incognito/..%2Fadmin", None, None).is_err());
        assert!(classify_url("https://api.orbio.so/api/v1/%2e%2e/secret", None, None).is_err());
        assert!(classify_url("https://api.orbio.so/api/v1/incognito/foo%2fbar", None, None).is_err());
    }

    #[test]
    fn model_pricing_context_qualification_and_runtime_pack_discovery_match_live_schemas() {
        // Live /api/v1/incognito/models sample: per-token USD strings & `context` field.
        let inc_json = br#"{"data":[
            {"id":"phala/deepseek-v4.1-flash-1017-uncensored","provider":"phala","context":1048576,"maxOutput":262144,"pricing":{"prompt":"0.0000003","completion":"0.0000012"}},
            {"id":"orbio/deepseek-v4.1-flash-uncensored","provider":"orbio-private","context":262144,"maxOutput":24576,"pricing":{"prompt":"0.00000027","completion":"0.0000011"}}
        ]}"#;
        let inc = parse_incognito_models(inc_json).unwrap();
        assert_eq!(inc.len(), 2);
        assert_eq!(inc[0].context_length, Some(1_048_576));
        assert!((inc[0].input_usd_per_mtok.unwrap() - 0.30).abs() < 1e-6);
        assert!((inc[0].output_usd_per_mtok.unwrap() - 1.20).abs() < 1e-6);
        assert_eq!(
            super::super::qualified_incognito_model_id(inc[0].provider, &inc[0].id),
            "phala/deepseek-v4.1-flash-1017-uncensored"
        );
        assert_eq!(
            super::super::split_incognito_model_id("phala/deepseek-v4.1-flash-1017-uncensored"),
            (OrbioServingProvider::Phala, "phala/deepseek-v4.1-flash-1017-uncensored".into())
        );
        assert_eq!(
            super::super::split_incognito_model_id("orbio-private/orbio/deepseek-v4.1-flash-uncensored"),
            (OrbioServingProvider::OrbioPrivate, "orbio/deepseek-v4.1-flash-uncensored".into())
        );

        // Live /api/v1/models sample: per-token USD string `"0.00000013"` -> $0.13 / Mtok.
        let gw_json = br#"{"data":[{"id":"deepseek/deepseek-v3.2","context_length":163840,"pricing":{"prompt":"0.00000013","completion":"0.0000005"}}]}"#;
        let gw = parse_gateway_models(gw_json).unwrap();
        assert!((gw[0].input_usd_per_mtok.unwrap() - 0.13).abs() < 1e-6);
        assert!((gw[0].output_usd_per_mtok.unwrap() - 0.50).abs() < 1e-6);

        // Live /api/v1/tools sample: `price.credit_per_unit` + `social.accounts` scope.
        let tools_json = br#"{"object":"list","data":[
            {"name":"social.accounts","description":"List accounts","price":{"credit_per_unit":"0.000000"}},
            {"name":"social.instagram","description":"IG","price":{"credit_per_unit":"0.002530","credit_to_start":"0.006600"}}
        ]}"#;
        let parsed_tools = tools::parse_tools_list(tools_json).unwrap();
        assert!(parsed_tools[0].requires_social_scope && !parsed_tools[0].requires_publish_consent);
        assert_eq!(parsed_tools[1].estimated_cost_micro_usd, Some(9_130));

        // Live /api/v1/infra/tools sample: camelCase `inputSchema`, `permission`, singular `resource.list`.
        let infra_json = br#"{"version":1,"tools":[
            {"name":"resource.list","description":"List","permission":"infra.read","inputSchema":{"type":"object","required":[]}},
            {"name":"workspace.create","description":"Create","permission":"workspace.manage","inputSchema":{"type":"object","required":["idempotency_key","max_cost","name"]}}
        ]}"#;
        let parsed_infra = infra::parse_infra_tools(infra_json).unwrap();
        assert!(!parsed_infra[0].mutates_remote_state);
        assert!(parsed_infra[0].input_schema.is_some());
        assert!(parsed_infra[1].mutates_remote_state);

        // Packaged RuntimePack layout (`runtime-packs/orbio_incognito/...`) is discovered cleanly.
        let tmp = tempfile::tempdir().unwrap();
        let node_name = if cfg!(windows) { "node.exe" } else { "node" };
        let node_path = tmp.path().join("runtime-packs/orbio_incognito").join(node_name);
        let script_path = tmp.path().join("runtime-packs/orbio_incognito/worker/src/worker.mjs");
        fs::create_dir_all(script_path.parent().unwrap()).unwrap();
        fs::write(&node_path, b"bin").unwrap();
        fs::write(&script_path, b"// worker").unwrap();
        let (found_node, found_script) = locate_incognito_worker(tmp.path());
        assert_eq!(found_node.as_deref(), Some(node_path.as_path()));
        assert_eq!(found_script.as_deref(), Some(script_path.as_path()));
    }

    #[tokio::test]
    async fn oauth_revoked_missing_refresh_token_and_loopback_favicon_skip() {
        let app = Router::new()
            .route(
                "/api/oauth/token",
                post(|body: String| async move {
                    if body.contains("grant_type=authorization_code") {
                        let ref_tok = if body.contains("code=c_rev") { "ref_revoked" } else { "ref_1" };
                        return (
                            axum::http::StatusCode::OK,
                            axum::Json(json!({
                                "access_token": "acc_1",
                                "refresh_token": ref_tok,
                                "expires_in": 60,
                                "scope": "balance inference tools social infra"
                            })),
                        );
                    }
                    if body.contains("refresh_token=ref_1") {
                        // Omit refresh_token -> MUST fail closed instead of retaining consumed token.
                        return (
                            axum::http::StatusCode::OK,
                            axum::Json(json!({ "access_token": "acc_2", "expires_in": 3600 })),
                        );
                    }
                    (
                        axum::http::StatusCode::BAD_REQUEST,
                        axum::Json(json!({ "error": "invalid_grant", "error_description": "revoked" })),
                    )
                }),
            )
            .route("/api/v1/key", get(|| async { axum::Json(json!({"balance_usd": 5.0})) }))
            .route("/api/oauth/revoke", post(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let dir = tempfile::tempdir().unwrap();
        let base = format!("http://{addr}");
        let oauth = OrbioOAuthManager::with_endpoints(dir.path().to_path_buf(), base.clone(), format!("{base}/api/v1"));
        let now = Utc::now();

        let p = oauth.start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await.unwrap();
        oauth.complete_oauth(SecurityProfile::PrivateCloud, &p.state, "c1", Some(&base), false, now).await.unwrap();

        // Omitted replacement refresh_token MUST trigger RefreshUncertain.
        let later = now + chrono::Duration::seconds(120);
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, false, later).await,
            Err(OrbioError::RefreshUncertain(_))
        ));

        // HTTP 400 invalid_grant MUST transition to OrbioConnectionState::Revoked.
        let p_rev = oauth.start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await.unwrap();
        oauth.complete_oauth(SecurityProfile::PrivateCloud, &p_rev.state, "c_rev", Some(&base), false, now).await.unwrap();
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, false, later).await,
            Err(OrbioError::OAuthFailed(_))
        ));
        assert_eq!(oauth.status(SecurityProfile::PrivateCloud).state, super::super::OrbioConnectionState::Revoked);

        // Shared service authority MUST remain identical across Tor proxy toggles.
        let svc_a = OrbioService::shared(dir.path().to_path_buf());
        svc_a.set_tor_socks_proxy(Some("socks5h://127.0.0.1:9050".into()));
        let svc_b = OrbioService::shared(dir.path().to_path_buf());
        assert!(Arc::ptr_eq(&svc_a, &svc_b));
        assert!(svc_b.broker().tor_qualified());
        svc_b.set_tor_socks_proxy(None);
        assert!(!svc_a.broker().tor_qualified());

        // Reconnect and test HTTP 500 on revoke_upstream -> returns Ok(false) (NOT Ok(true)) & wipes local file.
        let p2 = oauth.start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await.unwrap();
        oauth.complete_oauth(SecurityProfile::PrivateCloud, &p2.state, "c2", Some(&base), false, now).await.unwrap();
        let revoked_ok = oauth.revoke_upstream(SecurityProfile::PrivateCloud, false).await.unwrap();
        assert!(!revoked_ok, "HTTP 500 from /api/oauth/revoke must report false");
        assert_eq!(oauth.status(SecurityProfile::PrivateCloud).state, super::super::OrbioConnectionState::Disconnected);

        // Loopback callback listener ignores /favicon.ico and delivers /oauth/orbio/callback.
        let cb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cb_addr = cb_listener.local_addr().unwrap();
        let wait_task = tokio::spawn(async move {
            OrbioOAuthManager::await_loopback_callback_on(cb_listener, std::time::Duration::from_secs(5)).await
        });
        let client = reqwest::Client::new();
        let fav = client.get(format!("http://{cb_addr}/favicon.ico")).send().await.unwrap();
        assert_eq!(fav.status().as_u16(), 404);
        let cb = client
            .get(format!("http://{cb_addr}/oauth/orbio/callback?code=abc&state=st1&iss=https%3A%2F%2Fwww.orbio.so"))
            .send()
            .await
            .unwrap();
        assert_eq!(cb.status().as_u16(), 200);
        let (code, state, iss) = wait_task.await.unwrap().unwrap();
        assert_eq!((code.as_str(), state.as_str(), iss.as_deref()), ("abc", "st1", Some("https://www.orbio.so")));
    }

    #[tokio::test]
    async fn tools_and_infra_inject_body_max_cost_idempotency_key_and_settle_reported_cost() {
        let seen_tool_body = Arc::new(Mutex::new(Option::<Value>::None));
        let seen_infra_body = Arc::new(Mutex::new(Option::<Value>::None));
        let tb = seen_tool_body.clone();
        let ib = seen_infra_body.clone();

        let app = Router::new()
            .route(
                "/api/oauth/token",
                post(|| async {
                    axum::Json(json!({
                        "access_token": "acc_live",
                        "refresh_token": "ref_live",
                        "expires_in": 3600,
                        "scope": "balance inference tools social infra"
                    }))
                }),
            )
            .route("/api/v1/key", get(|| async { axum::Json(json!({"balance_usd": 20.0})) }))
            .route(
                "/api/v1/tools/web.search",
                post(move |axum::Json(body): axum::Json<Value>| {
                    *tb.lock().unwrap() = Some(body);
                    async { axum::Json(json!({"result": {"hits": 3}, "charged_credits": "0.004200"})) }
                }),
            )
            .route(
                "/api/v1/infra/tools/workspace.create",
                post(move |axum::Json(body): axum::Json<Value>| {
                    *ib.lock().unwrap() = Some(body);
                    async { axum::Json(json!({"result": {"id": "ws_1"}, "cost_usd": "0.012500"})) }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let dir = tempfile::tempdir().unwrap();
        let base = format!("http://{addr}");
        let api_base = format!("{base}/api/v1");
        let oauth = OrbioOAuthManager::with_endpoints(dir.path().to_path_buf(), base.clone(), api_base.clone());
        let now = Utc::now();
        let p = oauth.start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await.unwrap();
        oauth.complete_oauth(SecurityProfile::PrivateCloud, &p.state, "c", Some(&base), false, now).await.unwrap();

        let broker = OrbioNetworkBroker::with_test_origins(Some(base.clone()), None);
        let mut ledger = SpendLedger::in_memory();
        let journal = Mutex::new(OperationJournal::in_memory());
        let policy = SpendPolicy::enabled_defaults();

        let tool_res = tools::call_tool(
            SecurityProfile::PrivateCloud,
            &oauth,
            &broker,
            Some(&api_base),
            &OrbioToolCallRequest {
                tool_name: "web.search".into(),
                arguments: json!({"query": "cloak"}),
                publish_confirmed: false,
                max_cost_micro_usd: Some(50_000),
                idempotency_key: Some("idem-tool-1".into()),
                via_tor: false,
            },
            &policy,
            &mut ledger,
        )
        .await
        .unwrap();
        assert_eq!(tool_res.cost_status, CostStatus::Settled);
        let tb_val = seen_tool_body.lock().unwrap().clone().unwrap();
        assert_eq!(tb_val["max_cost"], json!("0.050000"));

        let infra_res = infra::call_infra_tool(
            SecurityProfile::PrivateCloud,
            &oauth,
            &broker,
            Some(&api_base),
            &OrbioInfraCallRequest {
                tool_name: "workspace.create".into(),
                arguments: json!({"name": "sbx"}),
                idempotency_key: Some("idem-infra-1".into()),
                max_cost_micro_usd: Some(250_000),
                expiry_deletion_accepted: true,
                non_abortable_accepted: true,
                via_tor: false,
            },
            &journal,
            &policy,
            &mut ledger,
        )
        .await
        .unwrap();
        assert_eq!(infra_res.cost_status, CostStatus::Settled);
        let ib_val = seen_infra_body.lock().unwrap().clone().unwrap();
        assert_eq!(ib_val["idempotency_key"], json!("idem-infra-1"));
        assert_eq!(ib_val["max_cost"], json!("0.250000"));

        // Verify SpendLedger settled actual reported amounts (4_200 + 12_500 = 16_700), NOT 50_000 + 250_000!
        let snap = ledger.snapshot(Utc::now());
        assert_eq!(snap.spent_today_micro_usd, 16_700);

        // Regression: body-supplied `max_cost` cannot bypass SpendPolicy per-call cap ($0.50 default).
        let bypass_tool = tools::call_tool(
            SecurityProfile::PrivateCloud,
            &oauth,
            &broker,
            Some(&format!("{api_base}/api/v1")),
            &OrbioToolCallRequest {
                tool_name: "web.search".into(),
                arguments: json!({"query": "cloak", "max_cost": "50.000000"}),
                publish_confirmed: false,
                max_cost_micro_usd: None,
                idempotency_key: Some("idem-bypass-1".into()),
                via_tor: false,
            },
            &policy,
            &mut ledger,
        )
        .await;
        assert!(matches!(bypass_tool, Err(OrbioError::BudgetRejected(_))), "body max_cost bypassed SpendPolicy: {bypass_tool:?}");

        // Regression: non-object arguments and conflicting infra idempotency_key are rejected.
        let bad_args = tools::call_tool(
            SecurityProfile::PrivateCloud,
            &oauth,
            &broker,
            Some(&format!("{api_base}/api/v1")),
            &OrbioToolCallRequest {
                tool_name: "web.search".into(),
                arguments: json!(["not", "an", "object"]),
                publish_confirmed: false,
                max_cost_micro_usd: None,
                idempotency_key: None,
                via_tor: false,
            },
            &policy,
            &mut ledger,
        )
        .await;
        assert!(matches!(bad_args, Err(OrbioError::BrokerBlocked(_))));

        let conflict_infra = infra::call_infra_tool(
            SecurityProfile::PrivateCloud,
            &oauth,
            &broker,
            Some(&format!("{api_base}/api/v1")),
            &OrbioInfraCallRequest {
                tool_name: "workspace.create".into(),
                arguments: json!({"name": "sbx", "idempotency_key": "body-key"}),
                idempotency_key: Some("req-key".into()),
                max_cost_micro_usd: Some(250_000),
                expiry_deletion_accepted: true,
                non_abortable_accepted: true,
                via_tor: false,
            },
            &journal,
            &policy,
            &mut ledger,
        )
        .await;
        assert!(matches!(conflict_infra, Err(OrbioError::BrokerBlocked(_))));
    }

    #[tokio::test]
    async fn tools_and_infra_enforce_scopes_and_explicit_consent() {
        let dir = tempfile::tempdir().unwrap();
        let oauth = OrbioOAuthManager::new(dir.path().to_path_buf());
        let broker = OrbioNetworkBroker::new(None);
        let mut ledger = SpendLedger::in_memory();
        let journal = Mutex::new(OperationJournal::in_memory());
        let policy = SpendPolicy::enabled_defaults();

        // Missing tools/social scope fails closed — including `social.accounts` (read-only social tool).
        let pub_req = OrbioToolCallRequest {
            tool_name: "social.post".into(),
            arguments: json!({"text": "hello"}),
            publish_confirmed: false,
            max_cost_micro_usd: Some(10_000),
            idempotency_key: None,
            via_tor: false,
        };
        assert!(matches!(
            tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &pub_req, &policy, &mut ledger).await,
            Err(OrbioError::ScopeRequired(s)) if s == "social"
        ));
        let acc_req = OrbioToolCallRequest {
            tool_name: "social.accounts".into(),
            arguments: json!({}),
            publish_confirmed: false,
            max_cost_micro_usd: Some(0),
            idempotency_key: None,
            via_tor: false,
        };
        assert!(matches!(
            tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &acc_req, &policy, &mut ledger).await,
            Err(OrbioError::ScopeRequired(s)) if s == "social"
        ));

        // Missing infra scope fails closed.
        let infra_req = OrbioInfraCallRequest {
            tool_name: "workspace.create".into(),
            arguments: json!({"provider": "e2b"}),
            idempotency_key: None,
            max_cost_micro_usd: Some(100_000),
            expiry_deletion_accepted: false,
            non_abortable_accepted: false,
            via_tor: false,
        };
        assert!(matches!(
            infra::call_infra_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &infra_req, &journal, &policy, &mut ledger).await,
            Err(OrbioError::ScopeRequired(s)) if s == "infra"
        ));
    }

    #[tokio::test]
    async fn sandboxed_incognito_worker_runs_under_zero_network_containment() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let worker_script = manifest_dir.join("../../../workers/orbio-incognito/src/worker.mjs");
        if !worker_script.is_file() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (node_opt, _) = locate_incognito_worker(dir.path());
        let Some(node_bin) = node_opt else { return; };

        #[cfg(target_os = "windows")]
        {
            match SandboxedOrbioWorker::spawn(
                &node_bin,
                &worker_script,
                dir.path().join("orbio-sandbox-test.log"),
            ) {
                Err(OrbioError::WorkerUnavailable(_)) => return,
                Err(err) => panic!("expected WorkerUnavailable on Windows, got {err:?}"),
                Ok(_) => panic!("Windows must fail closed until AppContainer isolation ships"),
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            #[cfg(target_os = "linux")]
            if crate::linux_sandbox::probe_linux_sandbox_capabilities().unprivileged_userns_allowed != Some(true) {
                return;
            }
            let mut worker = SandboxedOrbioWorker::spawn(
                &node_bin,
                &worker_script,
                dir.path().join("orbio-sandbox-test.log"),
            )
            .expect("sandboxed worker should spawn cleanly under zero-network sandbox");
            let broker = OrbioNetworkBroker::new(None);
            let pong = worker
                .call(SecurityProfile::PrivateCloud, "ping", json!({}), &broker, None, false, |_| {})
                .await
                .expect("sandboxed worker ping must succeed");
            assert_eq!(pong["ok"], json!(true));
            assert_eq!(pong["fetchPatched"], json!(true));
            assert_eq!(pong["packageVersion"], json!("0.1.0-alpha.9"));
        }
    }

    #[tokio::test]
    async fn complete_oauth_tor_preflight_failure_preserves_pending_pkce_state() {
        let dir = tempfile::tempdir().unwrap();
        let broker = OrbioNetworkBroker::new(None);
        let oauth = OrbioOAuthManager::with_broker(dir.path().to_path_buf(), broker);
        let now = Utc::now();
        let pending = oauth
            .start_oauth(SecurityProfile::PrivateCloud, "cloak://oauth/orbio/callback", &[], now)
            .await
            .expect("start_oauth should succeed");
        let err = oauth
            .complete_oauth(
                SecurityProfile::PrivateCloud,
                &pending.state,
                "test-code",
                Some("https://www.orbio.so"),
                true,
                now,
            )
            .await
            .expect_err("via_tor=true with no Tor proxy must fail closed");
        assert!(matches!(err, OrbioError::TorNotQualified(_)));
        // Pending PKCE state must also survive process restart via the sealed disk fallback.
        let fresh_mgr = OrbioOAuthManager::with_broker(dir.path().to_path_buf(), OrbioNetworkBroker::new(None));
        let restart_err = fresh_mgr.complete_oauth(SecurityProfile::PrivateCloud, "wrong-state", "test-code", Some("https://www.orbio.so"), false, now).await.expect_err("wrong state should report state mismatch rather than missing session");
        assert!(restart_err.to_string().contains("state mismatch"), "expected state mismatch after restart, got: {restart_err}");
        // Pending PKCE state must still be intact (not burned by local Tor preflight failure):
        // passing a mismatched state proves the challenge is still active rather than "No active sign-in session".
        let err2 = oauth
            .complete_oauth(
                SecurityProfile::PrivateCloud,
                "wrong-state",
                "test-code",
                Some("https://www.orbio.so"),
                false,
                now,
            )
            .await
            .expect_err("wrong state should reject with CSRF mismatch");
        assert!(err2.to_string().contains("state mismatch"), "unexpected error: {err2}");
    }
}
