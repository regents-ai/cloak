use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use chrono::Utc;
use cloak_core::{
    ActivityEntryDto, CloakConfig, ConnectedAppDto, ConnectedAppPolicy, ConnectedAppRecord,
    ContextPermissionScope, CreatedAppResponse, DoorConnectionCheck, DoorRoute, NeuralSpanDetector,
    PaymentNetworkId, PrivacyShield, PrivacyShieldError, RedactionMap, SmartPrivatePreset,
    SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote,
    SpendReceipt, SpendSnapshot, VenicePays, constant_time_eq, generate_app_api_key, hash_api_key,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;
use crate::anthropic::AnthropicBridge;
use crate::asked::{self, Asked, Memory};
use crate::cloud::venice_other_model;
use crate::context_api::{self, ContextBackend};
use crate::decisions::{DecisionEngine, DecisionRequest, SystemOneResponse};
use crate::error::DoorFailure;
use crate::failover::ProviderHealth;
use crate::hold::{self, Pricing};
use crate::local_server::{
    EvidenceSource, ExecutionRequirements, LocalLoopbackClient, LocalServerError,
    evaluate_target_candidates, extract_execution_requirements, is_loopback_url,
    parse_target_evidence_from_models_list,
};
use crate::provider_stream::StreamEvent;
use crate::responses::ResponsesBridge;
use crate::rewrite::RewriteStop;

pub const MAX_REQUEST_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ACTIVITY_ENTRIES: usize = 200;
const MODELS_CACHE_TTL: Duration = Duration::from_secs(60);
const BOUNDLESS_DEFAULT_MODEL: &str = "deepseek/deepseek-v4-flash-0731";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type Reworder = Arc<dyn Fn(Vec<String>) -> BoxFuture<'static, Result<Vec<String>, DoorFailure>> + Send + Sync>;

/// Per-request approval and evidence returned by the payment provider. Never sent as part of the prompt.
#[derive(Default)]
pub struct RequestPayment {
    pub reserved_micro_usd: u64,
    pub debit: Option<(String, u64)>,
}

pub trait UpstreamAdapter: Send + Sync {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    fn complete<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    /// Carry the amount approved for this request to adapters that sign a provider's quote.
    fn complete_reserved<'a>(
        &'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str, _payment: &'a mut RequestPayment,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.complete(route, body, identity)
    }
    fn complete_stream_reserved<'a>(
        &'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str, map: Option<RedactionMap>, _payment: &'a mut RequestPayment,
    ) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        self.complete_stream(route, body, identity, map)
    }
    /// Optional true incremental streaming path; defaults to converting `complete()` into events.
    fn complete_stream<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str, redaction_map: Option<RedactionMap>) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            let raw = self.complete(route, openai_body, identity).await?;
            crate::provider_stream::completion_stream(raw, route.destination_host(), None, redaction_map)
        })
    }
    fn embeddings<'a>(&'a self, route: DoorRoute, _openai_body: Vec<u8>) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "embeddings_unavailable",
                format!("Local embeddings are not available on route {}.", route.provider_name()),
            ))
        })
    }
}

pub struct LoopbackUpstreamAdapter { local_server_url: Mutex<Option<String>> }

impl LoopbackUpstreamAdapter {
    fn validate_loopback(url: &Option<String>) -> Result<(), LocalServerError> {
        if let Some(u) = url && !is_loopback_url(u) {
            return Err(LocalServerError::NonLoopbackRejected(u.clone()));
        }
        Ok(())
    }
    pub fn new(local_server_url: Option<String>) -> Result<Self, LocalServerError> {
        Self::validate_loopback(&local_server_url)?;
        Ok(Self { local_server_url: Mutex::new(local_server_url) })
    }
    pub fn set_local_server_url(&self, url: Option<String>) -> Result<(), LocalServerError> {
        Self::validate_loopback(&url)?;
        if let Ok(mut g) = self.local_server_url.lock() { *g = url; }
        Ok(())
    }
    fn route_unavailable(route: DoorRoute) -> DoorFailure {
        DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "route_unavailable", format!("{} cloud adapter is not attached to this Cloak Incognito instance.", route.provider_name()))
    }
    fn map_local_chat_err(err: LocalServerError) -> DoorFailure {
        match err {
            LocalServerError::ClientError { status, message } => DoorFailure::new(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), "local_request_error", message),
            other => DoorFailure::new(StatusCode::BAD_GATEWAY, "local_failed", other.to_string()),
        }
    }
    fn local_client(&self) -> Result<LocalLoopbackClient, DoorFailure> {
        let Some(url) = self.local_server_url.lock().ok().and_then(|g| g.clone()) else {
            return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "local_unavailable", "No local loopback AI server is configured (configure Ollama, LM Studio, or llama-server on 127.0.0.1)."));
        };
        LocalLoopbackClient::new(url).map_err(|err| match err {
            LocalServerError::NonLoopbackRejected(bad) => DoorFailure::new(StatusCode::FORBIDDEN, "non_loopback_rejected", format!("Refused non-loopback local server address '{bad}'.")),
            other => DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "local_unavailable", other.to_string()),
        })
    }
}

impl UpstreamAdapter for LoopbackUpstreamAdapter {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local_client()?.fetch_models().await
                    .map_err(|e| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "local_unavailable", e.to_string())),
                other => Err(Self::route_unavailable(other)),
            }
        })
    }
    fn complete<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local_client()?.with_local_identity(identity).chat_completions(&openai_body).await.map_err(Self::map_local_chat_err),
                other => Err(Self::route_unavailable(other)),
            }
        })
    }
    fn complete_stream<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str, redaction_map: Option<RedactionMap>) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            if route != DoorRoute::Local {
                return Err(Self::route_unavailable(route));
            }
            let client = self.local_client()?.with_local_identity(identity);
            let mut val: Value = serde_json::from_slice(&openai_body).unwrap_or_else(|_| json!({}));
            let model = val.get("model").and_then(Value::as_str).map(str::to_string);
            if let Some(o) = val.as_object_mut() { o.insert("stream".into(), Value::Bool(true)); }
            let stream_body = serde_json::to_vec(&val).unwrap_or(openai_body);
            let mut resp = client.post_chat(&stream_body).await.map_err(Self::map_local_chat_err)?;
            if !crate::local_server::is_event_stream(&resp) {
                let raw = resp.bytes().await.map_err(|_| DoorFailure::invalid_upstream())?;
                return crate::provider_stream::completion_stream(raw.to_vec(), "127.0.0.1", model, redaction_map);
            }
            let (tx, rx) = mpsc::channel(32);
            tokio::spawn(async move {
                let mut tr = crate::provider_stream::IncrementalSseTranslator::new("127.0.0.1", model, redaction_map);
                while !tr.is_finished() {
                    let events = tokio::select! {
                        biased;
                        _ = tx.closed() => return,
                        chunk = resp.chunk() => match chunk {
                            Ok(Some(bytes)) => tr.push_bytes(&bytes),
                            Ok(None) | Err(_) => tr.finish_eof(),
                        },
                    };
                    for event in events {
                        if tx.send(event).await.is_err() { return; }
                    }
                }
            });
            Ok(rx)
        })
    }
    fn embeddings<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local_client()?.embeddings(&openai_body).await
                    .map_err(|e| DoorFailure::new(StatusCode::BAD_GATEWAY, "local_embeddings_failed", e.to_string())),
                _ => Err(DoorFailure::new(StatusCode::FORBIDDEN, "embeddings_local_only", "Cloak serves /v1/embeddings strictly on local on-device runners (zero cloud embedding leaks).")),
            }
        })
    }
}

type SessionKey = (Uuid, Option<String>);
const MAX_SESSION_SCOPES: usize = 64;

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

fn is_economy_route_header(headers: &HeaderMap) -> bool {
    header_str(headers, "x-cloak-route").is_some_and(|v| v.eq_ignore_ascii_case("economy") || v.eq_ignore_ascii_case("auto-economy"))
}

fn requests_boundless_base(headers: &HeaderMap) -> bool {
    headers.contains_key("x-cloak-boundless-network")
        || headers.get_all("x-cloak-route").iter().filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(',')).any(|r| DoorRoute::from_cli_slug(r) == Some(DoorRoute::BoundlessX402))
}

fn extract_session_id(headers: &HeaderMap) -> Option<String> {
    let raw = header_str(headers, "x-cloak-session-id").filter(|s| !s.is_empty())?;
    let clean: String = raw.chars().filter(|c| c.is_ascii_graphic()).take(128).collect();
    (!clean.is_empty()).then_some(clean)
}

fn requests_local_only(headers: &HeaderMap, requested_model: &str) -> bool {
    let model = requested_model.trim();
    header_str(headers, "x-cloak-route").is_some_and(|v| v.eq_ignore_ascii_case("local"))
        || model.eq_ignore_ascii_case("cloak-local-only")
        || model.eq_ignore_ascii_case("cloak/cloak-local-only")
}

struct SessionLruMap<V> { map: HashMap<SessionKey, V>, order: VecDeque<SessionKey> }
impl<V> Default for SessionLruMap<V> { fn default() -> Self { Self { map: HashMap::new(), order: VecDeque::new() } } }
impl<V: Default> SessionLruMap<V> {
    fn touch(&mut self, key: &SessionKey) -> &mut V {
        if key.1.is_some() {
            if let Some(pos) = self.order.iter().position(|k| k == key) { self.order.remove(pos); }
            self.order.push_back(key.clone());
            while self.order.len() > MAX_SESSION_SCOPES {
                if let Some(oldest) = self.order.pop_front() { self.map.remove(&oldest); }
            }
        }
        self.map.entry(key.clone()).or_default()
    }
    fn get(&self, key: &SessionKey) -> Option<&V> { self.map.get(key) }
    fn remove_app(&mut self, app_id: Uuid) {
        self.map.retain(|(id, _), _| *id != app_id);
        self.order.retain(|(id, _)| *id != app_id);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveParanoidReadiness {
    pub tor_ready: bool,
    pub cover_state: cloak_core::CoverLiveState,
    pub zkapi_ready: bool,
}

impl Default for LiveParanoidReadiness {
    fn default() -> Self {
        Self {
            tor_ready: false,
            cover_state: cloak_core::CoverLiveState::Off,
            zkapi_ready: false,
        }
    }
}

struct DoorInner {
    config: CloakConfig,
    apps: Vec<ConnectedAppRecord>,
    apps_path: Option<PathBuf>,
    apps_stamp: Option<(std::time::SystemTime, u64)>,
    spend_ledger: SpendLedger,
    redaction_maps: SessionLruMap<RedactionMap>,
    activity: VecDeque<ActivityEntryDto>,
    models_cache: HashMap<DoorRoute, (Instant, Vec<u8>)>,
    provider_health: ProviderHealth,
    boxes: HashMap<Uuid, AgentBox>,
    memories: SessionLruMap<Arc<tokio::sync::Mutex<Memory>>>,
    harness_sessions: cloak_core::HarnessSessionStore,
    prefix_memory: crate::serving_router::PrefixBlockMemory,
    local_uncached_prefill_tokens: usize,
    local_active_elephants: usize,
    live_paranoid_readiness: LiveParanoidReadiness,
    internal_agent_fingerprints: Vec<[u8; 32]>,
}

impl DoorInner {
    fn touch_redaction_map(&mut self, key: &SessionKey) -> &mut RedactionMap { self.redaction_maps.touch(key) }
    fn touch_memory(&mut self, key: &SessionKey) -> Arc<tokio::sync::Mutex<Memory>> { Arc::clone(self.memories.touch(key)) }
    fn merge_apps_from_disk(&mut self, path: &Path) {
        if let Ok(b) = std::fs::read(path)
            && let Ok(disk) = serde_json::from_slice::<Vec<ConnectedAppRecord>>(&b)
        {
            for rec in disk {
                if let Some(existing) = self
                    .apps
                    .iter_mut()
                    .find(|a| a.id == rec.id || a.key_sha256_hex == rec.key_sha256_hex)
                {
                    existing.policy = rec.policy;
                } else {
                    self.apps.push(rec);
                }
            }
        }
    }
}

struct AgentBox { pass: String, fingerprint: [u8; 32], route: DoorRoute }

#[derive(Clone)]
pub struct DoorState {
    inner: Arc<Mutex<DoorInner>>,
    upstream: Arc<dyn UpstreamAdapter>,
    reworder: Arc<OnceLock<Reworder>>,
    context_backend: Arc<OnceLock<Arc<dyn ContextBackend>>>,
    neural_pii: Arc<OnceLock<Arc<dyn NeuralSpanDetector>>>,
    decision_engine: Arc<DecisionEngine>,
    affinity_salt: Uuid,
}

impl DoorState {
    pub fn new(config: CloakConfig, spend_ledger: SpendLedger, upstream: Arc<dyn UpstreamAdapter>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(DoorInner {
                config, apps: Vec::new(), apps_path: None, apps_stamp: None, spend_ledger, redaction_maps: SessionLruMap::default(),
                activity: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES), models_cache: HashMap::new(),
                provider_health: ProviderHealth::default(), boxes: HashMap::new(), memories: SessionLruMap::default(),
                harness_sessions: cloak_core::HarnessSessionStore::default(),
                prefix_memory: crate::serving_router::PrefixBlockMemory::new(),
                local_uncached_prefill_tokens: 0,
                local_active_elephants: 0,
                live_paranoid_readiness: LiveParanoidReadiness::default(),
                internal_agent_fingerprints: Vec::new(),
            })),
            upstream, reworder: Arc::default(), context_backend: Arc::default(), neural_pii: Arc::default(),
            decision_engine: Arc::new(DecisionEngine::default()),
            affinity_salt: Uuid::new_v4(),
        }
    }
    // Keep raw thread IDs inside Cloak. Rotate every five minutes and on every Door restart.
    fn local_identity(&self, app: &AdmittedApp, headers: &HeaderMap, list: &[u8], model: &str) -> Option<String> {
        use hmac::{Hmac, Mac};
        if !app.name.eq_ignore_ascii_case("Hermes") { return None; }
        let mut ids = headers.get_all("x-cloak-session-id").iter();
        let id = ids.next()?.to_str().ok()?;
        if ids.next().is_some() || id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_graphic()) { return None; }
        let models = serde_json::from_slice::<Value>(list).ok()?;
        let mut matches = models["data"].as_array()?.iter().filter(|row| row["id"] == model);
        if matches.next()?["owned_by"] != "basalt" || matches.next().is_some() { return None; }
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(self.affinity_salt.as_bytes()).ok()?;
        mac.update(&serde_json::to_vec(&(app.id, id, model, Utc::now().timestamp() / 300)).ok()?);
        Some(format!("basalt:{}", hex::encode(mac.finalize().into_bytes())))
    }
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, DoorInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn try_lock_inner(&self) -> Result<std::sync::MutexGuard<'_, DoorInner>, DoorFailure> {
        self.inner.lock().map_err(|_| {
            DoorFailure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "door_state_poisoned",
                "Cloak Incognito internal state is corrupted; blocking requests until Cloak restarts.",
            )
        })
    }
    /// Watches `connected-apps.json` on disk so keys registered by `cloak agents wire` work live (CRS-15).
    pub fn with_apps_path(self, path: PathBuf) -> Self {
        let mut g = self.lock_inner();
        g.apps_stamp = cloak_core::file_stamp(&path);
        g.merge_apps_from_disk(&path);
        g.apps_path = Some(path);
        drop(g);
        self
    }
    fn taskmarket_data_dir(&self) -> PathBuf {
        self.context_backend.get().map(|b| b.taskmarket_data_dir()).unwrap_or_else(cloak_core::storage::default_data_dir)
    }
    pub fn decision_engine(&self) -> Arc<DecisionEngine> { Arc::clone(&self.decision_engine) }
    pub fn set_context_backend(&self, b: Arc<dyn ContextBackend>) { let _ = self.context_backend.set(b); }
    pub fn set_neural_pii(&self, d: Arc<dyn NeuralSpanDetector>) { let _ = self.neural_pii.set(d); }
    pub fn set_reworder(&self, r: Reworder) { let _ = self.reworder.set(r); }
    pub fn set_live_paranoid_readiness(&self, live: LiveParanoidReadiness) {
        self.lock_inner().live_paranoid_readiness = live;
    }
    pub fn live_paranoid_readiness(&self) -> LiveParanoidReadiness {
        self.lock_inner().live_paranoid_readiness
    }
    /// Registers an ephemeral in-memory bearer token usable exclusively for
    /// local `POST /v1/responses` calls carrying `x-cloak-agent-policy: project_agent`.
    pub fn register_internal_project_agent_token(&self) -> String {
        let token = format!("cloak-agent-{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let fp = hash_api_key(&token);
        let mut g = self.lock_inner();
        g.internal_agent_fingerprints.push(fp);
        if g.internal_agent_fingerprints.len() > 8 {
            let excess = g.internal_agent_fingerprints.len() - 8;
            g.internal_agent_fingerprints.drain(0..excess);
        }
        token
    }
    pub fn config(&self) -> CloakConfig { self.lock_inner().config.clone() }
    pub fn update_config(&self, f: impl FnOnce(&mut CloakConfig)) -> CloakConfig {
        let mut g = self.lock_inner();
        f(&mut g.config);
        g.models_cache.clear();
        if g.config.effective_security_profile() == cloak_core::SecurityProfile::LocalOnly
            || g.config.offline_session_enforced
        {
            g.harness_sessions.clear_all();
            g.prefix_memory.clear_all();
        }
        g.config.clone()
    }
    pub fn clear_ephemeral_sessions(&self) {
        let mut g = self.lock_inner();
        g.harness_sessions.clear_all();
        g.prefix_memory.clear_all();
    }
    pub fn spend_snapshot(&self) -> SpendSnapshot { self.lock_inner().spend_ledger.snapshot(Utc::now()) }
    pub fn all_spend_receipts(&self) -> Vec<SpendReceipt> { self.lock_inner().spend_ledger.all_receipts() }
    pub fn clear_spend_receipts(&self) { self.lock_inner().spend_ledger.clear_history(); }
    pub fn quarantined_spend_ledger(&self) -> Option<PathBuf> { self.lock_inner().spend_ledger.quarantined_file_path().map(Path::to_path_buf) }
    pub fn recover_corrupt_spend_ledger(&self, carry_forward_micro_usd: u64) -> Option<String> {
        self.lock_inner().spend_ledger.acknowledge_and_reset_corrupt_ledger(carry_forward_micro_usd, Utc::now()).map(|p| p.to_string_lossy().into_owned())
    }
}

impl cloak_core::SpendSink for DoorState {
    fn authorize(&self, quote: &SpendQuote, policy: &cloak_core::SpendPolicy, now: chrono::DateTime<Utc>) -> SpendDecision {
        self.lock_inner().spend_ledger.authorize(quote, policy, None, None, None, now)
    }
    fn release(&self, reservation_id: Uuid, failed: bool) { self.lock_inner().spend_ledger.release(reservation_id, failed); }
    fn mark_ambiguous(&self, reservation_id: Uuid, source: Option<SpendCostSource>) {
        let mut g = self.lock_inner();
        match source {
            Some(s) => g.spend_ledger.mark_ambiguous_with_source(reservation_id, s),
            None => g.spend_ledger.mark_ambiguous(reservation_id),
        }
    }
    fn settle(&self, reservation_id: Uuid, actual_micro_usd: u64, source: SpendCostSource, tx_hash: Option<String>) {
        self.lock_inner().spend_ledger.settle_detailed(reservation_id, actual_micro_usd, None, tx_hash, Some(source), None, None);
    }
}

impl DoorState {
    pub fn create_app(&self, name: impl Into<String>) -> CreatedAppResponse {
        let clean = name.into().trim().to_string();
        let one_time_api_key = generate_app_api_key();
        let record = ConnectedAppRecord::new(if clean.is_empty() { "Connected App".into() } else { clean }, &one_time_api_key);
        let app = record.to_dto();
        self.lock_inner().apps.push(record);
        CreatedAppResponse { app, one_time_api_key }
    }
    pub fn insert_app_record(&self, record: ConnectedAppRecord) { self.lock_inner().apps.push(record); }
    pub fn list_apps(&self) -> Vec<ConnectedAppDto> { self.lock_inner().apps.iter().map(ConnectedAppRecord::to_dto).collect() }
    pub fn set_app_policy(&self, app_id: Uuid, policy: ConnectedAppPolicy) {
        if let Some(app) = self.lock_inner().apps.iter_mut().find(|a| a.id == app_id) { app.policy = policy; }
    }
    pub fn forget_app_context(&self, app_id: Uuid) {
        let mut g = self.lock_inner();
        g.redaction_maps.remove_app(app_id);
        g.memories.remove_app(app_id);
        g.harness_sessions.remove_app(app_id);
    }
    pub fn remove_app(&self, app_id: Uuid) -> bool {
        let mut g = self.lock_inner();
        let before = g.apps.len();
        g.apps.retain(|a| a.id != app_id);
        g.redaction_maps.remove_app(app_id);
        g.memories.remove_app(app_id);
        g.harness_sessions.remove_app(app_id);
        g.apps.len() != before
    }
    pub fn list_recent_activity(&self) -> Vec<ActivityEntryDto> { self.lock_inner().activity.iter().cloned().collect() }
    fn record_activity(&self, entry: ActivityEntryDto) {
        let mut g = self.lock_inner();
        g.activity.push_front(entry);
        while g.activity.len() > MAX_ACTIVITY_ENTRIES { g.activity.pop_back(); }
    }
    pub fn smart_private_plan(&self, preset: SmartPrivatePreset, ready: impl Fn(DoorRoute) -> bool) -> Vec<DoorRoute> {
        let g = self.lock_inner();
        g.provider_health.plan(preset, g.config.effective_security_profile(), ready, Instant::now())
    }
    fn record_outcome(&self, route: DoorRoute, model: Option<&str>, failure: Option<&str>, accepted_paid_work: bool) {
        self.lock_inner().provider_health.record_for_model(route, model, failure, accepted_paid_work, Instant::now());
    }
    fn app_policy(&self, app_id: Uuid) -> Option<ConnectedAppPolicy> {
        self.lock_inner().apps.iter().find(|a| a.id == app_id).map(|a| a.policy.clone())
    }
    fn app_local_only(&self, app_id: Uuid) -> bool { self.app_policy(app_id).is_some_and(|p| p.local_only) }
    pub fn invalidate_models_cache(&self, route: Option<DoorRoute>) {
        let mut g = self.lock_inner();
        match route { Some(r) => { g.models_cache.remove(&r); } None => g.models_cache.clear() }
    }
    async fn models(&self, route: DoorRoute) -> Result<Vec<u8>, DoorFailure> {
        if let Some(list) = self.try_lock_inner()?.models_cache.get(&route).filter(|(at, _)| at.elapsed() < MODELS_CACHE_TTL).map(|(_, l)| l.clone()) {
            return Ok(list);
        }
        let fresh = self.upstream.list_models(route).await?;
        if route.is_cloud() { self.lock_inner().models_cache.insert(route, (Instant::now(), fresh.clone())); }
        Ok(fresh)
    }
    async fn load_candidate_models(&self, app: &AdmittedApp, route: DoorRoute, has_fallback: bool) -> Result<Option<(Vec<u8>, Vec<String>)>, Result<DoorFailure, String>> {
        if route.is_cloud() && self.app_local_only(app.id) { return Ok(None); }
        let (profile, offline) = {
            let g = self.try_lock_inner().map_err(Ok)?;
            (g.config.effective_security_profile(), g.config.offline_session_enforced)
        };
        if route.is_cloud() && offline { return Err(Err("Cloud routes are disabled while Offline Session is enabled.".into())); }
        if let Some(refusal) = profile.route_refusal(route) { return Err(Err(refusal)); }
        let loaded = match self.models(route).await {
            Ok(_) if route.is_cloud() && self.app_local_only(app.id) => Err(cloud_switched_off()),
            Ok(list) => ordered_ids(&list).map(|o| (list, o)).ok_or_else(DoorFailure::invalid_upstream),
            Err(e) => Err(e),
        };
        match loaded {
            Ok((_, ordered)) if ordered.is_empty() && has_fallback => Err(Ok(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, unavailable_code(route), format!("{} lists no models right now.", route.provider_name())))),
            Ok(pair) => Ok(Some(pair)),
            Err(e) => Err(Ok(e)),
        }
    }
    async fn resolve_route_and_models(&self, app: &AdmittedApp) -> Result<Resolved, DoorFailure> {
        let (mut first_refusal, mut first_failure) = (None, None);
        for (idx, &route) in app.candidates.iter().enumerate() {
            match self.load_candidate_models(app, route, idx + 1 < app.candidates.len()).await {
                Ok(Some((list, _))) => return Ok(Resolved { list }),
                Ok(None) => {}
                Err(Ok(e)) => { first_failure.get_or_insert(e); }
                Err(Err(r)) => { first_refusal.get_or_insert(r); }
            }
        }
        Err(first_failure
            .or_else(|| first_refusal.map(DoorFailure::security_profile_blocked))
            .unwrap_or_else(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "route_unavailable", "No configured route is available for this app.")))
    }
    async fn resolve_route_and_model(
        &self,
        app: &AdmittedApp,
        cfg: &CloakConfig,
        requested_model: &str,
        req: &ExecutionRequirements,
        anthropic: bool,
        strict_exact_model: bool,
    ) -> Result<(DoorRoute, Vec<u8>, String), DoorFailure> {
        let now_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (mut first_refusal, mut first_failure, mut first_incompat, mut first_busy) = (None, None, None, None);
        for (idx, &route) in app.candidates.iter().enumerate() {
            let (list, ordered) = match self.load_candidate_models(app, route, idx + 1 < app.candidates.len()).await {
                Ok(Some(pair)) => pair,
                Ok(None) => continue,
                Err(Ok(e)) => { first_failure.get_or_insert(e); continue; }
                Err(Err(r)) => { first_refusal.get_or_insert(r); continue; }
            };
            let pref = preferred_model(cfg, route);
            let forced = app.model_override.as_deref();
            let resolved_model = effective_model(
                route, &ordered, forced, requested_model, pref, anthropic, strict_exact_model,
            );
            let (list, model) = match resolved_model {
                Ok(m) => (list, m),
                Err(e) if route == DoorRoute::Pearl && e.status == StatusCode::NOT_FOUND => {
                    // Watchdog Caveat #1 & SM-04: refresh Pearl GET /models once on miss, never fall back to ordered.first().
                    self.invalidate_models_cache(Some(DoorRoute::Pearl));
                    match self.load_candidate_models(app, route, idx + 1 < app.candidates.len()).await {
                        Ok(Some((fresh_list, fresh_ordered))) => {
                            let retry_model = effective_model(
                                route, &fresh_ordered, forced, requested_model, pref, anthropic, strict_exact_model,
                            );
                            match retry_model {
                                Ok(m) => (fresh_list, m),
                                Err(e2) => { first_failure.get_or_insert(e2); continue; }
                            }
                        }
                        Ok(None) => continue,
                        Err(Ok(e2)) => { first_failure.get_or_insert(e2); continue; }
                        Err(Err(r2)) => { first_refusal.get_or_insert(r2); continue; }
                    }
                }
                Err(e) => { first_failure.get_or_insert(e); continue; }
            };
            if req.has_strict_feature_requirements() && let Ok(root) = serde_json::from_slice::<Value>(&list) {
                let evs = parse_target_evidence_from_models_list(route.provider_name(), route.as_str(), &root, now_unix, 60);
                if let Some(ev) = evs.into_iter().find(|t| t.exact_model_id == model && t.source >= EvidenceSource::ProviderDeclared) {
                    let mut strict_req = req.clone();
                    strict_req.strict_capability_matching = true;
                    strict_req.minimum_evidence = Some(EvidenceSource::ProviderDeclared);
                    if ev.serving_context_limit.is_none() { strict_req.requested_context_budget = None; }
                    let decision = evaluate_target_candidates(&[ev], &strict_req, now_unix);
                    if decision.selected.is_none() {
                        let reason = decision.rejected.first().map(|r| r.reason.clone()).unwrap_or_else(|| "Selected target does not satisfy request capabilities.".into());
                        first_incompat.get_or_insert_with(|| DoorFailure::new(StatusCode::UNPROCESSABLE_ENTITY, "unsupported_capability", format!("{} ({model}) cannot satisfy this request: {reason}", route.provider_name())));
                        continue;
                    }
                }
            }
            if idx + 1 < app.candidates.len() && self.lock_inner().provider_health.is_model_busy(route, &model, Instant::now()) {
                first_busy.get_or_insert((route, list, model));
                continue;
            }
            return Ok((route, list, model));
        }
        if let Some(busy_fallback) = first_busy {
            return Ok(busy_fallback);
        }
        Err(first_incompat
            .or(first_failure)
            .or_else(|| first_refusal.map(DoorFailure::security_profile_blocked))
            .unwrap_or_else(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "route_unavailable", "No configured route is available for this app.")))
    }
    fn refusal_before_send(&self, app_id: Uuid, route: DoorRoute) -> Option<DoorFailure> {
        let paused = self.lock_inner().config.door_paused;
        let policy = self.app_policy(app_id);
        if paused {
            Some(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to send new requests."))
        } else if policy.as_ref().is_some_and(|p| p.is_paused) {
            Some(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "app_paused", "This app is paused in Cloak. Resume it in Connected Apps to send new requests."))
        } else if route.is_cloud() && policy.is_some_and(|p| p.local_only) {
            Some(cloud_switched_off())
        } else { None }
    }
    fn has_reworder(&self) -> bool { self.reworder.get().is_some() }
    async fn reworded(&self, session_key: &SessionKey, asked: &Asked) -> Result<(String, Vec<Value>), DoorFailure> {
        let Some(reword) = self.reworder.get() else { return Err(RewriteStop::Stopped.into()); };
        let mem = {
            let mut g = self.try_lock_inner()?;
            let id = session_key.0;
            if g.apps.iter().any(|a| a.id == id) || g.boxes.contains_key(&id) {
                g.touch_memory(session_key)
            } else { Arc::default() }
        };
        mem.lock().await.rewrite(asked, reword).await
    }
    async fn rotate_identity(&self, session_key: &SessionKey) {
        let mem = self.lock_inner().memories.get(session_key).cloned();
        if let Some(m) = mem { m.lock().await.rotate_identity(); }
    }
}

struct Resolved { list: Vec<u8> }

fn cloud_switched_off() -> DoorFailure {
    DoorFailure::new(StatusCode::FORBIDDEN, "private_cloud_off", "Private cloud was switched off for this app before sending. Try the request again.")
}

fn unavailable_code(route: DoorRoute) -> &'static str {
    match route {
        DoorRoute::Local => "local_unavailable", DoorRoute::Near => "near_unavailable",
        DoorRoute::Venice => "venice_unavailable", DoorRoute::Tempo => "tempo_unavailable",
        DoorRoute::Surplus => "surplus_unavailable", DoorRoute::BoundlessX402 => "boundless_x402_unavailable",
            DoorRoute::Zkapi => "zkapi_unavailable",
        DoorRoute::PrimeInference => "prime_unavailable", DoorRoute::OpenRouter => "openrouter_unavailable",
        DoorRoute::BoundlessKey => "boundless_key_unavailable",
        DoorRoute::Engy => "engy_unavailable", DoorRoute::DeepInfra => "deepinfra_unavailable",
        DoorRoute::AkashMl => "akashml_unavailable",
        DoorRoute::Malibu => "malibu_unavailable",
        DoorRoute::Gray => "gray_unavailable",
        DoorRoute::Antseed => "antseed_unavailable",
        DoorRoute::Chutes => "chutes_unavailable",
        DoorRoute::OrbioIncognito => "orbio_incognito_unavailable", DoorRoute::OrbioGateway => "orbio_gateway_unavailable",
        DoorRoute::OpenGradientPrivate => "opengradient_private_unavailable",
        DoorRoute::OpenGradientVerified => "opengradient_verified_unavailable", DoorRoute::Phala => "phala_unavailable",
        DoorRoute::Pearl => "pearl_unavailable",
        DoorRoute::Blackthorn => "blackthorn_unavailable",
    }
}

fn ordered_ids(list: &[u8]) -> Option<Vec<String>> {
    Some(serde_json::from_slice::<Value>(list).ok()?.get("data")?.as_array()?
        .iter().filter_map(|m| m.get("id")?.as_str().map(str::to_string)).collect())
}

fn every_route_refused(cfg: &CloakConfig, candidates: &[DoorRoute]) -> Option<String> {
    let profile = cfg.effective_security_profile();
    candidates
        .iter()
        .map(|&r| {
            if r.is_cloud() && cfg.offline_session_enforced {
                Some("Cloud routes are disabled while Offline Session is enabled.".into())
            } else {
                profile.route_refusal(r)
            }
        })
        .collect::<Option<Vec<_>>>()
        .and_then(|v| v.into_iter().next())
}

fn preferred_model(cfg: &CloakConfig, route: DoorRoute) -> Option<&str> {
    let picked = cfg.chat_models.get(&route).map(String::as_str);
    match route {
        DoorRoute::Local => Some(cfg.default_model.as_str()),
        DoorRoute::Tempo => Some(picked.unwrap_or(BOUNDLESS_DEFAULT_MODEL)),
        _ => picked,
    }
}

fn effective_model(
    route: DoorRoute, ordered: &[String], forced: Option<&str>, asked: &str,
    preferred: Option<&str>, anthropic: bool, strict_exact_model: bool,
) -> Result<String, DoorFailure> {
    let listed = |m: &&str| ordered.iter().any(|id| id == m);
    if strict_exact_model {
        if listed(&asked) {
            return Ok(asked.into());
        }
        return Err(DoorFailure::new(
            StatusCode::NOT_FOUND,
            "local_model_not_found",
            format!("Selected local model '{asked}' is unavailable. Choose an installed model in Local Models."),
        ));
    }
    let is_economy_alias = cloak_core::is_economy_auto_model(asked);
    let is_virtual_alias = is_economy_alias || matches!(asked, "cloak-local" | "cloak-auto");
    // SM-03 & Watchdog Caveat #1: Never silently substitute a missing concrete model on Pearl;
    // only allow explicit `cloak-auto-economy` virtual escalation when Pearl is the chosen tier.
    if route == DoorRoute::Pearl {
        if let Some(f) = forced {
            return if listed(&f) {
                Ok(f.into())
            } else {
                Err(DoorFailure::new(StatusCode::NOT_FOUND, "pearl_model_not_found", format!("Pinned Pearl model '{f}' is not in the live catalog. Refresh models and reselect explicitly.")))
            };
        }
        if listed(&asked) { return Ok(asked.into()); }
        if is_economy_alias && let Some(p) = preferred.filter(listed).or_else(|| ordered.first().map(String::as_str)) {
            return Ok(p.into());
        }
        return Err(DoorFailure::new(StatusCode::NOT_FOUND, "pearl_model_not_found", format!("Pearl does not list model '{asked}'. Refresh GET /models and select an available model explicitly.")));
    }
    if let Some(f) = forced {
        if listed(&f) { return Ok(f.into()); }
        if matches!(route, DoorRoute::Tempo | DoorRoute::Zkapi | DoorRoute::BoundlessX402) {
            return Err(DoorFailure::new(StatusCode::NOT_FOUND, "model_not_found", format!("Pinned model '{f}' is not offered by {}.", route.provider_name())));
        }
    }
    if listed(&asked) { return Ok(asked.into()); }
    let pick = preferred.filter(listed).or(ordered.first().map(String::as_str)).map(str::to_string);
    let miss = |code, msg: &str| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, code, msg);
    match route {
        DoorRoute::Local => pick.ok_or_else(|| miss("local_unavailable", "No local model is ready on this PC. Download one in Local Models.")),
        DoorRoute::Near => pick.ok_or_else(|| miss("near_unavailable", "NEAR AI Gateway lists no models right now.")),
        DoorRoute::Venice => pick.ok_or_else(|| miss("venice_unavailable", "Venice lists no private models right now.")),
        DoorRoute::Surplus => pick.ok_or_else(|| miss("surplus_unavailable", "Surplus Intelligence lists no models right now.")),
        DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy
        | DoorRoute::BoundlessKey | DoorRoute::DeepInfra | DoorRoute::AkashMl
        | DoorRoute::Malibu | DoorRoute::Gray | DoorRoute::Antseed | DoorRoute::Chutes
        | DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway
        | DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified | DoorRoute::Phala
        | DoorRoute::Blackthorn => {
            pick.ok_or_else(|| miss(unavailable_code(route), &format!("{} lists no models right now.", route.provider_name())))
        }
        DoorRoute::Tempo | DoorRoute::Zkapi if anthropic || is_virtual_alias || matches!(asked, "cloak" | "cloak/cloak") => {
            pick.ok_or_else(|| DoorFailure::new(StatusCode::NOT_FOUND, "model_not_found", "The provider lists no models right now."))
        }
        DoorRoute::Tempo | DoorRoute::Zkapi | DoorRoute::BoundlessX402 => Err(DoorFailure::new(
            StatusCode::NOT_FOUND,
            "model_not_found",
            format!("The provider has no model {asked}."),
        )),
        DoorRoute::Pearl => Err(DoorFailure::new(StatusCode::NOT_FOUND, "pearl_model_not_found", format!("Pearl does not list model '{asked}'."))),
    }
}

fn spend_cap(snapshot: &SpendSnapshot, policy: &SpendPolicy, app: &AdmittedApp) -> Option<u64> {
    let summary = snapshot.spend_summary_for(app.id);
    let app_left = |l: u64| if snapshot.corruption.is_some() { 0 } else { l };
    policy.enabled.then(|| [
        Some(policy.per_call_limit_micro_usd),
        Some(snapshot.remaining_today_micro_usd(policy.daily_limit_micro_usd)),
        policy.monthly_limit_micro_usd.map(|l| snapshot.remaining_this_month_micro_usd(l)),
    ]).into_iter().flatten().chain([
        app.app_per_call_limit,
        app.app_daily_limit.map(|l| app_left(summary.remaining_today_micro_usd(l))),
        app.app_monthly_limit.map(|l| app_left(summary.remaining_this_month_micro_usd(l))),
    ]).flatten().min()
}

fn names_other_model(completion: &[u8], model: &str) -> bool {
    serde_json::from_slice::<Value>(completion).is_ok_and(|v| v.get("model").is_some_and(|n| !n.is_null() && n.as_str() != Some(model)))
}

pub struct DoorServer { port: u16, shutdown_tx: Option<oneshot::Sender<()>>, join_handle: tokio::task::JoinHandle<()> }

impl DoorServer {
    pub async fn bind(state: DoorState, port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
        let bound_port = listener.local_addr()?.port();
        let router = build_router(state);
        let (tx, rx) = oneshot::channel::<()>();
        let join_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).with_graceful_shutdown(async move { let _ = rx.await; }).await;
        });
        Ok(Self { port: bound_port, shutdown_tx: Some(tx), join_handle })
    }
    pub fn port(&self) -> u16 { self.port }
    pub fn base_url(&self) -> String { format!("http://127.0.0.1:{}", self.port) }
    pub fn openai_base_url(&self) -> String { format!("http://127.0.0.1:{}/v1", self.port) }
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() { let _ = tx.send(()); }
        let _ = self.join_handle.await;
    }
}

pub struct GuestDoor { state: DoorState, line: GuestLine, closed: oneshot::Sender<()> }

impl GuestDoor {
    pub fn open(state: DoorState) -> Self {
        let (connections, incoming) = mpsc::unbounded_channel();
        let (closed, closing) = oneshot::channel::<()>();
        let app = router(state.clone(), Side::Guest);
        tokio::spawn(async move {
            let _ = axum::serve(GuestListener(incoming), app).with_graceful_shutdown(async move { let _ = closing.await; }).await;
        });
        Self { state, line: GuestLine { connections, runtime: tokio::runtime::Handle::current(), open: Arc::new(AtomicUsize::new(0)) }, closed }
    }
    pub fn pass(&self, conversation: Uuid, route: DoorRoute) -> String {
        self.state.lock_inner().boxes.entry(conversation).or_insert_with(|| {
            let pass = generate_app_api_key();
            AgentBox { fingerprint: hash_api_key(&pass), pass, route }
        }).pass.clone()
    }
    pub fn reworded(&self, conversation: Uuid) -> Option<String> {
        let g = self.state.lock_inner();
        g.boxes.contains_key(&conversation).then(|| g.memories.get(&(conversation, None))?.try_lock().ok()?.reworded()).flatten()
    }
    pub fn line(&self) -> GuestLine { self.line.clone() }
    pub fn close(self) {
        {
            let mut g = self.state.lock_inner();
            let inner = &mut *g;
            for (conv, _) in inner.boxes.drain() {
                inner.redaction_maps.remove_app(conv);
                inner.memories.remove_app(conv);
            }
        }
        let _ = self.closed.send(());
    }
}

struct OpenHold { state: DoorState, id: Uuid }
impl Drop for OpenHold {
    fn drop(&mut self) { if let Ok(mut g) = self.state.inner.lock() { g.spend_ledger.mark_ambiguous(self.id); } }
}

struct OpenPermissionHold { backend: Arc<dyn ContextBackend>, id: Option<Uuid> }
impl OpenPermissionHold {
    fn settle(&mut self, actual_micro_usd: u64) {
        if let Some(id) = self.id.take() { self.backend.settle_inference_budget_hold(id, actual_micro_usd); }
    }
    fn charge_ambiguous(&mut self) {
        if let Some(id) = self.id.take() { self.backend.charge_ambiguous_inference_budget_hold(id); }
    }
    fn release(&mut self) {
        if let Some(id) = self.id.take() { self.backend.release_inference_budget_hold(id); }
    }
}
impl Drop for OpenPermissionHold {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() { self.backend.charge_ambiguous_inference_budget_hold(id); }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WireFormat { ChatCompletions, Completions, Anthropic, Responses }

impl WireFormat {
    fn is_anthropic(self) -> bool { self == Self::Anthropic }
    fn endpoint(self) -> &'static str {
        match self {
            Self::ChatCompletions => "/v1/chat/completions",
            Self::Completions => "/v1/completions",
            Self::Anthropic => "/v1/messages",
            Self::Responses => "/v1/responses",
        }
    }
}

#[derive(Clone)]
pub struct GuestLine { connections: mpsc::UnboundedSender<DuplexStream>, runtime: tokio::runtime::Handle, open: Arc<AtomicUsize> }

impl GuestLine {
    const MAX_CONNECTIONS: usize = 64;
    pub fn serve(&self, mut reader: impl Read + Send + 'static, mut writer: impl Write + Send + 'static, hang_up: impl FnOnce() + Send + 'static) {
        if self.open.fetch_add(1, Ordering::SeqCst) >= Self::MAX_CONNECTIONS {
            self.open.fetch_sub(1, Ordering::SeqCst);
            hang_up();
            return;
        }
        let (door_end, guest_end) = tokio::io::duplex(64 * 1024);
        if self.connections.send(door_end).is_err() {
            self.open.fetch_sub(1, Ordering::SeqCst);
            hang_up();
            return;
        }
        let (mut from_door, mut to_door) = tokio::io::split(guest_end);
        let rt = self.runtime.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if rt.block_on(to_door.write_all(&buf[..n])).is_err() { break; }
            }
            let _ = rt.block_on(to_door.shutdown());
        });
        let (rt, open) = (self.runtime.clone(), Arc::clone(&self.open));
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = rt.block_on(from_door.read(&mut buf)) {
                if writer.write_all(&buf[..n]).and_then(|()| writer.flush()).is_err() { break; }
            }
            open.fetch_sub(1, Ordering::SeqCst);
            hang_up();
        });
    }
}

struct GuestListener(mpsc::UnboundedReceiver<DuplexStream>);
impl axum::serve::Listener for GuestListener {
    type Io = DuplexStream;
    type Addr = ();
    async fn accept(&mut self) -> (DuplexStream, ()) {
        match self.0.recv().await { Some(c) => (c, ()), None => std::future::pending().await }
    }
    fn local_addr(&self) -> std::io::Result<()> { Ok(()) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side { Host, Guest }

pub fn build_router(state: DoorState) -> Router { router(state, Side::Host) }

fn router(state: DoorState, side: Side) -> Router {
    let routes = Router::new()
        .route("/v1/models", get(move |State(s): State<DoorState>, h: HeaderMap| handle_models(s, h, side)))
        .route("/v1/chat/completions", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| process_completion_request(s, h, b, WireFormat::ChatCompletions, side)))
        .route("/v1/completions", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| process_completion_request(s, h, b, WireFormat::Completions, side)))
        .route("/v1/responses", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| process_completion_request(s, h, b, WireFormat::Responses, side)))
        .route("/v1/messages", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| process_completion_request(s, h, b, WireFormat::Anthropic, side)))
        .route("/v1/messages/count_tokens", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| handle_count_tokens(s, h, b, side)))
        .route("/v1/embeddings", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| handle_embeddings(s, h, b, side)))
        .route("/v1/decisions", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| handle_decisions(s, h, b, side, false)))
        .route("/v1/systemone", post(move |State(s): State<DoorState>, h: HeaderMap, b: Body| handle_decisions(s, h, b, side, true)));
    let routes = match side {
        Side::Host => routes
            .route("/healthz", get(handle_healthz))
            .route("/v1/context/capabilities", get(handle_context_capabilities))
            .route("/v1/context/profile", get(handle_context_profile))
            .route("/v1/context/memory", get(handle_context_memory))
            .route("/v1/context/projects", get(handle_context_projects))
            .route("/v1/context/search", post(handle_context_search))
            .route("/v1/context/drafts", post(handle_context_drafts))
            .route("/v1/context/financial", any(handle_context_financial))
            .route("/v1/context/publish", any(handle_context_publish))
            .route("/v1/context/posture", any(handle_context_posture))
            .route("/v1/context/mcp", post(handle_context_mcp))
            .route("/v1/cloak/private-pay/capabilities", get(handle_private_pay_capabilities))
            .route("/v1/cloak/private-pay/propose", post(handle_private_pay_propose))
            .route("/v1/cloak/paranoid/status", get(handle_paranoid_status)),
        Side::Guest => routes,
    };
    routes.fallback(handle_not_found).with_state(state)
}

pub async fn verify_door_connection(port: u16, api_key: Option<&str>) -> DoorConnectionCheck {
    let Ok(client) = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().timeout(Duration::from_secs(5)).build() else {
        return DoorConnectionCheck { ok: false, status_code: 0, latency_ms: 0, model_count: 0, summary: "Could not build loopback HTTP client.".into() };
    };
    let (with_key, req) = match api_key {
        Some(k) if !k.is_empty() => (true, client.get(format!("http://127.0.0.1:{port}/v1/models")).header("Authorization", format!("Bearer {k}")).header("X-Cloak-Health-Check", "1")),
        _ => (false, client.get(format!("http://127.0.0.1:{port}/healthz"))),
    };
    let t0 = Instant::now();
    match req.send().await {
        Ok(r) => {
            let status_code = r.status().as_u16();
            let latency_ms = t0.elapsed().as_millis().max(1) as u64;
            let body = r.bytes().await.unwrap_or_default();
            let ok = status_code == 200;
            let model_count = if ok && with_key { serde_json::from_slice::<Value>(&body).ok().and_then(|v| v.get("data")?.as_array().map(Vec::len)).unwrap_or(0) } else { 0 };
            let err_msg = (!ok).then(|| serde_json::from_slice::<Value>(&body).ok().and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))).flatten();
            DoorConnectionCheck {
                ok, status_code, latency_ms, model_count,
                summary: if ok { format!("Connected on 127.0.0.1:{port} ({latency_ms} ms)") } else { err_msg.unwrap_or_else(|| format!("Cloak Incognito answered HTTP {status_code}.")) },
            }
        }
        Err(e) => DoorConnectionCheck { ok: false, status_code: 0, latency_ms: t0.elapsed().as_millis() as u64, model_count: 0, summary: format!("Could not reach 127.0.0.1:{port}: {e}") },
    }
}

fn check_browser_origin(headers: &HeaderMap) -> Result<(), DoorFailure> {
    if headers.contains_key(header::ORIGIN)
        || headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|s| s.eq_ignore_ascii_case("cross-site"))
    { return Err(DoorFailure::browser_origin_denied()); }
    Ok(())
}

fn extract_bearer_or_api_key(headers: &HeaderMap) -> Result<String, DoorFailure> {
    if let Some(t) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|a| a.strip_prefix("Bearer ")).filter(|t| !t.is_empty()) {
        return Ok(t.into());
    }
    if let Some(k) = headers.get("x-api-key").and_then(|v| v.to_str().ok()).filter(|k| !k.is_empty()) { return Ok(k.into()); }
    Err(DoorFailure::unauthorized())
}

fn check_json_content_type(headers: &HeaderMap) -> Result<(), DoorFailure> {
    let media = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim();
    media.eq_ignore_ascii_case("application/json").then_some(()).ok_or_else(DoorFailure::unsupported_media_type)
}

struct AdmittedApp {
    id: Uuid,
    name: String,
    agent: bool,
    primary: DoorRoute,
    candidates: Vec<DoorRoute>,
    model_override: Option<String>,
    project_id: Option<Uuid>,
    app_daily_limit: Option<u64>,
    app_monthly_limit: Option<u64>,
    app_per_call_limit: Option<u64>,
    lean_local_mode: bool,
    thinking_budget_tokens: Option<u32>,
    repetition_guard_enabled: bool,
    gateway_permission: Option<cloak_core::GatewayPermissionMode>,
}

impl AdmittedApp {
    fn app_id(&self) -> Option<Uuid> { (!self.agent).then_some(self.id) }
}

fn admit_request(state: &DoorState, headers: &HeaderMap, side: Side) -> Result<AdmittedApp, DoorFailure> {
    admit_request_scoped(state, headers, side, true, false)
}

fn admit_request_with_usage(state: &DoorState, headers: &HeaderMap, side: Side, count_usage: bool) -> Result<AdmittedApp, DoorFailure> {
    admit_request_scoped(state, headers, side, count_usage, false)
}

fn admit_request_scoped(
    state: &DoorState,
    headers: &HeaderMap,
    side: Side,
    count_usage: bool,
    allow_internal_project_agent: bool,
) -> Result<AdmittedApp, DoorFailure> {
    check_browser_origin(headers)?;
    let presented = extract_bearer_or_api_key(headers)?;
    if side == Side::Host && presented.starts_with(cloak_core::HERMES_REMOTE_MCP_TOKEN_PREFIX) {
        return Err(DoorFailure::new(
            StatusCode::FORBIDDEN,
            "remote_mcp_scope_violation",
            "Remote MCP Bridge tokens are restricted to /v1/context/mcp and cannot call LLM or billing endpoints.",
        ));
    }
    let mut g = state.try_lock_inner()?;
    if side == Side::Host && presented.starts_with("cloak-agent-") {
        let fp = hash_api_key(&presented);
        let matches_internal = g
            .internal_agent_fingerprints
            .iter()
            .any(|expected| constant_time_eq(expected, &fp));
        let wants_project_agent = header_str(headers, "x-cloak-agent-policy")
            .is_some_and(|v| v.eq_ignore_ascii_case("project_agent"));
        if matches_internal && allow_internal_project_agent && wants_project_agent {
            return Ok(AdmittedApp {
                id: Uuid::nil(),
                name: "Cloak Agent".into(),
                agent: true,
                primary: DoorRoute::Local,
                candidates: vec![DoorRoute::Local],
                model_override: None,
                project_id: None,
                app_daily_limit: None,
                app_monthly_limit: None,
                app_per_call_limit: None,
                lean_local_mode: false,
                thinking_budget_tokens: None,
                repetition_guard_enabled: true,
                gateway_permission: None,
            });
        }
        return Err(DoorFailure::unauthorized());
    }
    if side == Side::Guest {
        let fp = hash_api_key(&presented);
        let mut found = None;
        for (&conv, b) in &g.boxes {
            if constant_time_eq(&b.fingerprint, &fp) { found = Some((conv, b.route)); }
        }
        let (id, route) = found.ok_or_else(DoorFailure::unauthorized)?;
        return Ok(AdmittedApp {
            id, name: "Cloak agent".into(), agent: true, primary: route, candidates: vec![route],
            model_override: None, project_id: None, app_daily_limit: None, app_monthly_limit: None,
            app_per_call_limit: None, lean_local_mode: false, thinking_budget_tokens: None,
            repetition_guard_enabled: true, gateway_permission: None,
        });
    }
    if g.config.door_paused { return Err(DoorFailure::connected_apps_paused()); }
    if let Some(p) = g.apps_path.clone() {
        let cur = cloak_core::file_stamp(&p);
        if cur != g.apps_stamp {
            g.merge_apps_from_disk(&p);
            g.apps_stamp = cur;
        }
    }
    let mut matched = None;
    for (idx, app) in g.apps.iter().enumerate() {
        if app.matches_key(&presented) { matched = Some(idx); }
    }
    let idx = matched.ok_or_else(DoorFailure::unauthorized)?;
    if g.apps[idx].policy.is_paused { return Err(DoorFailure::app_paused(&g.apps[idx].name)); }
    let default_route = g.config.default_route;
    let app = &mut g.apps[idx];
    if count_usage {
        app.requests = app.requests.saturating_add(1);
        app.last_used = Some(Utc::now());
    }
    let (id, name, policy) = (app.id, app.name.clone(), app.policy.clone());
    let (primary, candidates) = if policy.local_only {
        (DoorRoute::Local, vec![DoorRoute::Local])
    } else {
        let primary = policy.route.unwrap_or(default_route);
        if matches!(primary, DoorRoute::OrbioIncognito | DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey) {
            (primary, vec![primary])
        } else {
            let failover = if g.config.smart_auto_failover {
                g.provider_health.failover(primary, g.config.smart_private_preset, g.config.effective_security_profile(), Instant::now())
            } else { Vec::new() };
            let mut cands = vec![primary];
            for r in policy.allowed_alternatives.iter().copied().chain(failover) {
                if !matches!(r, DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey) && !cands.contains(&r) { cands.push(r); }
            }
            (primary, cands)
        }
    };
    let eff = g.config.effective_door_model(policy.project_id);
    Ok(AdmittedApp {
        id, name, agent: false, primary, candidates,
        model_override: [policy.model_override.as_deref(), Some(eff.as_str())].into_iter().flatten().map(str::trim).find(|m| !m.is_empty()).map(str::to_string),
        project_id: policy.project_id, app_daily_limit: policy.daily_limit_micro_usd,
        app_monthly_limit: policy.monthly_limit_micro_usd, app_per_call_limit: policy.per_request_limit_micro_usd,
        lean_local_mode: policy.lean_local_mode,
        thinking_budget_tokens: policy.thinking_budget_tokens,
        repetition_guard_enabled: policy.repetition_guard_enabled,
        gateway_permission: policy.gateway_permission,
    })
}

fn apply_no_store_headers(h: &mut HeaderMap, content_type: &'static str) {
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
}

fn ok_response(content_type: &'static str, body: Vec<u8>) -> Response {
    let mut r = (StatusCode::OK, body).into_response();
    apply_no_store_headers(r.headers_mut(), content_type);
    r
}

async fn handle_healthz(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_browser_origin(&headers) { return e.into_http_response(false); }
    let c = state.config();
    ok_response(
        "application/json",
        serde_json::to_vec(&json!({
            "ok": true,
            "service": "cloak-door",
            "paused": c.door_paused,
            "securityProfile": c.effective_security_profile(),
            "defaultRoute": c.default_route,
        }))
        .unwrap_or_default(),
    )
}

async fn handle_models(state: DoorState, headers: HeaderMap, side: Side) -> Response {
    let is_health_check = side == Side::Host && header_str(&headers, "x-cloak-health-check") == Some("1");
    let admitted = match admit_request_with_usage(&state, &headers, side, !is_health_check) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    if requests_boundless_base(&headers) && (admitted.primary != DoorRoute::BoundlessX402
        || headers.get_all("x-cloak-boundless-network").iter().any(|v| v != "eip155:8453")) {
        return DoorFailure::boundless_unavailable().into_http_response(false);
    }
    if let Some(r) = every_route_refused(&state.config(), &admitted.candidates) {
        return DoorFailure::security_profile_blocked(r).into_http_response(false);
    }
    match state.resolve_route_and_models(&admitted).await {
        Ok(res) => ok_response("application/json", res.list),
        Err(e) => e.into_http_response(false),
    }
}

async fn handle_count_tokens(state: DoorState, headers: HeaderMap, body: Body, side: Side) -> Response {
    let admitted = match admit_request(&state, &headers, side) { Ok(a) => a, Err(e) => return e.into_http_response(true) };
    if let Some(r) = every_route_refused(&state.config(), &admitted.candidates) { return DoorFailure::security_profile_blocked(r).into_http_response(true); }
    if let Err(e) = check_json_content_type(&headers) { return e.into_http_response(true); }
    let Ok(bytes) = to_bytes(body, MAX_REQUEST_BODY_BYTES).await else { return DoorFailure::request_too_large().into_http_response(true); };
    match AnthropicBridge::count_tokens(&bytes) {
        Ok(n) => ok_response("application/json", format!("{{\"input_tokens\":{n}}}").into_bytes()),
        Err(e) => e.into_http_response(true),
    }
}

async fn handle_embeddings(state: DoorState, headers: HeaderMap, body: Body, side: Side) -> Response {
    let started = Instant::now();
    let admitted = match admit_request(&state, &headers, side) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    if let Err(e) = check_json_content_type(&headers) { return e.into_http_response(false); }
    let Ok(bytes) = to_bytes(body, MAX_REQUEST_BODY_BYTES).await else { return DoorFailure::request_too_large().into_http_response(false); };
    let cfg = state.config();
    if let Some(r) = cfg.effective_security_profile().route_refusal(DoorRoute::Local) {
        return DoorFailure::security_profile_blocked(r).into_http_response(false);
    }
    if cfg.privacy_shield_policy_for_project(admitted.project_id).block_secrets
        && let Some(err) = check_blocked_secrets(&state, &admitted, "local-embeddings", "/v1/embeddings", started, &[&bytes])
    {
        return err.into_http_response(false);
    }
    match state.upstream.embeddings(DoorRoute::Local, bytes.to_vec()).await {
        Ok(resp_bytes) => {
            record_answered_activity(&state, &admitted, DoorRoute::Local, "local-embeddings".into(), "/v1/embeddings".into(), 0, 0, "Computed local embeddings.".into(), started, None);
            ok_response("application/json", resp_bytes)
        }
        Err(err) => { log_door_failure(&state, &admitted, DoorRoute::Local, Some("local-embeddings".into()), "/v1/embeddings", "error", &err, 0, Vec::new(), err.message.clone(), started); err.into_http_response(false) }
    }
}

async fn handle_decisions(state: DoorState, headers: HeaderMap, body: Body, side: Side, systemone_wire: bool) -> Response {
    let started = Instant::now();
    let endpoint = if systemone_wire { "/v1/systemone" } else { "/v1/decisions" };
    let admitted = match admit_request(&state, &headers, side) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    if let Err(e) = check_json_content_type(&headers) { return e.into_http_response(false); }
    let Ok(bytes) = to_bytes(body, 512 * 1024).await else { return DoorFailure::request_too_large().into_http_response(false); };
    let Ok(req) = serde_json::from_slice::<DecisionRequest>(&bytes) else {
        return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Expected valid Decision/SystemOne JSON.").into_http_response(false);
    };
    let d = state.decision_engine.evaluate(&req).await;
    let payload = if systemone_wire { serde_json::to_vec(&SystemOneResponse::from(d.clone())) } else { serde_json::to_vec(&d) }.unwrap_or_default();
    let summary = format!("System One {} ({}) in {} ms.", d.kind, d.backend, d.latency_ms);
    record_answered_activity(&state, &admitted, DoorRoute::Local, d.model, endpoint.into(), 0, 0, summary, started, None);
    ok_response("application/json", payload)
}

async fn handle_not_found() -> Response {
    DoorFailure::new(
        StatusCode::NOT_FOUND,
        "not_found",
        concat!(
            "Cloak answers /healthz, /v1/models, /v1/chat/completions, /v1/responses, ",
            "/v1/messages, /v1/messages/count_tokens, /v1/embeddings, /v1/decisions, ",
            "/v1/systemone, /v1/cloak/paranoid/status, and /v1/context/* only.",
        ),
    )
    .into_http_response(false)
}

fn require_context_backend(state: &DoorState) -> Result<Arc<dyn ContextBackend>, DoorFailure> {
    state.context_backend.get().cloned().ok_or_else(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "context_api_unavailable", "Local Context API is not attached to this Cloak Incognito instance."))
}

enum ContextMcpCaller {
    Local { app_id: Uuid, app_name: String },
    Remote { lease_id: Uuid, app_name: String, allowed_tools: Vec<String>, data_dir: PathBuf },
}

fn admit_context_mcp_caller(state: &DoorState, headers: &HeaderMap) -> Result<ContextMcpCaller, DoorFailure> {
    check_browser_origin(headers)?;
    let presented = extract_bearer_or_api_key(headers)?;
    if presented.starts_with(cloak_core::REMOTE_MCP_TOKEN_PREFIX) {
        let cfg = state.config();
        if cfg.door_paused { return Err(DoorFailure::connected_apps_paused()); }
        let data_dir = state.taskmarket_data_dir();
        let validated = cloak_core::validate_remote_mcp_token(
            &data_dir,
            &presented,
            cfg.effective_security_profile(),
            cfg.offline_session_enforced,
        )
        .ok_or_else(DoorFailure::unauthorized)?;
        return Ok(ContextMcpCaller::Remote {
            lease_id: validated.lease_id,
            app_name: format!("[Remote Agent: {}]", validated.label),
            allowed_tools: validated.allowed_tools,
            data_dir,
        });
    }
    let app = admit_request(state, headers, Side::Host)?;
    Ok(ContextMcpCaller::Local { app_id: app.id, app_name: app.name })
}

async fn handle_context_capabilities(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    match admit_context_mcp_caller(&state, &headers) {
        Ok(ContextMcpCaller::Local { .. }) => context_api::json_ok(context_api::capabilities_json()),
        Ok(ContextMcpCaller::Remote { allowed_tools, .. }) => {
            let mut caps = context_api::capabilities_json();
            caps["remoteBridge"] = json!(true);
            caps["mcpTools"] = json!(allowed_tools);
            context_api::json_ok(caps)
        }
        Err(e) => e.into_http_response(false),
    }
}

async fn run_context_get(state: &DoorState, headers: &HeaderMap, scope: ContextPermissionScope, detail: &str, build: impl FnOnce(&Arc<dyn ContextBackend>, Vec<cloak_core::AiProfileCategory>) -> Value) -> Response {
    let app = match admit_request(state, headers, Side::Host) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    let backend = match require_context_backend(state) { Ok(b) => b, Err(e) => return e.into_http_response(false) };
    match context_api::authorize_scope(&backend, app.id, &app.name, scope, detail).await {
        Ok(cats) => context_api::json_ok(build(&backend, cats)),
        Err(e) => e.into_http_response(false),
    }
}

async fn handle_context_profile(State(s): State<DoorState>, h: HeaderMap) -> Response {
    run_context_get(&s, &h, ContextPermissionScope::ReadAiProfile, "GET /v1/context/profile", |b, cats| json!({"entries": b.read_profile((!cats.is_empty()).then_some(cats.as_slice()))})).await
}

async fn handle_context_memory(State(s): State<DoorState>, h: HeaderMap) -> Response {
    run_context_get(&s, &h, ContextPermissionScope::ReadMemory, "GET /v1/context/memory", |b, _| serde_json::to_value(b.read_memory()).unwrap_or_else(|_| json!({}))).await
}

async fn handle_context_projects(State(s): State<DoorState>, h: HeaderMap) -> Response {
    run_context_get(&s, &h, ContextPermissionScope::ReadProjects, "GET /v1/context/projects", |b, _| json!({"projects": b.read_projects()})).await
}

async fn handle_context_search(State(s): State<DoorState>, h: HeaderMap, body: Body) -> Response {
    let Ok(bytes) = to_bytes(body, 256 * 1024).await else {
        return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Search request body too large or unreadable.").into_http_response(false);
    };
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let q = v.get("query").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let lim = v.get("limit").and_then(Value::as_u64).unwrap_or(8).clamp(1, 20) as usize;
    run_context_get(&s, &h, ContextPermissionScope::ReadLibraryFiles, &format!("POST /v1/context/search ({q})"), |b, _| json!({"hits": b.search_library(&q, lim)})).await
}

async fn handle_context_drafts(State(state): State<DoorState>, headers: HeaderMap, body: Body) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    let backend = match require_context_backend(&state) { Ok(b) => b, Err(e) => return e.into_http_response(false) };
    let Ok(bytes) = to_bytes(body, 512 * 1024).await else {
        return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Draft request body too large or unreadable.").into_http_response(false);
    };
    let Ok(req) = serde_json::from_slice::<context_api::ContextDraftRequest>(&bytes) else {
        return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Expected JSON with title and content.").into_http_response(false);
    };
    match context_api::authorize_scope_grant(&backend, app.id, &app.name, ContextPermissionScope::WriteDrafts, &format!("POST /v1/context/drafts ({})", req.title.trim())).await {
        Ok(grant) => match context_api::validate_and_write_draft(&backend, app.id, &app.name, &req, grant.allowed_output_folder.as_deref()) {
            Ok(res) => context_api::json_ok(serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
            Err(e) => e.into_http_response(false),
        },
        Err(e) => e.into_http_response(false),
    }
}

async fn handle_context_blocked(state: &DoorState, headers: &HeaderMap, scope: ContextPermissionScope, message: &'static str) -> Response {
    let app = match admit_request(state, headers, Side::Host) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    if let Ok(b) = require_context_backend(state) { let _ = b.check_permission(app.id, &app.name, scope); }
    DoorFailure::new(StatusCode::FORBIDDEN, "permission_forbidden", message).into_http_response(false)
}

async fn handle_context_financial(State(s): State<DoorState>, h: HeaderMap) -> Response {
    handle_context_blocked(&s, &h, ContextPermissionScope::ReadFinancialInfo, "Reading financial or wallet info via Local Context API is permanently blocked.").await
}

async fn handle_context_publish(State(s): State<DoorState>, h: HeaderMap) -> Response {
    handle_context_blocked(&s, &h, ContextPermissionScope::ExternalPublication, "External publication via Local Context API is permanently blocked.").await
}

async fn handle_context_posture(State(s): State<DoorState>, h: HeaderMap) -> Response {
    handle_context_blocked(&s, &h, ContextPermissionScope::ModifySecurityPosture, "Modifying security posture or policy via Local Context API is permanently blocked.").await
}

async fn handle_private_pay_capabilities(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    if let Err(e) = admit_request(&state, &headers, Side::Host) { return e.into_http_response(false); }
    let cfg = state.config();
    let (profile, offline) = (cfg.effective_security_profile(), cfg.offline_session_enforced);
    let ledger_path = state.taskmarket_data_dir().join("wallet").join("shielded-grants.json");
    let (active_scopes, pending_proposals, ledger_corrupt) = cloak_core::ShieldedGrantLedger::read_only_counts(&ledger_path);
    let blockers: Vec<&'static str> = [
        offline.then_some("strict_offline_session"),
        (profile == cloak_core::SecurityProfile::LocalOnly).then_some("local_only_profile"),
        ledger_corrupt.then_some("shielded_grant_ledger_corrupt"),
        (active_scopes == 0).then_some("no_shielded_grant_scope"),
    ].into_iter().flatten().collect();
    let next_action = match blockers.first().copied() {
        Some("strict_offline_session") => "disable_strict_offline_session",
        Some("local_only_profile") => "switch_security_profile_to_anon_or_private_cloud",
        Some("shielded_grant_ledger_corrupt") => "recover_shielded_grant_ledger",
        Some("no_shielded_grant_scope") => "owner_create_shielded_grant_scope",
        _ => "propose_private_pay_for_human_approval",
    };
    context_api::json_ok(json!({
        "supported": true, "mode": "propose_only_host_touch_id",
        "rails": ["privacy-pools-v2-base-usdc", "privacy-pools-v2-eth"],
        "railPosture": {
            "privacyPoolsV2": "live_tor_required",
            "railgunMainnet": "audit_locked_preview_only",
            "railgunSepolia": "testnet_live"
        },
        "zeroSecretBoundary": true, "publicStreamForbidden": true,
        "readiness": {
            "canPropose": blockers.is_empty(), "securityProfile": format!("{profile:?}"),
            "offlineEnforced": offline, "torEnforced": cfg.firewall_snapshot.token_tor || profile.enforces_tor_and_cover(),
            "activeGrantScopes": active_scopes, "pendingOwnerProposals": pending_proposals,
            "blockers": blockers, "nextAction": next_action
        }
    }))
}

async fn handle_paranoid_status(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(e) => return e.into_http_response(false),
    };
    let cfg = state.config();
    let live = state.live_paranoid_readiness();
    let local_ok = state
        .models(DoorRoute::Local)
        .await
        .ok()
        .and_then(|b| ordered_ids(&b))
        .is_some_and(|o| !o.is_empty());
    let eff = if state.app_local_only(app.id) {
        cloak_core::SecurityProfile::LocalOnly
    } else {
        cfg.effective_security_profile()
    };
    let snap = cloak_core::evaluate_paranoid_status(&cloak_core::ParanoidReadinessInput {
        paranoid_enabled: cfg.paranoid_mode_enabled,
        security_profile: eff,
        offline_session_enforced: cfg.offline_session_enforced,
        platform: cloak_core::PlatformKind::current(),
        local_model_ready: local_ok,
        installed_model_label: (!cfg.default_model.trim().is_empty())
            .then(|| cfg.default_model.clone()),
        host_ram_gb: cloak_core::detect_system_memory_gib().unwrap_or(16),
        remote_route: if eff.allows_zkapi() {
            DoorRoute::Zkapi
        } else {
            DoorRoute::Local
        },
        tor_ready: live.tor_ready,
        cover_required: cfg.paranoid_mode_enabled
            || eff.enforces_tor_and_cover()
            || cfg.firewall_snapshot.cover,
        cover_state: live.cover_state,
        zkapi_ready: cloak_core::zkapi_supported_on_platform(cloak_core::PlatformKind::current())
            && live.zkapi_ready,
        rewriter_ready: state.reworder.get().is_some(),
        budget_enforceable: cfg.spend_policy.enabled,
        remaining_budget_micro_usd: cfg.spend_policy.enabled.then(|| {
            state
                .spend_snapshot()
                .remaining_today_micro_usd(cfg.spend_policy.daily_limit_micro_usd)
        }),
        pending_question_review: false,
        caller_requested_remote: header_str(&headers, "x-cloak-paranoid-remote") == Some("1"),
    });
    context_api::json_ok(serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
}

async fn handle_private_pay_propose(State(state): State<DoorState>, headers: HeaderMap, body: Body) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    let Ok(bytes) = to_bytes(body, 64 * 1024).await else { return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Body too large.").into_http_response(false); };
    #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")]
    struct ProposeBody { grant_id: Uuid, merchant_id: String, asset_symbol: String, amount_atomic: u128, plan_sha256: String, #[serde(default)] recipient_address: Option<String>, #[serde(default)] requests_note_secret_or_witness: bool, #[serde(default)] requested_receipt_visibility: cloak_core::ReceiptVisibilityPolicy }
    let Ok(p) = serde_json::from_slice::<ProposeBody>(&bytes) else { return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Invalid private-pay proposal JSON.").into_http_response(false); };
    let data_dir = state.taskmarket_data_dir();
    let mut known_personas = Vec::new();
    if let Ok(raw) = std::fs::read(data_dir.join("taskmarket").join("config.json"))
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw)
        && let Some(addr) = v.pointer("/wallet/walletAddress").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()) {
        known_personas.push(cloak_core::PersonaAddress { label: "Taskmarket · Base".into(), address: addr.into() });
    }
    let cfg = state.config();
    let sym = p.asset_symbol.trim().to_ascii_uppercase();
    let decimals = if matches!(sym.as_str(), "USDC" | "USDT") { 1e6 } else { 1e18 };
    // Host-owned guardrail input (never trusted from caller) + file-locked atomic ledger update.
    let guard_input = cloak_core::GuardrailInput {
        action: cloak_core::GuardrailAction::FundAi,
        token_symbol: sym,
        amount: (p.amount_atomic as f64) / decimals,
        available_balance: None,
        recipient_address: p.recipient_address,
        own_deposit_address: None,
        known_personas,
        own_deposits: vec![],
        recent_exits: vec![],
        pool_buckets: vec![],
        current_pool_leaves: None,
        uses_relayer: true,
        via_tor: cfg.firewall_snapshot.token_tor
            || cfg.effective_security_profile().enforces_tor_and_cover(),
        cross_wallet_gas_sponsor: None,
        now_unix: Utc::now().timestamp(),
    };
    let req = cloak_core::ShieldedSpendRequest { merchant_id: p.merchant_id, asset_symbol: p.asset_symbol, amount_atomic: p.amount_atomic, host_owner_approved: false, requests_note_secret_or_witness: p.requests_note_secret_or_witness, requested_receipt_visibility: p.requested_receipt_visibility };
    let ledger_path = data_dir.join("wallet").join("shielded-grants.json");
    match cloak_core::ShieldedGrantLedger::with_locked(ledger_path, |l| l.propose_or_reserve(p.grant_id, &app.name, &req, p.plan_sha256, Some(&guard_input), false, Utc::now())) {
        Ok(Ok(receipt)) => context_api::json_ok(json!({ "ok": true, "receipt": receipt })),
        Ok(Err(cloak_core::GrantDecision::Denied { code, reason })) => DoorFailure::new(StatusCode::FORBIDDEN, "private_pay_denied", format!("{code}: {reason}")).into_http_response(false),
        Ok(Err(cloak_core::GrantDecision::Allowed)) => DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Unexpected grant state.").into_http_response(false),
        Err(e) => DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "ledger_lock_failed", e).into_http_response(false),
    }
}

async fn handle_context_mcp(State(state): State<DoorState>, headers: HeaderMap, body: Body) -> Response {
    let caller = match admit_context_mcp_caller(&state, &headers) { Ok(c) => c, Err(e) => return e.into_http_response(false) };
    let backend = match require_context_backend(&state) { Ok(b) => b, Err(e) => return e.into_http_response(false) };
    let Ok(bytes) = to_bytes(body, 512 * 1024).await else {
        return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "MCP request body too large or unreadable.").into_http_response(false);
    };
    match caller {
        ContextMcpCaller::Local { app_id, app_name } => context_api::handle_mcp_jsonrpc(&backend, app_id, &app_name, &bytes).await,
        ContextMcpCaller::Remote { lease_id, app_name, allowed_tools, data_dir } => {
            let (resp, redacted) = context_api::handle_mcp_jsonrpc_scoped(&backend, lease_id, &app_name, &bytes, Some(&allowed_tools), true).await;
            cloak_core::record_remote_mcp_call(&data_dir, lease_id, redacted);
            resp
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn log_door_failure(
    state: &DoorState, admitted: &AdmittedApp, route: DoorRoute, model: Option<String>, endpoint: &str,
    stage: &str, err: &DoorFailure, shielded_count: usize, blocked_secret_kinds: Vec<String>, summary: String, started: Instant,
) {
    state.record_activity(ActivityEntryDto {
        id: Uuid::new_v4(), timestamp: Utc::now(), app_id: admitted.app_id(), app_name: admitted.name.clone(),
        route, model, endpoint: endpoint.into(), stage: stage.into(), status_code: err.status.as_u16(),
        shielded_count, restored_count: 0, blocked_secret_kinds, error_code: Some(err.code.into()),
        summary, duration_ms: started.elapsed().as_millis() as u64,
        prompt_tokens: None, completion_tokens: None, cached_prompt_tokens: None, cache_write_tokens: None,
    });
}

async fn process_completion_request(state: DoorState, headers: HeaderMap, body: Body, wire: WireFormat, side: Side) -> Response {
    let started = Instant::now();
    let anthropic = wire.is_anthropic();
    let endpoint = wire.endpoint();
    let admitted = match admit_request_scoped(
        &state,
        &headers,
        side,
        true,
        wire == WireFormat::Responses,
    ) {
        Ok(a) => a,
        Err(e) => return e.into_http_response(anthropic),
    };
    if admitted.primary == DoorRoute::BoundlessX402 || requests_boundless_base(&headers) {
        return DoorFailure::boundless_unavailable().into_http_response(anthropic);
    }
    if let Err(e) = check_json_content_type(&headers) { return e.into_http_response(anthropic); }
    let raw_bytes = match to_bytes(body, MAX_REQUEST_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            let err = DoorFailure::request_too_large();
            log_door_failure(&state, &admitted, admitted.primary, None, endpoint, "blocked", &err, 0, Vec::new(), "Rejected oversized request (> 8 MiB).".into(), started);
            return err.into_http_response(anthropic);
        }
    };
    let cfg = state.config();
    let strict_project_agent = header_str(&headers, "x-cloak-agent-policy")
        .is_some_and(|v| v.eq_ignore_ascii_case("project_agent"));
    let may_reroute_local = {
        let hdr_local_or_eco = strict_project_agent
            || is_economy_route_header(&headers)
            || header_str(&headers, "x-cloak-route").is_some_and(|v| v.eq_ignore_ascii_case("local"));
        let model_local_or_eco = serde_json::from_slice::<Value>(&raw_bytes).ok()
            .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
            .is_some_and(|m| requests_local_only(&headers, &m) || cloak_core::is_economy_auto_model(&m));
        (hdr_local_or_eco || model_local_or_eco) && cfg.effective_security_profile().route_refusal(DoorRoute::Local).is_none()
    };
    if !may_reroute_local && let Some(refusal) = every_route_refused(&cfg, &admitted.candidates) {
        let err = DoorFailure::security_profile_blocked(refusal);
        log_door_failure(
            &state,
            &admitted,
            admitted.primary,
            None,
            endpoint,
            "blocked",
            &err,
            0,
            Vec::new(),
            format!("Blocked by SecurityProfile ({}).", cfg.effective_security_profile().as_str()),
            started,
        );
        return err.into_http_response(anthropic);
    }
    let effective_permission = admitted.gateway_permission.unwrap_or(cfg.gateway_permission_mode);
    let read = match wire {
        WireFormat::Anthropic => AnthropicBridge::translate_request_with_policy(
            &raw_bytes,
            header_str(&headers, "anthropic-beta"),
            effective_permission,
        )
        .and_then(|t| Ok((t.openai_bytes.clone(), t.requested_model, t.streaming, Asked::read(&t.openai_bytes)?))),
        WireFormat::Responses => ResponsesBridge::translate_request(&raw_bytes)
            .and_then(|t| Ok((t.openai_bytes.clone(), t.requested_model, t.streaming, Asked::read(&t.openai_bytes)?))),
        WireFormat::ChatCompletions => Asked::read(&raw_bytes)
            .map(|a| { let (m, s) = (a.model.clone(), a.streaming); (raw_bytes.to_vec(), m, s, a) }),
        WireFormat::Completions => (|| -> Result<_, DoorFailure> {
            // Translate OpenAI legacy /v1/completions prompt payload into chat-completions envelope for unified firewall & spend enforcement.
            let v: Value = serde_json::from_slice(&raw_bytes)
                .map_err(|_| DoorFailure::invalid("Expected valid JSON body for /v1/completions."))?;
            let Some(obj) = v.as_object() else {
                return Err(DoorFailure::invalid("Expected JSON object body for /v1/completions."));
            };
            let m = obj.get("model").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let prompt_txt = match obj.get("prompt") {
                Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
                Some(Value::Array(arr)) if !arr.is_empty() => {
                    let parts: Vec<&str> = arr.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).collect();
                    if parts.len() != arr.len() {
                        return Err(DoorFailure::invalid("Field 'prompt' array must contain only non-empty strings."));
                    }
                    parts.join("\n")
                }
                _ => return Err(DoorFailure::invalid("Field 'prompt' is required and must be non-empty for /v1/completions.")),
            };
            let s = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
            let mut chat_obj = json!({"model": m, "messages": [{"role": "user", "content": prompt_txt}], "stream": s});
            if let Some(mt) = obj.get("max_tokens") { chat_obj["max_tokens"] = mt.clone(); }
            if let Some(t) = obj.get("temperature") { chat_obj["temperature"] = t.clone(); }
            let synth = serde_json::to_vec(&chat_obj).map_err(|e| DoorFailure::invalid(e.to_string()))?;
            Asked::read(&synth).map(|a| { let (mm, ss) = (a.model.clone(), a.streaming); (synth, mm, ss, a) })
        })(),
    };
    let (openai_bytes, requested_model, streaming, asked) = match read {
        Ok(r) => r,
        Err(e) => {
            if matches!(e.code, "provider_feature_requires_turbo" | "provider_feature_review_required") {
                log_door_failure(
                    &state, &admitted, admitted.primary, None, endpoint, "blocked",
                    &e, 0, Vec::new(), e.message.clone(), started,
                );
            }
            return e.into_http_response(anthropic);
        }
    };
    let shield_policy = cfg.privacy_shield_policy_for_project(admitted.project_id);
    if shield_policy.block_secrets
        && let Some(err) = check_blocked_secrets(&state, &admitted, &requested_model, endpoint, started, &[&raw_bytes, &openai_bytes])
    {
        return err.into_http_response(anthropic);
    }
    let session_key: SessionKey = (admitted.id, extract_session_id(&headers));
    let parsed_req_val = serde_json::from_slice::<Value>(&openai_bytes).unwrap_or(Value::Null);
    let first_sys_text = parsed_req_val
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|m| m.first())
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("system"))
        .and_then(|m| m.get("content").and_then(Value::as_str));
    let harness_kind = cloak_core::identify_harness(header_str(&headers, "user-agent"), first_sys_text);
    let side_call_hdr = header_str(&headers, "x-cloak-side-call").is_some_and(|v| matches!(v, "1" | "true"));
    let turn_kind = cloak_core::classify_turn_kind(&parsed_req_val, side_call_hdr);
    let (harness_key, prior_session) = {
        let mut g = state.lock_inner();
        let hk = g.harness_sessions.make_key(admitted.id, session_key.1.clone(), &parsed_req_val);
        let prev = g.harness_sessions.get(&hk, Instant::now());
        (hk, prev)
    };
    let mut admitted = admitted;
    let force_local_req = strict_project_agent || requests_local_only(&headers, &requested_model);
    if force_local_req {
        if strict_project_agent || admitted.primary.is_cloud() {
            admitted.model_override = None;
        }
        admitted.primary = DoorRoute::Local;
        admitted.candidates = vec![DoorRoute::Local];
    }
    let requests_economy = !force_local_req && (cloak_core::is_economy_auto_model(&requested_model) || is_economy_route_header(&headers));
    let mut economy_decision: Option<cloak_core::EconomyRouteDecision> = None;
    if requests_economy {
        let hdr_tid = header_str(&headers, "x-cloak-task-id").filter(|s| !s.is_empty());
        let tm_dir = state.taskmarket_data_dir();
        let margin_check = hdr_tid.and_then(|tid| cloak_core::check_task_margin_budget(&tm_dir, tid, 1));
        let margin_ok = margin_check.as_ref().is_none_or(|c| c.allowed);
        let prior_failures = header_str(&headers, "x-cloak-retry-count").or_else(|| header_str(&headers, "x-cloak-local-retry"))
            .and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let has_cloud = admitted.candidates.iter().any(|r| r.is_cloud());
        let local_list = state.models(DoorRoute::Local).await.ok();
        let local_ok = local_list.as_deref().and_then(ordered_ids).is_some_and(|o| !o.is_empty());
        if !margin_ok && !local_ok {
            let reason = margin_check.and_then(|c| c.reason).unwrap_or_else(|| {
                "Taskmarket worker margin cap reached and no local model is ready. \
                 Load a local model ($0) or raise workerMarginCapBps."
                    .into()
            });
            let err = DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", reason);
            log_door_failure(
                &state, &admitted, admitted.primary, Some(requested_model), endpoint, "blocked",
                &err, 0, Vec::new(), err.message.clone(), started,
            );
            return err.into_http_response(anthropic);
        }
        let (local_ctx, local_vision, local_tools) = local_list
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
            .and_then(|v| v.get("data").and_then(Value::as_array).and_then(|a| a.first()).cloned())
            .map(|first| {
                let ctx = first
                    .get("context_length")
                    .or_else(|| first.get("ctx_size"))
                    .and_then(Value::as_u64)
                    .map(|n| n.min(u32::MAX as u64) as u32);
                let vis = first.get("supports_vision").or_else(|| first.get("vision")).and_then(Value::as_bool).unwrap_or(true);
                let tls = first.get("supports_tools").or_else(|| first.get("tools")).and_then(Value::as_bool).unwrap_or(true);
                (ctx, vis, tls)
            })
            .unwrap_or((None, true, true));
        let mut econ_in = cloak_core::extract_economy_route_input(
            &openai_bytes, cfg.effective_security_profile(), cfg.offline_session_enforced,
            state.app_local_only(admitted.id), local_ok, has_cloud,
            local_ctx, local_vision, local_tools, prior_failures, margin_ok,
        );
        econ_in.turn_kind = turn_kind;
        econ_in.pinned_session_route = prior_session.as_ref().map(|s| s.active_route);
        let dec = cloak_core::classify_economy_turn(&econ_in);
        if dec.prefer_local_first {
            if admitted.primary.is_cloud() { admitted.model_override = None; }
            let mut reordered = vec![DoorRoute::Local];
            if dec.decision == cloak_core::EconomyDecisionKind::LocalZeroCost && margin_ok {
                for r in &admitted.candidates { if *r != DoorRoute::Local { reordered.push(*r); } }
            }
            admitted.primary = DoorRoute::Local;
            admitted.candidates = reordered;
        } else {
            let mut reordered: Vec<DoorRoute> = admitted.candidates.iter().copied().filter(|r| r.is_cloud()).collect();
            if !reordered.is_empty() {
                reordered.push(DoorRoute::Local);
                admitted.primary = reordered[0];
                admitted.candidates = reordered;
            }
        }
        economy_decision = Some(dec);
    } else if !force_local_req
        && matches!(turn_kind, cloak_core::TurnKind::ToolContinuation | cloak_core::TurnKind::SideCall)
        && let Some(prev) = prior_session.as_ref()
        && admitted.candidates.contains(&prev.active_route)
    {
        let mut sticky = vec![prev.active_route];
        for r in &admitted.candidates {
            if *r != prev.active_route { sticky.push(*r); }
        }
        admitted.primary = prev.active_route;
        admitted.candidates = sticky;
    }
    let mut nimbus_offload_reason: Option<&'static str> = None;
    if !force_local_req
        && admitted.primary == DoorRoute::Local
        && effective_permission != cloak_core::GatewayPermissionMode::RequestReview
        && let Some(cloud_route) = admitted.candidates.iter().copied().find(|r| r.is_cloud())
    {
        let est_prompt_tokens = (openai_bytes.len() / 4).max(1) as u64;
        let (local_q_tokens, active_elephants) = {
            let g = state.lock_inner();
            (g.local_uncached_prefill_tokens, g.local_active_elephants)
        };
        let total_uncached = local_q_tokens.saturating_add(est_prompt_tokens as usize);
        let est_local_ttft_ms = ((total_uncached as f64 / 800.0) * 1000.0).round() as u64;
        let eff_prof = cfg.effective_security_profile();
        let cloud_allowed = eff_prof.route_refusal(cloud_route).is_none();
        let cloud_cand = cloud_allowed.then(|| {
            let req_prof = if cloud_route == DoorRoute::Zkapi {
                cloak_core::SecurityProfile::AnonCloud
            } else {
                cloak_core::SecurityProfile::PrivateCloud
            };
            cloak_core::RouteCandidate {
                id: cloud_route.provider_name().into(),
                required_profile: req_prof,
                plaintext_access: Some(cloak_core::PlaintextBoundary::ServingHostOnly),
                attestation_scope: cloak_core::AttestationScope::None,
                attestation_verified_fresh: false,
                evidence_age_secs: None,
                retention_basis: cloak_core::RetentionBasis::ZeroRetentionContract,
                tor_supported: true,
                allows_account_key_custody_caveat: false,
                supports_tools: true,
                supports_streaming: true,
                healthy: true,
                estimated_latency_ms: 900,
                estimated_cost_micro_usd: 0,
            }
        });
        let reqs = cloak_core::RouteRequirements {
            active_profile: eff_prof,
            offline_session_enforced: cfg.offline_session_enforced,
            max_plaintext_boundary: cloak_core::PlaintextBoundary::ServingHostOnly,
            min_attestation_scope: cloak_core::AttestationScope::None,
            max_evidence_age_secs: 300,
            require_zero_retention_or_local: false,
            require_tor: eff_prof.enforces_tor_and_cover(),
            reject_account_custody_caveats: false,
            require_tools: false,
            require_streaming: streaming,
            local_redaction_succeeded: false,
        };
        let nimbus_in = cloak_core::NimbusCutoffInput {
            permission_mode: effective_permission,
            app_local_only: state.app_local_only(admitted.id),
            prompt_tokens: est_prompt_tokens,
            estimated_local_queue_ttft_ms: est_local_ttft_ms,
            estimated_cloud_ttft_ms: 900,
            active_local_elephants: active_elephants,
            ttft_sla_ms: cloak_core::DEFAULT_NIMBUS_TTFT_SLA_MS,
            max_offload_input_tokens: cloak_core::DEFAULT_NIMBUS_MAX_OFFLOAD_INPUT_TOKENS,
        };
        let n_dec = cloak_core::evaluate_local_nimbus_cutoff(&nimbus_in, cloud_cand.as_ref(), &reqs);
        if n_dec.should_offload {
            let mut reordered = vec![cloud_route];
            for r in &admitted.candidates {
                if *r != cloud_route {
                    reordered.push(*r);
                }
            }
            admitted.primary = cloud_route;
            admitted.candidates = reordered;
            nimbus_offload_reason = Some(n_dec.reason);
        }
    }
    let sticky_tool_loop = !force_local_req
        && matches!(turn_kind, cloak_core::TurnKind::ToolContinuation | cloak_core::TurnKind::SideCall)
        && prior_session.as_ref().is_some_and(|p| admitted.candidates.contains(&p.active_route));
    if !force_local_req
        && !sticky_tool_loop
        && nimbus_offload_reason.is_none()
        && admitted.primary != DoorRoute::Local
        && admitted.candidates.len() > 1
        && cfg.effective_security_profile() != cloak_core::SecurityProfile::LocalOnly
        && !cfg.offline_session_enforced
        && !state.app_local_only(admitted.id)
    {
        let est_prompt_tokens = (openai_bytes.len() / 4).max(1) as u64;
        let prompt_str = std::str::from_utf8(&openai_bytes).unwrap_or("");
        let spend_snap = state.spend_snapshot();
        let daily_cap = cfg.spend_policy.daily_limit_micro_usd;
        let daily_used_frac = (cfg.spend_policy.enabled && daily_cap > 0).then(|| {
            let used = spend_snap
                .spent_today_micro_usd
                .saturating_add(spend_snap.reserved_micro_usd);
            (used as f64) / (daily_cap as f64)
        });
        let eff_prof = cfg.effective_security_profile();
        let reqs = cloak_core::RouteRequirements {
            active_profile: eff_prof,
            offline_session_enforced: cfg.offline_session_enforced,
            max_plaintext_boundary: cloak_core::PlaintextBoundary::GatewayAndServingHost,
            min_attestation_scope: cloak_core::AttestationScope::None,
            max_evidence_age_secs: 300,
            require_zero_retention_or_local: false,
            require_tor: eff_prof.enforces_tor_and_cover(),
            reject_account_custody_caveats: false,
            require_tools: false,
            require_streaming: streaming,
            local_redaction_succeeded: false,
        };
        let now_rank = Instant::now();
        let hybrid_cands: Vec<(DoorRoute, cloak_core::HybridRouteCandidate)> = {
            let g = state.lock_inner();
            admitted
                .candidates
                .iter()
                .copied()
                .map(|r| {
                    let cand_model = preferred_model(&cfg, r).unwrap_or(requested_model.as_str());
                    let scope = crate::serving_router::PrefixCacheScope::from_labels(
                        admitted.id,
                        r.provider_name(),
                        cand_model,
                        0,
                    );
                    let cached_toks = g.prefix_memory.estimate_cached_tokens(&scope, prompt_str, now_rank) as u64;
                    let healthy = eff_prof.route_refusal(r).is_none()
                        && !g.provider_health.is_model_busy(r, cand_model, now_rank);
                    let cand = build_hybrid_candidate(
                        r,
                        healthy,
                        cached_toks,
                        daily_used_frac,
                        g.local_uncached_prefill_tokens,
                    );
                    (r, cand)
                })
                .collect()
        };
        let raw_cands: Vec<cloak_core::HybridRouteCandidate> =
            hybrid_cands.iter().map(|(_, c)| c.clone()).collect();
        if let Ok(Some((winner, _))) = cloak_core::select_hybrid_route(
            &raw_cands,
            &reqs,
            cloak_core::RetryPhase::PreAcceptTransportFailure,
            &[],
            est_prompt_tokens,
            512,
            cfg.routing_budget_alpha_pct,
        ) && let Some((win_route, _)) = hybrid_cands
            .iter()
            .find(|(_, c)| c.eligibility.id == winner.eligibility.id)
        {
            let mut reordered = vec![*win_route];
            for r in &admitted.candidates {
                if *r != *win_route {
                    reordered.push(*r);
                }
            }
            admitted.primary = *win_route;
            admitted.candidates = reordered;
        }
    }
    let exec_req = serde_json::from_slice::<Value>(&openai_bytes)
        .map(|v| extract_execution_requirements(&v, endpoint, false))
        .unwrap_or_default();
    let chosen = state.resolve_route_and_model(&admitted, &cfg, &requested_model, &exec_req, anthropic, strict_project_agent).await;
    let (route, list, model) = match chosen {
        Ok(c) => c,
        Err(err) => {
            log_door_failure(&state, &admitted, admitted.primary, Some(requested_model), endpoint, "error", &err, 0, Vec::new(), err.message.clone(), started);
            return err.into_http_response(anthropic);
        }
    };
    let model_label = if model == requested_model { requested_model.clone() } else { format!("{requested_model} → {model}") };
    let paranoid_consultation = cfg.paranoid_mode_enabled
        || header_str(&headers, "x-cloak-paranoid-consultation")
            .is_some_and(|v| matches!(v, "1" | "true"));
    if route.rewords() && !state.has_reworder() {
        let err: DoorFailure = RewriteStop::Stopped.into();
        log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "error", &err, 0, Vec::new(), err.message.clone(), started);
        return err.into_http_response(anthropic);
    }
    let paranoid_expected_sha = if paranoid_consultation && route.is_cloud() {
        match header_str(&headers, "x-cloak-paranoid-sha256")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sha) => Some(sha.to_string()),
            None => {
                let err = DoorFailure::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "paranoid_payload_rejected",
                    "Missing required x-cloak-paranoid-sha256 preview digest header; consultation blocked.",
                );
                log_door_failure(
                    &state, &admitted, route, Some(model_label), endpoint, "blocked", &err,
                    0, Vec::new(), "Blocked Paranoid consultation without preview digest.".into(), started,
                );
                return err.into_http_response(anthropic);
            }
        }
    } else {
        None
    };
    let (shield_input, reworded, identity) = if route.rewords() {
        // When the caller already reviewed the exact abstract question text (matching the
        // preview SHA-256), verify rewriter readiness above and skip double-rewriting after
        // approval so non-identity rewriters never silently mutate reviewed text or break
        // the preview-matches-wire digest. Unreviewed drafts still pass through the rewriter
        // and verify against the post-rewrite digest below.
        let skip_double_rewrite = paranoid_expected_sha
            .as_deref()
            .is_some_and(|sha| cloak_core::incoming_matches_reviewed_digest(&openai_bytes, sha));
        if skip_double_rewrite {
            (openai_bytes, 0, crate::sender::fresh_64_hex_identity())
        } else {
            match state.reworded(&session_key, &asked).await.and_then(|(id, msgs)| Ok((asked::with_messages(&openai_bytes, msgs)?, id))) {
                Ok((b, id)) => (
                    b,
                    asked.drafts(),
                    if paranoid_consultation { crate::sender::fresh_64_hex_identity() } else { id },
                ),
                Err(err) => {
                    log_door_failure(
                        &state,
                        &admitted,
                        route,
                        Some(model_label),
                        endpoint,
                        "error",
                        &err,
                        0,
                        Vec::new(),
                        err.message.clone(),
                        started,
                    );
                    return err.into_http_response(anthropic);
                }
            }
        }
    } else {
        // CDR-V1: Always supply a valid 64-hex Tor stream identity for cloud routes (never literal `"near"`).
        (openai_bytes, 0, if route == DoorRoute::Local {
            state.local_identity(&admitted, &headers, &list, &model).unwrap_or_else(|| "local".into())
        } else { crate::sender::fresh_64_hex_identity() })
    };
    let neural = state.neural_pii.get().cloned();
    // CDR-10: Offload synchronous neural PII detection onto `spawn_blocking` so Tokio workers never stall.
    let map_in = match state.try_lock_inner() {
        Ok(mut g) => g.touch_redaction_map(&session_key).clone(),
        Err(e) => return e.into_http_response(anthropic),
    };
    let mut policy_in = shield_policy.clone();
    if route == DoorRoute::Local {
        policy_in.neural_pii = false;
    }
    let protect_res = tokio::task::spawn_blocking(move || {
        let mut map = map_in;
        let res = PrivacyShield::protect_request_json_with_neural(&shield_input, &mut map, &policy_in, neural.as_deref());
        (res, map)
    }).await;
    let (protected_bytes, masked_count, degraded_reason) = match protect_res {
        Ok((Ok(p), updated_map)) => {
            *state.lock_inner().touch_redaction_map(&session_key) = updated_map;
            (p.data, p.masked_count, p.degraded_privacy_reason)
        }
        Ok((Err(PrivacyShieldError::SecretBlocked { kinds, message }), _)) => {
            return secret_refused(&state, &admitted, model_label, endpoint, started, kinds, message).into_http_response(anthropic);
        }
        Ok((Err(PrivacyShieldError::NeuralPiiUnavailable { message, .. }), _)) => {
            let err = DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "neural_pii_unavailable", message.clone());
            log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, 0, Vec::new(), message, started);
            return err.into_http_response(anthropic);
        }
        Ok((Err(PrivacyShieldError::InvalidJson(m)), _)) => return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_json", m).into_http_response(anthropic),
        Ok((Err(PrivacyShieldError::EncodeFailed(m)), _)) => return DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "shield_encode_failed", m).into_http_response(anthropic),
        Err(_) => return DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "shield_task_failed", "Privacy shield task failed.").into_http_response(anthropic),
    };
    let mut outbound_bytes = match asked::outbound(&protected_bytes, &model) { Ok(b) => b, Err(e) => return e.into_http_response(anthropic) };
    if let Some(expected_sha) = paranoid_expected_sha.as_deref()
        && let Err(reason) = cloak_core::verify_final_outbound_payload(
            &outbound_bytes,
            expected_sha,
            &shield_policy.private_terms,
            &shield_policy,
        )
    {
        let err = DoorFailure::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "paranoid_payload_rejected",
            reason,
        );
        log_door_failure(
            &state, &admitted, route, Some(model_label), endpoint, "blocked", &err,
            masked_count, Vec::new(), "Blocked Paranoid consultation payload.".into(), started,
        );
        return err.into_http_response(anthropic);
    }
    let header_lean = header_str(&headers, "x-cloak-lean").is_some_and(|v| matches!(v, "1" | "true" | "yes" | "on"));
    let eff_budget = header_str(&headers, "x-cloak-thinking-budget").and_then(|s| s.parse::<u32>().ok()).or(admitted.thinking_budget_tokens);
    let rep_guard = admitted.repetition_guard_enabled || header_str(&headers, "x-cloak-repetition-guard").is_some_and(|v| matches!(v, "1" | "true" | "on"));
    let mut lean_tokens_saved = 0usize;
    let mut kept_lean_tools: Option<Vec<String>> = None;
    let (prior_switches, same_target, pinned_lean_tools) = match prior_session.as_ref() {
        Some(prev) => (
            prev.switches,
            prev.active_route == route && prev.active_model == model,
            prev.lean_tool_snapshot.clone(),
        ),
        None => (0, true, None),
    };
    let effective_switches = prior_switches.saturating_add(u32::from(!same_target));
    let mut resolved_effort: Option<String> = None;
    if paranoid_expected_sha.is_none()
        && let Ok(mut adapt_val) = serde_json::from_slice::<Value>(&outbound_bytes)
    {
        let mut adapted = cloak_core::normalize_inline_system_messages(&mut adapt_val) > 0;
        let keep_last = turn_kind == cloak_core::TurnKind::ToolContinuation && same_target;
        adapted |= cloak_core::strip_foreign_thinking_blocks(&mut adapt_val, effective_switches, keep_last) > 0;
        let target_vision = model_supports_vision_in_list(&list, &model);
        adapted |= cloak_core::degrade_historical_tool_images(&mut adapt_val, target_vision) > 0;
        let req_effort = adapt_val
            .get("reasoning_effort")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if let Some(ref eff) = req_effort {
            match cloak_core::resolve_effort_for_route(Some(eff), cloak_core::route_effort_map(route)) {
                Ok(Some(mapped)) => {
                    if mapped != *eff
                        && let Some(obj) = adapt_val.as_object_mut()
                    {
                        obj.insert("reasoning_effort".into(), Value::String(mapped.clone()));
                        adapted = true;
                    }
                    resolved_effort = Some(mapped);
                }
                Ok(None) => {}
                Err(msg) => {
                    let err = DoorFailure::invalid(msg);
                    log_door_failure(
                        &state, &admitted, route, Some(model_label), endpoint, "blocked",
                        &err, masked_count, Vec::new(), err.message.clone(), started,
                    );
                    return err.into_http_response(anthropic);
                }
            }
        }
        if adapted && let Ok(enc) = serde_json::to_vec(&adapt_val) {
            outbound_bytes = enc;
        }
    }
    if route == DoorRoute::Local && (admitted.lean_local_mode || header_lean) {
        let pruned = cloak_core::prune_request_for_lean_local_for_harness(
            &outbound_bytes,
            harness_kind,
            pinned_lean_tools.as_deref(),
            &[],
        );
        if pruned.estimated_tokens_saved > 0 {
            outbound_bytes = pruned.data_utf8.into_bytes();
            lean_tokens_saved = pruned.estimated_tokens_saved;
            kept_lean_tools = Some(cloak_core::extract_declared_tool_names(&outbound_bytes));
        }
    }
    if route == DoorRoute::Local && eff_budget.is_some() {
        let (patched, _) = cloak_core::apply_thinking_budget_to_request(&outbound_bytes, eff_budget);
        outbound_bytes = patched;
    }
    let declared_tools = if route == DoorRoute::Local {
        cloak_core::extract_declared_tool_names(&outbound_bytes)
    } else { Vec::new() };
    let header_task_id: Option<String> = header_str(&headers, "x-cloak-task-id").filter(|s| !s.is_empty()).map(|s| s.chars().take(64).collect());
    let tm_data_dir: Option<PathBuf> = header_task_id.as_ref().map(|_| state.taskmarket_data_dir());
    let pricing = Pricing::in_list(&list, &model);
    let mut reservation_id = None;
    let mut held_micro_usd_est: u64 = 50_000;
    let mut open_hold: Option<OpenHold> = None;
    let mut perm_hold: Option<OpenPermissionHold> = None;
    let mut margin_hold: Option<OpenTaskMarginHold> = None;
    let reject_before_send = |reservation_id: Option<Uuid>,
                              perm_hold: &mut Option<OpenPermissionHold>,
                              margin_hold: &mut Option<OpenTaskMarginHold>,
                              err: DoorFailure,
                              note: Option<String>| {
        finalize_unsettled_holds(&state, reservation_id, perm_hold, margin_hold, true, false, false);
        let summary = note.unwrap_or_else(|| err.message.clone());
        log_door_failure(&state, &admitted, route, Some(model_label.clone()), endpoint, "blocked", &err, masked_count, Vec::new(), summary, started);
        err.into_http_response(anthropic)
    };
    if route == DoorRoute::Pearl
        && let Ok(snap) = cloak_core::parse_models_response(&list, state.config().pearl_residency, String::new(), String::new(), Utc::now())
        && let Ok(rec) = cloak_core::resolve_model_strict(&snap, &model)
        && let Ok(req_val) = serde_json::from_slice::<Value>(&outbound_bytes)
        && let Err(e) = cloak_core::validate_pearl_request_capabilities(rec, &req_val)
    {
        return reject_before_send(
            None, &mut perm_hold, &mut margin_hold,
            DoorFailure::new(StatusCode::UNPROCESSABLE_ENTITY, e.code(), e.to_string()),
            None,
        );
    }
    if route.uses_spend_ledger() {
        let perm_rem = admitted.app_id().and_then(|id| state.context_backend.get().and_then(|b| b.active_inference_budget_remaining_micro_usd(id)));
        if perm_rem == Some(0) {
            return reject_before_send(
                None, &mut perm_hold, &mut margin_hold,
                DoorFailure::new(
                    StatusCode::FORBIDDEN,
                    "permission_budget_exhausted",
                    "This app's temporary permission inference budget has been exhausted.",
                ),
                None,
            );
        }
        let task_margin_rem = match (header_task_id.as_deref(), tm_data_dir.as_deref()) {
            (Some(tid), Some(dir)) => cloak_core::check_task_margin_budget(dir, tid, 1).map(|c| (c.allowed, c.remaining_micro_usd, c.reason)),
            _ => None,
        };
        if let Some((false, _, reason)) = task_margin_rem {
            let msg = reason.unwrap_or_else(|| {
                "Taskmarket worker margin cap reached; switch to Local AI ($0).".into()
            });
            return reject_before_send(
                None, &mut perm_hold, &mut margin_hold,
                DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", msg),
                None,
            );
        }
        let (decision, held_micro_usd) = {
            let mut g = match state.try_lock_inner() { Ok(g) => g, Err(e) => return e.into_http_response(anthropic) };
            let (funding_kind, network, provider, asset) = match (route, g.config.venice_pays) {
                (DoorRoute::Zkapi, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Ethereum), "zkapi", "ETH"),
                (DoorRoute::Venice, VenicePays::Key) => (SpendFundingKind::AccountCredit, None, "venice", "Venice credits"),
                (DoorRoute::Venice, VenicePays::Wallet) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "venice", "USDC"),
                (DoorRoute::Surplus, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "surplus", "USDC"),
                (DoorRoute::BoundlessX402, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "boundless_x402", "USDC"),
                (DoorRoute::Near, _) => (SpendFundingKind::AccountCredit, None, "near", "NEAR credits"),
                (DoorRoute::PrimeInference, _) => (SpendFundingKind::AccountCredit, None, "prime_inference", "Prime credits"),
                (DoorRoute::OpenRouter, _) => (SpendFundingKind::AccountCredit, None, "openrouter", "OpenRouter credits"),
                (DoorRoute::Engy, _) => (SpendFundingKind::AccountCredit, None, "engy", "Engy credits"),
                (DoorRoute::BoundlessKey, _) => (SpendFundingKind::AccountCredit, None, "boundless_key", "Boundless credits"),
                (DoorRoute::DeepInfra, _) => (SpendFundingKind::AccountCredit, None, "deepinfra", "DeepInfra credits"),
                (DoorRoute::AkashMl, _) => (SpendFundingKind::AccountCredit, None, "akashml", "AkashML credits"),
                (DoorRoute::Malibu, _) => (SpendFundingKind::AccountCredit, None, "malibu", "Malibu quota"),
                (DoorRoute::Gray, _) => (SpendFundingKind::AccountCredit, None, "gray", "Gray gCREDIT"),
                (DoorRoute::Antseed, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "antseed", "USDC"),
                (DoorRoute::Chutes, _) => (SpendFundingKind::AccountCredit, None, "chutes", "Chutes credits"),
                (DoorRoute::OrbioIncognito, _) => (SpendFundingKind::AccountCredit, None, "orbio_incognito", "Orbio USD"),
                (DoorRoute::OrbioGateway, _) => (SpendFundingKind::AccountCredit, None, "orbio_gateway", "Orbio USD"),
                (DoorRoute::OpenGradientPrivate, _) => (SpendFundingKind::AccountCredit, None, "opengradient_private", "OpenGradient account"),
                (DoorRoute::OpenGradientVerified, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "opengradient_verified", "OPG"),
                (DoorRoute::Phala, _) => (SpendFundingKind::AccountCredit, None, "phala", "Phala credits"),
                (DoorRoute::Pearl, _) => (SpendFundingKind::AccountCredit, None, "pearl", "Pearl USD credits"),
                (DoorRoute::Blackthorn, _) => (SpendFundingKind::AccountCredit, None, "blackthorn", "Blackthorn credits"),
                (DoorRoute::Tempo | DoorRoute::Local, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Tempo), "boundless", "USDC.e"),
            };
            let policy = g.config.spend_policy.clone();
            let base_cap = spend_cap(&g.spend_ledger.snapshot(Utc::now()), &policy, &admitted);
            let task_rem = task_margin_rem.map(|(_, rem, _)| rem);
            let cap = [base_cap, perm_rem, task_rem].into_iter().flatten().min();
            let (capped, hold) = hold::plan(outbound_bytes, pricing, cap);
            if perm_rem.is_some_and(|rem| hold > rem) {
                drop(g);
                return reject_before_send(
                    None, &mut perm_hold, &mut margin_hold,
                    DoorFailure::new(
                        StatusCode::FORBIDDEN,
                        "permission_budget_exhausted",
                        "This request exceeds the remaining temporary permission inference budget.",
                    ),
                    None,
                );
            }
            if let (Some(tid), Some(dir)) = (header_task_id.as_deref(), tm_data_dir.as_deref())
                && let Some(chk) = cloak_core::reserve_task_margin_budget(dir, tid, hold)
            {
                if !chk.allowed {
                    drop(g);
                    let msg = chk
                        .reason
                        .unwrap_or_else(|| "Taskmarket worker margin cap exceeded.".into());
                    return reject_before_send(
                        None, &mut perm_hold, &mut margin_hold,
                        DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", msg),
                        None,
                    );
                }
                margin_hold = Some(OpenTaskMarginHold { dir: dir.to_path_buf(), task_id: tid.to_string(), held: hold, active: true });
            }
            outbound_bytes = capped;
            let was_rewritten = route.rewords() && reworded > 0;
            let leaves_label = match (was_rewritten, shield_policy.mask_entities) {
                (true, true) => "Rewritten & alias-shielded prompt",
                (true, false) => "Rewritten prompt only",
                (false, true) => "Original prompt (alias-shielded, not rewritten)",
                (false, false) => "Original prompt (not rewritten)",
            };
            let quote = SpendQuote {
                idempotency_key: Uuid::new_v4().to_string(), app_id: admitted.app_id(),
                service: format!("Connected App · {}", admitted.name), provider: provider.into(), recipient: None,
                network, expected_chain_id: network.map(|n| n.chain_id()), funding_kind, asset: asset.into(), max_micro_usd: hold,
                leaves_this_device: leaves_label.into(),
            };
            (
                g.spend_ledger.authorize(&quote, &policy, admitted.app_daily_limit, admitted.app_monthly_limit, admitted.app_per_call_limit, Utc::now()),
                hold,
            )
        };
        match decision {
            SpendDecision::Approved { reservation_id: id } => {
                held_micro_usd_est = held_micro_usd.max(1);
                if let (Some(app_id), Some(backend)) = (admitted.app_id(), state.context_backend.get()) {
                    match backend.reserve_inference_budget(app_id, held_micro_usd) {
                        Ok(Some(hold_id)) => {
                            perm_hold = Some(OpenPermissionHold { backend: Arc::clone(backend), id: Some(hold_id) });
                        }
                        Ok(None) => {}
                        Err(msg) => {
                            return reject_before_send(
                                Some(id), &mut perm_hold, &mut margin_hold,
                                DoorFailure::new(StatusCode::FORBIDDEN, "permission_budget_exhausted", msg),
                                None,
                            );
                        }
                    }
                }
                reservation_id = Some(id);
                open_hold = Some(OpenHold { state: state.clone(), id });
            }
            SpendDecision::IdempotentReplay { .. } => {
                if let Some(mh) = margin_hold.as_mut() { mh.release(); }
                return DoorFailure::new(
                    StatusCode::CONFLICT,
                    "duplicate_request",
                    "This payment authorization was already settled.",
                )
                .into_http_response(anthropic);
            }
            SpendDecision::Rejected(rej) => {
                let code = rej.door_error_code();
                let err = DoorFailure::new(StatusCode::from_u16(rej.door_http_status()).unwrap_or(StatusCode::PAYMENT_REQUIRED), code, rej.to_string());
                return reject_before_send(
                    None, &mut perm_hold, &mut margin_hold,
                    err, Some(format!("SpendGuard rejected request ({code}).")),
                );
            }
        }
    }
    // Re-check live effective SecurityProfile right before send for ALL callers (including guest agents).
    if let Some(refusal) = state.config().effective_security_profile().route_refusal(route) {
        return reject_before_send(
            reservation_id,
            &mut perm_hold,
            &mut margin_hold,
            DoorFailure::security_profile_blocked(refusal),
            None,
        );
    }
    if !admitted.agent && let Some(err) = state.refusal_before_send(admitted.id, route) {
        return reject_before_send(reservation_id, &mut perm_hold, &mut margin_hold, err, None);
    }
    if route == DoorRoute::OrbioIncognito && streaming {
        return reject_before_send(
            reservation_id, &mut perm_hold, &mut margin_hold,
            DoorFailure::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "capability_unsupported",
                "Orbio Incognito does not support streaming (`stream: true`). \
                 Select Orbio Gateway explicitly for streaming.",
            ),
            None,
        );
    }
    let pearl_data_dir = (route == DoorRoute::Pearl).then(|| state.taskmarket_data_dir());
    let mut pearl_guard = if let Some(ref pdir) = pearl_data_dir {
        match cloak_core::PearlReservationGuard::reserve(pdir, held_micro_usd_est) {
            Ok(mut g) => {
                g.set_privacy_masked_count(masked_count.min(u32::MAX as usize) as u32);
                Some(g)
            }
            Err(e) => {
                return reject_before_send(
                    reservation_id,
                    &mut perm_hold,
                    &mut margin_hold,
                    DoorFailure::new(
                        StatusCode::from_u16(e.http_status()).unwrap_or(StatusCode::PAYMENT_REQUIRED),
                        e.code(),
                        e.to_string(),
                    ),
                    None,
                );
            }
        }
    } else {
        None
    };
    let (mut prefix_lease, prefix_hit_tokens) = {
        let prompt_str = std::str::from_utf8(&outbound_bytes).unwrap_or("");
        let est_tokens = (outbound_bytes.len() / 4).max(1);
        let scope = crate::serving_router::PrefixCacheScope::from_labels(
            admitted.id,
            route.provider_name(),
            &model,
            0,
        );
        let (lease_id, hit_tokens) = {
            let mut g = state.lock_inner();
            let (lid, hit) = g.prefix_memory.register_pending(&scope, prompt_str, Instant::now());
            if route == DoorRoute::Local {
                let uncached = est_tokens.saturating_sub(hit);
                let is_elephant = uncached >= crate::serving_router::ELEPHANT_PREFILL_THRESHOLD_TOKENS;
                g.local_uncached_prefill_tokens = g.local_uncached_prefill_tokens.saturating_add(uncached);
                if is_elephant {
                    g.local_active_elephants = g.local_active_elephants.saturating_add(1);
                }
                (lid, hit)
            } else {
                (lid, hit)
            }
        };
        let local_uncached = if route == DoorRoute::Local {
            est_tokens.saturating_sub(hit_tokens)
        } else {
            0
        };
        let local_elephant =
            route == DoorRoute::Local && local_uncached >= crate::serving_router::ELEPHANT_PREFILL_THRESHOLD_TOKENS;
        (
            OpenPrefixLease {
                state: state.clone(),
                lease_id,
                local_uncached,
                local_elephant,
                prefill_released: route != DoorRoute::Local,
                finalized: false,
            },
            hit_tokens,
        )
    };
    let is_streaming_compat = streaming
        && matches!(wire, WireFormat::ChatCompletions)
        && (matches!(route, DoorRoute::Local | DoorRoute::Near | DoorRoute::Venice | DoorRoute::Surplus | DoorRoute::BoundlessX402)
            || crate::cloud::CompositeUpstreamAdapter::is_compat_route(route));
    let mut payment = RequestPayment { reserved_micro_usd: held_micro_usd_est, debit: None };
    if is_streaming_compat {
        let map = shield_policy.mask_entities.then(|| state.lock_inner().redaction_maps.get(&session_key).cloned()).flatten();
        if let Some(ref mut g) = pearl_guard { g.mark_sent(); }
        let mut rx = match state.upstream.complete_stream_reserved(route, outbound_bytes, &identity, map, &mut payment).await {
            Ok(rx) => rx,
            Err(err) => {
                if let Some(ref pdir) = pearl_data_dir {
                    settle_pearl_door_guard(
                        &mut pearl_guard, pdir, &model, None, None, None, None, "failed", false, false,
                        hold::nothing_charged(&err),
                        &format!("Door Pearl stream error ({}): {}", err.code, err.message),
                    );
                }
                return handle_upstream_failure(
                    &state, &admitted, route, &model, model_label, endpoint, &session_key,
                    reservation_id, &mut perm_hold, &mut margin_hold, masked_count, started,
                    anthropic, err,
                )
                .await;
            }
        };
        let (tx, body_rx) = mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(32);
        let (st, m_id, m_lbl, ep, sk, hk_stream, kt_stream, eff_stream) = (
            state.clone(),
            model.clone(),
            model_label.clone(),
            endpoint.to_string(),
            session_key.clone(),
            harness_key.clone(),
            kept_lean_tools.clone(),
            resolved_effort.clone(),
        );
        let stream_spend_policy = cfg.spend_policy.clone();
        let stream_perm_mode = effective_permission;
        tokio::spawn(async move {
            let _hold = open_hold;
            let mut p_lease = prefix_lease;
            let mut ph = perm_hold;
            let mut pguard = pearl_guard;
            let mut mh = margin_hold;
            let (mut settled, mut saw_output, mut uncharged_err, mut client_disconnected) = (false, false, false, false);
            let (mut p_host, mut p_req_id, mut p_usage): (Option<String>, Option<String>, Option<cloak_core::NormalizedTokenUsage>) = (None, None, None);
            while let Some(ev) = {
                tokio::select! {
                    biased;
                    _ = tx.closed(), if matches!(route, DoorRoute::Local | DoorRoute::Near | DoorRoute::Venice) => {
                        client_disconnected = true;
                        None
                    }
                    event = rx.recv() => event,
                }
            } {
                match &ev {
                    // Keep partial arguments internal until the entire batch has finished.
                    StreamEvent::Started { upstream_request_id, served_host, .. } => {
                        if !served_host.is_empty() { p_host = Some(served_host.clone()); }
                        if upstream_request_id.is_some() { p_req_id = upstream_request_id.clone(); }
                    }
                    StreamEvent::ToolCallDelta { .. } => {
                        p_lease.mark_first_token();
                        saw_output = true;
                        continue;
                    }
                    StreamEvent::TextDelta { .. } | StreamEvent::ReasoningDelta { .. } => {
                        p_lease.mark_first_token();
                        saw_output = true;
                    }
                    StreamEvent::UsageUpdate { usage, .. } => { p_usage = Some(usage.clone()); }
                    StreamEvent::Failed { code, .. } => {
                        if route != DoorRoute::BoundlessX402 && !saw_output && hold::is_uncharged_stream_error_code(code) {
                            uncharged_err = true;
                        }
                        st.record_outcome(route, Some(&m_id), Some(code), is_accepted_paid_work_uncertain(code, reservation_id.is_some()));
                        if leaves_tor_circuit_in_doubt(code) { st.rotate_identity(&sk).await; }
                    }
                    _ => {}
                }
                let mut stream_budget_json: Option<Value> = None;
                if let StreamEvent::Completed { ref usage, cost, .. } = ev {
                    let mut p_cost: Option<u64> = None;
                    if let Some(u) = usage { p_usage = Some(u.clone()); }
                    if let Some(res_id) = reservation_id {
                        let outcome = if route == DoorRoute::BoundlessX402 {
                            payment.reported_debit()
                        } else if let Some(vc) = cost && let Some(compute_micro_usd) = vc.total_compute_micro_usd() {
                            hold::ChargeOutcome::Reported { compute_micro_usd, diem_micro_usd: vc.diem_micro_units(), usd_micro_usd: vc.usd_micro_units() }
                        } else {
                            let synth = serde_json::to_vec(&json!({"usage": usage.as_ref().map(|u| json!({"prompt_tokens": u.prompt_tokens, "completion_tokens": u.completion_tokens}))})).unwrap_or_default();
                            hold::charge_detailed(&synth, pricing, route)
                        };
                        p_cost = match outcome {
                            hold::ChargeOutcome::Reported { compute_micro_usd, .. }
                            | hold::ChargeOutcome::Estimated { compute_micro_usd }
                                if compute_micro_usd > 0 => Some(compute_micro_usd),
                            _ => None,
                        };
                        settle_charge_outcome(
                            &st, res_id, outcome, payment.debit.take().map(|(tx, _)| tx), &mut ph, &mut mh, None,
                            header_task_id.as_deref(), tm_data_dir.as_deref(), &admitted.name,
                        );
                    }
                    if let Some(ref pdir) = pearl_data_dir {
                        settle_pearl_door_guard(&mut pguard, pdir, &m_id, p_host.as_deref(), p_req_id.as_deref(), p_usage.as_ref(), p_cost, "completed", false, false, false, &format!("Connected App ({}) streamed via Pearl", admitted.name));
                    }
                    st.record_outcome(route, Some(&m_id), None, false);
                    p_lease.commit_success();
                    let s_act = st.lock_inner().harness_sessions.record_completion(
                        cloak_core::SessionCompletionRecord {
                            key: hk_stream.clone(),
                            turn: turn_kind,
                            route,
                            model: m_id.clone(),
                            effort: eff_stream.clone(),
                            lean_tools: kt_stream.clone(),
                            now: Instant::now(),
                        },
                    );
                    let snap = st.spend_snapshot();
                    stream_budget_json = Some(build_cloak_budget_json(
                        &snap, &stream_spend_policy, p_cost.unwrap_or(0), route, turn_kind, s_act, stream_perm_mode,
                    ));
                    let cache_note = format_cache_note(usage.as_ref());
                    record_answered_activity(&st, &admitted, route, m_lbl.clone(), ep.clone(), masked_count, 0, format!("Streamed via {} ({masked_count} masked){cache_note}.", route.provider_name()), started, usage.as_ref());
                    settled = true;
                }
                if let Some(frame) = crate::provider_stream::encode_gateway_frame_with_budget(
                    &m_id,
                    &ev,
                    stream_budget_json.as_ref(),
                ) && tx.send(Ok(bytes::Bytes::from(frame))).await.is_err()
                {
                    client_disconnected = true;
                    break;
                }
                if matches!(ev, StreamEvent::Completed { .. } | StreamEvent::Cancelled { .. } | StreamEvent::Failed { .. }) {
                    break;
                }
            }
            if !settled {
                finalize_unsettled_holds(&st, reservation_id, &mut ph, &mut mh, uncharged_err, true, true);
                if let Some(ref pdir) = pearl_data_dir {
                    let p_status = if client_disconnected {
                        "client_stopped"
                    } else if saw_output {
                        "partial_stream"
                    } else {
                        "failed"
                    };
                    settle_pearl_door_guard(
                        &mut pguard, pdir, &m_id, p_host.as_deref(), p_req_id.as_deref(),
                        p_usage.as_ref(), None, p_status, saw_output && !client_disconnected,
                        client_disconnected, uncharged_err,
                        &format!("Connected App ({}) Pearl stream {p_status}", admitted.name),
                    );
                }
                // SM-02: Always record an ActivityEntryDto on non-completed streams (client stop / partial stream).
                let (stage, err_code, summary) = if client_disconnected {
                    ("cancelled", "client_stream_stopped", format!("Client stream stopped on {} ({}).", route.provider_name(), if uncharged_err { "released" } else { "upstream charge ambiguous" }))
                } else if saw_output {
                    ("error", "partial_stream", format!("Partial stream ended early on {} ({}).", route.provider_name(), if uncharged_err { "released" } else { "upstream charge ambiguous" }))
                } else {
                    ("error", "stream_failed", format!("Stream failed on {}.", route.provider_name()))
                };
                let fail = DoorFailure::new(StatusCode::BAD_GATEWAY, err_code, summary.clone());
                log_door_failure(&st, &admitted, route, Some(m_lbl), &ep, stage, &fail, masked_count, Vec::new(), summary, started);
            }
        });
        struct RxStream(mpsc::Receiver<Result<bytes::Bytes, std::io::Error>>);
        impl futures_core::Stream for RxStream {
            type Item = Result<bytes::Bytes, std::io::Error>;
            fn poll_next(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> { self.0.poll_recv(cx) }
        }
        let mut resp = Response::new(Body::from_stream(RxStream(body_rx)));
        let pre_snap = state.spend_snapshot();
        let planned_action = if turn_kind == cloak_core::TurnKind::SideCall {
            cloak_core::SessionAction::SideCall
        } else if prior_session.is_none() {
            cloak_core::SessionAction::New
        } else if same_target {
            cloak_core::SessionAction::Keep
        } else if turn_kind == cloak_core::TurnKind::ToolContinuation {
            cloak_core::SessionAction::ForcedSwitch
        } else {
            cloak_core::SessionAction::TurnSwitch
        };
        apply_no_store_headers(resp.headers_mut(), "text/event-stream; charset=utf-8");
        apply_cloak_response_headers(resp.headers_mut(), economy_decision.as_ref(), degraded_reason.is_some());
        apply_harness_budget_headers(
            resp.headers_mut(),
            &pre_snap,
            &cfg.spend_policy,
            0,
            turn_kind,
            planned_action,
            effective_permission,
        );
        apply_prefix_offload_headers(resp.headers_mut(), prefix_hit_tokens, nimbus_offload_reason);
        return resp;
    }
    let raw_completion = {
        if let Some(ref mut g) = pearl_guard { g.mark_sent(); }
        let raw = match state.upstream.complete_reserved(route, outbound_bytes, &identity, &mut payment).await {
            Ok(b) => b,
            Err(err) => {
                if let Some(ref pdir) = pearl_data_dir {
                    settle_pearl_door_guard(
                        &mut pearl_guard, pdir, &model, None, None, None, None, "failed", false, false,
                        hold::nothing_charged(&err),
                        &format!("Door Pearl error ({}): {}", err.code, err.message),
                    );
                }
                return handle_upstream_failure(
                    &state, &admitted, route, &model, model_label, endpoint, &session_key,
                    reservation_id, &mut perm_hold, &mut margin_hold, masked_count, started,
                    anthropic, err,
                )
                .await;
            }
        };
        let mut out = if route == DoorRoute::Local && !strict_project_agent && !declared_tools.is_empty() {
            let healed = cloak_core::heal_local_completion_tool_calls(&raw, &declared_tools, shield_policy.block_secrets);
            if healed.healed_count > 0 || healed.stripped_markup_count > 0 {
                healed.data_utf8.into_bytes()
            } else { raw }
        } else { raw };
        if route == DoorRoute::Local && rep_guard {
            let (trimmed, _) = cloak_core::guard_completion_json_loops(&out);
            out = trimmed;
        }
        out
    };
    let _ = lean_tokens_saved;
    let parsed_usage = serde_json::from_slice::<Value>(&raw_completion).ok()
        .and_then(|v| v.get("usage").and_then(cloak_core::NormalizedTokenUsage::from_usage_value));
    let settlement = reservation_id.map(|id| {
        let outcome = if route == DoorRoute::BoundlessX402 {
            payment.reported_debit()
        } else {
            hold::charge_detailed(&raw_completion, pricing, route)
        };
        (id, outcome)
    });
    let answered = if route == DoorRoute::Venice && names_other_model(&raw_completion, &model) {
        Err(venice_other_model())
    } else {
        let map = shield_policy.mask_entities.then(|| state.lock_inner().redaction_maps.get(&session_key).cloned()).flatten();
        let (final_openai, restored) = match map {
            Some(m) => PrivacyShield::restore_completion_json(&raw_completion, &m),
            None => (raw_completion, 0),
        };
        let shaped = match wire {
            WireFormat::Anthropic => AnthropicBridge::translate_response(&final_openai, &requested_model, streaming),
            WireFormat::Responses => ResponsesBridge::translate_response(&final_openai, &requested_model, streaming),
            WireFormat::Completions => translate_legacy_completions_response(&final_openai, &requested_model, streaming),
            WireFormat::ChatCompletions => asked::answer(final_openai, streaming),
        };
        shaped.map(|(ct, b)| (ct, b, restored))
    };
    match answered {
        Ok((content_type, response_body, restored_count)) => {
            let p_cost = settlement.as_ref().and_then(|(_, outcome)| match outcome {
                hold::ChargeOutcome::Reported { compute_micro_usd, .. } | hold::ChargeOutcome::Estimated { compute_micro_usd } if *compute_micro_usd > 0 => Some(*compute_micro_usd),
                _ => None,
            });
            if let Some((res_id, outcome)) = settlement {
                settle_charge_outcome(
                    &state, res_id, outcome, payment.debit.map(|(tx, _)| tx), &mut perm_hold, &mut margin_hold,
                    admitted.app_id(), header_task_id.as_deref(), tm_data_dir.as_deref(),
                    &admitted.name,
                );
            }
            if let Some(ref pdir) = pearl_data_dir {
                settle_pearl_door_guard(&mut pearl_guard, pdir, &model, None, None, parsed_usage.as_ref(), p_cost, "completed", false, false, false, &format!("Connected App ({}) completed via Pearl", admitted.name));
            }
            state.record_outcome(route, Some(&model), None, false);
            prefix_lease.commit_success();
            let session_action = state.lock_inner().harness_sessions.record_completion(
                cloak_core::SessionCompletionRecord {
                    key: harness_key,
                    turn: turn_kind,
                    route,
                    model: model.clone(),
                    effort: resolved_effort,
                    lean_tools: kept_lean_tools,
                    now: Instant::now(),
                },
            );
            let spend_snap = state.spend_snapshot();
            let cost_micro = p_cost.unwrap_or(0);
            let response_body = if matches!(wire, WireFormat::ChatCompletions | WireFormat::Responses) && !streaming {
                let budget_val = build_cloak_budget_json(
                    &spend_snap, &cfg.spend_policy, cost_micro, route, turn_kind, session_action, effective_permission,
                );
                inject_cloak_budget_into_json(response_body, budget_val)
            } else {
                response_body
            };
            let deg = if degraded_reason.is_some() { " [regex-only fallback]" } else { "" };
            let cache_note = format_cache_note(parsed_usage.as_ref());
            record_answered_activity(&state, &admitted, route, model_label, endpoint.into(), masked_count, restored_count, format!("Answered via {} ({reworded} reworded, {masked_count} masked, {restored_count} restored){cache_note}{deg}.", route.provider_name()), started, parsed_usage.as_ref());
            let mut resp = ok_response(content_type, response_body);
            if let Some(pct) = parsed_usage.as_ref().and_then(cloak_core::NormalizedTokenUsage::cache_hit_percent)
                && let Ok(hv) = HeaderValue::from_str(&pct.to_string())
            {
                resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-cloak-prompt-cache-hit-pct"), hv);
            }
            apply_cloak_response_headers(resp.headers_mut(), economy_decision.as_ref(), degraded_reason.is_some());
            apply_harness_budget_headers(
                resp.headers_mut(),
                &spend_snap,
                &cfg.spend_policy,
                cost_micro,
                turn_kind,
                session_action,
                effective_permission,
            );
            apply_prefix_offload_headers(resp.headers_mut(), prefix_hit_tokens, nimbus_offload_reason);
            resp
        }
        Err(err) => {
            finalize_unsettled_holds(
                &state, settlement.map(|(id, _)| id), &mut perm_hold, &mut margin_hold,
                false, false, false,
            );
            if let Some(ref pdir) = pearl_data_dir {
                settle_pearl_door_guard(
                    &mut pearl_guard, pdir, &model, None, None, parsed_usage.as_ref(), None,
                    "failed", false, false, false,
                    &format!("Connected App ({}) Pearl response error: {}", admitted.name, err.message),
                );
            }
            log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "error", &err, masked_count, Vec::new(), err.message.clone(), started);
            err.into_http_response(anthropic)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn settle_pearl_door_guard(
    guard: &mut Option<cloak_core::PearlReservationGuard>,
    data_dir: &Path,
    model_id: &str,
    served_host: Option<&str>,
    upstream_request_id: Option<&str>,
    usage: Option<&cloak_core::NormalizedTokenUsage>,
    estimated_micro_usd: Option<u64>,
    status: &str,
    partial_stream: bool,
    client_stopped: bool,
    pre_charge: bool,
    raw_summary: &str,
) {
    let Some(mut active) = guard.take() else { return; };
    if pre_charge {
        let _ = active.release_pre_charge();
        return;
    }
    let st = cloak_core::load_pearl_state(data_dir);
    let fallback_host = st
        .profile
        .resolved_base_url()
        .ok()
        .and_then(|u| reqwest::Url::parse(&u).ok().and_then(|p| p.host_str().map(str::to_string)))
        .unwrap_or_else(|| "inference.pearlresearch.ai".into());
    let endpoint_host = served_host.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback_host.as_str());
    let receipt = cloak_core::PearlUsageReceipt::new_redacted(
        &st.profile,
        cloak_core::PearlReceiptInput {
            endpoint_host, model_id, upstream_request_id, usage, estimated_micro_usd,
            status, partial_stream, client_stopped, raw_summary, ..Default::default()
        },
    );
    let _ = active.settle_with_receipt(receipt);
}

struct OpenTaskMarginHold {
    dir: PathBuf,
    task_id: String,
    held: u64,
    active: bool,
}
impl OpenTaskMarginHold {
    fn settle(&mut self, actual_spent: u64, app_name: &str) {
        if self.active {
            self.active = false;
            cloak_core::settle_task_margin_reservation(&self.dir, &self.task_id, self.held, actual_spent, Some(app_name));
        }
    }
    fn charge_ambiguous(&mut self) {
        if self.active {
            self.active = false;
            cloak_core::settle_task_margin_reservation(&self.dir, &self.task_id, self.held, self.held, None);
        }
    }
    fn release(&mut self) {
        if self.active {
            self.active = false;
            cloak_core::settle_task_margin_reservation(&self.dir, &self.task_id, self.held, 0, None);
        }
    }
}
impl Drop for OpenTaskMarginHold {
    fn drop(&mut self) {
        if self.active {
            cloak_core::settle_task_margin_reservation(&self.dir, &self.task_id, self.held, 0, None);
        }
    }
}

fn finalize_unsettled_holds(
    state: &DoorState, reservation_id: Option<Uuid>, perm_hold: &mut Option<OpenPermissionHold>,
    margin_hold: &mut Option<OpenTaskMarginHold>, release: bool, failed: bool, unknown_source: bool,
) {
    if let Some(res_id) = reservation_id {
        let mut g = state.lock_inner();
        if release { g.spend_ledger.release(res_id, failed); }
        else if unknown_source { g.spend_ledger.mark_ambiguous_with_source(res_id, SpendCostSource::Unknown); }
        else { g.spend_ledger.mark_ambiguous(res_id); }
    }
    if let Some(ph) = perm_hold.as_mut() {
        if release { ph.release(); } else { ph.charge_ambiguous(); }
    }
    if let Some(mh) = margin_hold.as_mut() {
        if release { mh.release(); } else { mh.charge_ambiguous(); }
    }
}

fn translate_legacy_completions_response(completion: &[u8], requested_model: &str, streaming: bool) -> Result<(&'static str, Vec<u8>), DoorFailure> {
    let root: Value = serde_json::from_slice(completion).map_err(|_| DoorFailure::invalid_upstream())?;
    let first = root.get("choices").and_then(Value::as_array).and_then(|c| c.first());
    let text = first
        .and_then(|c| c.pointer("/message/content").or_else(|| c.get("text")))
        .and_then(Value::as_str)
        .unwrap_or("");
    let finish = first.and_then(|c| c.get("finish_reason")).and_then(Value::as_str).unwrap_or("stop");
    let mut payload = json!({
        "id": root.get("id").and_then(Value::as_str).unwrap_or("cmpl-cloak"),
        "object": "text_completion",
        "created": root.get("created").and_then(Value::as_i64).unwrap_or_else(|| Utc::now().timestamp()),
        "model": root.get("model").and_then(Value::as_str).unwrap_or(requested_model),
        "choices": [{"text": text, "index": 0, "finish_reason": finish}]
    });
    if let Some(usage) = root.get("usage") { payload["usage"] = usage.clone(); }
    let encoded = serde_json::to_vec(&payload).map_err(|_| DoorFailure::invalid_upstream())?;
    if streaming {
        let line = String::from_utf8(encoded).map_err(|_| DoorFailure::invalid_upstream())?;
        Ok(("text/event-stream; charset=utf-8", format!("data: {line}\n\ndata: [DONE]\n\n").into_bytes()))
    } else {
        Ok(("application/json", encoded))
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_upstream_failure(
    state: &DoorState, admitted: &AdmittedApp, route: DoorRoute, model: &str, model_label: String, endpoint: &str,
    session_key: &SessionKey, reservation_id: Option<Uuid>, perm_hold: &mut Option<OpenPermissionHold>,
    margin_hold: &mut Option<OpenTaskMarginHold>, masked_count: usize, started: Instant, anthropic: bool, err: DoorFailure,
) -> Response {
    finalize_unsettled_holds(state, reservation_id, perm_hold, margin_hold, hold::nothing_charged(&err), true, false);
    state.record_outcome(route, Some(model), Some(err.code), is_accepted_paid_work_uncertain(err.code, reservation_id.is_some()));
    log_door_failure(state, admitted, route, Some(model_label), endpoint, "error", &err, masked_count, Vec::new(), format!("Upstream error ({}).", err.code), started);
    if leaves_tor_circuit_in_doubt(err.code) { state.rotate_identity(session_key).await; }
    err.into_http_response(anthropic)
}

impl RequestPayment {
    // For exact payments this is the initial debit. Only a separate refund can reduce it.
    fn reported_debit(&self) -> hold::ChargeOutcome {
        match &self.debit {
            Some((_, amount)) => hold::ChargeOutcome::Reported {
                compute_micro_usd: *amount, diem_micro_usd: None, usd_micro_usd: None,
            },
            None => hold::ChargeOutcome::Unknown,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn settle_charge_outcome(
    state: &DoorState, res_id: Uuid, outcome: hold::ChargeOutcome, tx: Option<String>,
    perm_hold: &mut Option<OpenPermissionHold>, margin_hold: &mut Option<OpenTaskMarginHold>,
    fallback_app_id: Option<Uuid>, header_task_id: Option<&str>, tm_data_dir: Option<&Path>,
    app_name: &str,
) {
    let mut is_unknown = false;
    let settled = {
        let mut g = state.lock_inner();
        match outcome {
            hold::ChargeOutcome::Reported { compute_micro_usd, diem_micro_usd, usd_micro_usd } => {
                g.spend_ledger.settle_detailed(
                    res_id, compute_micro_usd, None, tx, Some(SpendCostSource::Reported), diem_micro_usd, usd_micro_usd,
                );
                compute_micro_usd
            }
            hold::ChargeOutcome::Estimated { compute_micro_usd } => {
                g.spend_ledger.settle_detailed(res_id, compute_micro_usd, None, None, Some(SpendCostSource::Estimated), None, None);
                compute_micro_usd
            }
            hold::ChargeOutcome::Unknown => {
                g.spend_ledger.mark_ambiguous_with_source(res_id, SpendCostSource::Unknown);
                is_unknown = true;
                0
            }
        }
    };
    if let Some(ph) = perm_hold.as_mut() {
        if is_unknown { ph.charge_ambiguous(); } else { ph.settle(settled); }
    } else if settled > 0 && let (Some(app_id), Some(b)) = (fallback_app_id, state.context_backend.get()) {
        b.record_inference_spend(app_id, settled);
    }
    if let Some(mh) = margin_hold.as_mut() {
        if is_unknown { mh.charge_ambiguous(); } else { mh.settle(settled, app_name); }
    } else if settled > 0 && let (Some(tid), Some(dir)) = (header_task_id, tm_data_dir) {
        cloak_core::record_task_cloud_spend(dir, tid, settled, Some(app_name));
    }
}

fn format_cache_note(usage: Option<&cloak_core::NormalizedTokenUsage>) -> String {
    usage.and_then(|u| u.cached_prompt_tokens.filter(|&c| c > 0).map(|c| {
        u.cache_hit_percent().map_or_else(|| format!(" · {c} cached"), |p| format!(" · {c} cached ({p}%)"))
    })).unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn record_answered_activity(
    state: &DoorState, admitted: &AdmittedApp, route: DoorRoute, model_label: String, endpoint: String,
    masked_count: usize, restored_count: usize, summary: String, started: Instant, usage: Option<&cloak_core::NormalizedTokenUsage>,
) {
    state.record_activity(ActivityEntryDto {
        id: Uuid::new_v4(), timestamp: Utc::now(), app_id: admitted.app_id(), app_name: admitted.name.clone(),
        route, model: Some(model_label), endpoint, stage: "answered".into(), status_code: 200,
        shielded_count: masked_count, restored_count, blocked_secret_kinds: Vec::new(), error_code: None, summary,
        duration_ms: started.elapsed().as_millis() as u64,
        prompt_tokens: usage.and_then(|u| u.prompt_tokens), completion_tokens: usage.and_then(|u| u.completion_tokens),
        cached_prompt_tokens: usage.and_then(|u| u.cached_prompt_tokens), cache_write_tokens: usage.and_then(|u| u.cache_write_tokens),
    });
}

fn apply_cloak_response_headers(h: &mut HeaderMap, economy_decision: Option<&cloak_core::EconomyRouteDecision>, degraded: bool) {
    if let Some(dec) = economy_decision {
        h.insert(axum::http::header::HeaderName::from_static("x-cloak-economy-decision"), HeaderValue::from_static(dec.decision.header_value()));
        if let Ok(hv) = HeaderValue::from_str(&dec.reason) { h.insert(axum::http::header::HeaderName::from_static("x-cloak-economy-reason"), hv); }
    }
    if degraded { h.insert(axum::http::header::HeaderName::from_static("x-cloak-privacy-mode"), HeaderValue::from_static("degraded-regex-only")); }
}

fn model_supports_vision_in_list(list: &[u8], model_id: &str) -> bool {
    serde_json::from_slice::<Value>(list)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .and_then(|rows| {
            rows.into_iter().find(|r| {
                r.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id == model_id)
            })
        })
        .and_then(|row| {
            row.get("supports_vision")
                .or_else(|| row.get("vision"))
                .or_else(|| row.pointer("/capabilities/vision"))
                .and_then(Value::as_bool)
        })
        .unwrap_or(true)
}

fn remaining_daily_micro(snap: &SpendSnapshot, policy: &cloak_core::SpendPolicy) -> Option<u64> {
    policy
        .enabled
        .then(|| policy.daily_limit_micro_usd.saturating_sub(snap.spent_today_micro_usd))
}

fn remaining_monthly_micro(snap: &SpendSnapshot, policy: &cloak_core::SpendPolicy) -> Option<u64> {
    if !policy.enabled {
        return None;
    }
    policy
        .monthly_limit_micro_usd
        .map(|cap| cap.saturating_sub(snap.spent_this_month_micro_usd))
}

fn build_cloak_budget_json(
    snap: &SpendSnapshot,
    policy: &cloak_core::SpendPolicy,
    cost_micro_usd: u64,
    route: DoorRoute,
    turn_kind: cloak_core::TurnKind,
    session_action: cloak_core::SessionAction,
    permission_mode: cloak_core::GatewayPermissionMode,
) -> Value {
    json!({
        "costMicroUsd": cost_micro_usd,
        "remainingDailyMicroUsd": remaining_daily_micro(snap, policy),
        "remainingMonthlyMicroUsd": remaining_monthly_micro(snap, policy),
        "rail": route.provider_name(),
        "turnKind": turn_kind.as_str(),
        "sessionAction": session_action.as_str(),
        "permissionMode": permission_mode.as_str(),
    })
}

fn inject_cloak_budget_into_json(body: Vec<u8>, budget: Value) -> Vec<u8> {
    let Ok(mut root) = serde_json::from_slice::<Value>(&body) else {
        return body;
    };
    let Some(obj) = root.as_object_mut() else {
        return body;
    };
    let usage = obj.entry("usage").or_insert_with(|| json!({}));
    if let Some(u_obj) = usage.as_object_mut() {
        u_obj.insert("cloak_budget".into(), budget);
    }
    serde_json::to_vec(&root).unwrap_or(body)
}

fn apply_harness_budget_headers(
    h: &mut HeaderMap,
    snap: &SpendSnapshot,
    policy: &cloak_core::SpendPolicy,
    cost_micro_usd: u64,
    turn_kind: cloak_core::TurnKind,
    session_action: cloak_core::SessionAction,
    permission_mode: cloak_core::GatewayPermissionMode,
) {
    h.insert(
        axum::http::header::HeaderName::from_static("x-cloak-turn-kind"),
        HeaderValue::from_static(turn_kind.as_str()),
    );
    h.insert(
        axum::http::header::HeaderName::from_static("x-cloak-session-action"),
        HeaderValue::from_static(session_action.as_str()),
    );
    h.insert(
        axum::http::header::HeaderName::from_static("x-cloak-permission-mode"),
        HeaderValue::from_static(permission_mode.as_str()),
    );
    if let Ok(hv) = HeaderValue::from_str(&cost_micro_usd.to_string()) {
        h.insert(axum::http::header::HeaderName::from_static("x-cloak-cost-micro-usd"), hv);
    }
    if let Some(rem) = remaining_daily_micro(snap, policy)
        && let Ok(hv) = HeaderValue::from_str(&rem.to_string())
    {
        h.insert(
            axum::http::header::HeaderName::from_static("x-cloak-budget-remaining-micro-usd"),
            hv,
        );
    }
}

pub fn build_hybrid_candidate(
    route: DoorRoute,
    healthy: bool,
    cached_prefix_tokens: u64,
    quota_used_fraction: Option<f64>,
    local_queue_tokens: usize,
) -> cloak_core::HybridRouteCandidate {
    let (req_profile, plaintext, att_scope, input_m, output_m, base_lat_ms, shadow_ceil) =
        match route {
            DoorRoute::Local => {
                let q_ms = ((local_queue_tokens as f64 / 800.0) * 1000.0).round() as u32;
                (
                    cloak_core::SecurityProfile::LocalOnly,
                    cloak_core::PlaintextBoundary::ThisDeviceOnly,
                    cloak_core::AttestationScope::None,
                    0u64,
                    0u64,
                    350u32.saturating_add(q_ms),
                    0u64,
                )
            }
            DoorRoute::Zkapi => (
                cloak_core::SecurityProfile::AnonCloud,
                cloak_core::PlaintextBoundary::ServingHostOnly,
                cloak_core::AttestationScope::None,
                2_000_000,
                6_000_000,
                1_800,
                0,
            ),
            DoorRoute::Malibu => (
                cloak_core::SecurityProfile::PrivateCloud,
                cloak_core::PlaintextBoundary::GatewayAndServingHost,
                cloak_core::AttestationScope::None,
                0,
                0,
                650,
                1_500,
            ),
            DoorRoute::Venice => (
                cloak_core::SecurityProfile::PrivateCloud,
                cloak_core::PlaintextBoundary::ServingHostOnly,
                cloak_core::AttestationScope::None,
                1_500_000,
                4_500_000,
                750,
                3_000,
            ),
            DoorRoute::Near | DoorRoute::OrbioIncognito => (
                cloak_core::SecurityProfile::PrivateCloud,
                cloak_core::PlaintextBoundary::EnclaveAfterAttestedE2ee,
                cloak_core::AttestationScope::EndToEndEnclave,
                2_500_000,
                7_500_000,
                950,
                0,
            ),
            DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes => (
                cloak_core::SecurityProfile::PrivateCloud,
                cloak_core::PlaintextBoundary::ServingHostOnly,
                cloak_core::AttestationScope::None,
                800_000,
                2_400_000,
                700,
                0,
            ),
            _ => (
                cloak_core::SecurityProfile::PrivateCloud,
                cloak_core::PlaintextBoundary::GatewayAndServingHost,
                cloak_core::AttestationScope::None,
                2_000_000,
                6_000_000,
                850,
                0,
            ),
        };
    cloak_core::HybridRouteCandidate {
        eligibility: cloak_core::RouteCandidate {
            id: route.as_str().into(),
            required_profile: req_profile,
            plaintext_access: Some(plaintext),
            attestation_scope: att_scope,
            attestation_verified_fresh: att_scope != cloak_core::AttestationScope::None,
            evidence_age_secs: (att_scope != cloak_core::AttestationScope::None).then_some(0),
            retention_basis: if route == DoorRoute::Local {
                cloak_core::RetentionBasis::LocalOnly
            } else {
                cloak_core::RetentionBasis::ZeroRetentionContract
            },
            tor_supported: true,
            allows_account_key_custody_caveat: false,
            supports_tools: true,
            supports_streaming: route != DoorRoute::OrbioIncognito,
            healthy,
            estimated_latency_ms: base_lat_ms,
            estimated_cost_micro_usd: 0,
        },
        pricing: cloak_core::RoutePricingProfile {
            input_price_micro_per_m: input_m,
            cached_input_price_micro_per_m: input_m / 4,
            output_price_micro_per_m: output_m,
            estimated_cached_prefix_tokens: cached_prefix_tokens,
            quota_used_fraction: (shadow_ceil > 0).then_some(quota_used_fraction).flatten(),
            quota_shadow_floor_micro_usd: 0,
            quota_shadow_ceiling_micro_usd: shadow_ceil,
        },
        is_local_engine: route == DoorRoute::Local,
    }
}

struct OpenPrefixLease {
    state: DoorState,
    lease_id: u64,
    local_uncached: usize,
    local_elephant: bool,
    prefill_released: bool,
    finalized: bool,
}

impl OpenPrefixLease {
    fn mark_first_token(&mut self) {
        if self.prefill_released {
            return;
        }
        self.prefill_released = true;
        let mut g = self.state.lock_inner();
        g.local_uncached_prefill_tokens = g.local_uncached_prefill_tokens.saturating_sub(self.local_uncached);
        if self.local_elephant {
            g.local_active_elephants = g.local_active_elephants.saturating_sub(1);
        }
    }

    fn commit_success(&mut self) {
        self.mark_first_token();
        if self.finalized {
            return;
        }
        self.finalized = true;
        self.state.lock_inner().prefix_memory.commit_success(self.lease_id, Instant::now());
    }
}

impl Drop for OpenPrefixLease {
    fn drop(&mut self) {
        self.mark_first_token();
        if !self.finalized {
            self.finalized = true;
            self.state.lock_inner().prefix_memory.drop_pending(self.lease_id);
        }
    }
}

fn apply_prefix_offload_headers(
    h: &mut HeaderMap,
    prefix_hit_tokens: usize,
    offload_reason: Option<&'static str>,
) {
    if prefix_hit_tokens > 0
        && let Ok(hv) = HeaderValue::from_str(&prefix_hit_tokens.to_string())
    {
        h.insert(
            axum::http::header::HeaderName::from_static("x-cloak-prefix-hit-tokens"),
            hv,
        );
    }
    if let Some(reason) = offload_reason {
        h.insert(
            axum::http::header::HeaderName::from_static("x-cloak-offload-reason"),
            HeaderValue::from_static(reason),
        );
    }
}

fn is_accepted_paid_work_uncertain(code: &str, has_reservation: bool) -> bool {
    has_reservation && matches!(
        code,
        "accepted_outcome_uncertain" | "payment_outcome_uncertain" | "settlement_ambiguous"
            | "surplus_payment_uncertain" | "surplus_upstream_uncertain" | "deposit_persist_failed"
            | "pay_invalid_held" | "pay_invalid_answer" | "pay_stream_closed"
    )
}

fn leaves_tor_circuit_in_doubt(code: &str) -> bool {
    matches!(
        code,
        "tor_down" | "tor_exit_blocked" | "sender_failed" | "deposit_persist_failed"
            | "invalid_upstream_response" | "provider_failed" | "zkapi_failed"
            | "pay_invalid_held" | "pay_invalid_answer" | "pay_unknown_frame"
            | "pay_frame_error" | "pay_stream_closed"
    )
}

fn check_blocked_secrets(
    state: &DoorState, admitted: &AdmittedApp, model: &str, endpoint: &str, started: Instant, payloads: &[&[u8]],
) -> Option<DoorFailure> {
    let mut kinds: Vec<String> = payloads.iter().flat_map(|b| PrivacyShield::scan_request_json_for_secrets(b)).map(|f| f.kind).collect();
    kinds.sort();
    kinds.dedup();
    if kinds.is_empty() { return None; }
    let msg = PrivacyShield::secret_blocked_message(&kinds);
    Some(secret_refused(state, admitted, model.into(), endpoint, started, kinds, msg))
}

fn secret_refused(state: &DoorState, admitted: &AdmittedApp, model: String, endpoint: &str, started: Instant, kinds: Vec<String>, message: String) -> DoorFailure {
    let err = DoorFailure::secret_blocked(message);
    let summary = format!("Private Data Mask blocked: {}.", kinds.join(", "));
    log_door_failure(state, admitted, admitted.primary, Some(model), endpoint, "blocked", &err, 0, kinds, summary, started);
    err
}

#[cfg(test)]
#[path = "tests/server.rs"]
mod tests;
