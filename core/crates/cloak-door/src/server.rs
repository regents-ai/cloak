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

pub trait UpstreamAdapter: Send + Sync {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    fn complete<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    /// Optional true incremental streaming path; defaults to converting `complete()` into events.
    fn complete_stream<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str, redaction_map: Option<RedactionMap>) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            let raw = self.complete(route, openai_body, identity).await?;
            let (final_bytes, _) = match redaction_map {
                Some(ref m) => PrivacyShield::restore_completion_json(&raw, m),
                None => (raw, 0),
            };
            let parsed: Value = serde_json::from_slice(&final_bytes).map_err(|_| DoorFailure::invalid_upstream())?;
            let text = parsed.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").to_string();
            let finish = parsed.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("stop").to_string();
            let usage = parsed.get("usage").and_then(cloak_core::NormalizedTokenUsage::from_usage_value);
            let (tx, rx) = mpsc::channel(8);
            let _ = tx.send(StreamEvent::Started {
                upstream_request_id: parsed.get("id").and_then(Value::as_str).map(str::to_string),
                served_host: route.destination_host().into(),
                model_version: parsed.get("model").and_then(Value::as_str).map(str::to_string),
            }).await;
            if !text.is_empty() { let _ = tx.send(StreamEvent::TextDelta { text }).await; }
            let _ = tx.send(StreamEvent::Completed { finish_reason: finish, usage, cost: None, tool_calls: Vec::new() }).await;
            Ok(rx)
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
    pub fn new(local_server_url: Option<String>) -> Result<Self, LocalServerError> {
        if let Some(ref url) = local_server_url && !is_loopback_url(url) {
            return Err(LocalServerError::NonLoopbackRejected(url.clone()));
        }
        Ok(Self { local_server_url: Mutex::new(local_server_url) })
    }
    pub fn set_local_server_url(&self, url: Option<String>) -> Result<(), LocalServerError> {
        if let Some(ref u) = url && !is_loopback_url(u) { return Err(LocalServerError::NonLoopbackRejected(u.clone())); }
        if let Ok(mut g) = self.local_server_url.lock() { *g = url; }
        Ok(())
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
                other => Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "route_unavailable", format!("{} cloud adapter is not attached to this Cloak Incognito instance.", other.provider_name()))),
            }
        })
    }
    fn complete<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => self.local_client()?.chat_completions(&openai_body).await.map_err(|e| match e {
                    LocalServerError::ClientError { status, message } => DoorFailure::new(
                        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
                        "local_request_error",
                        message,
                    ),
                    other => DoorFailure::new(StatusCode::BAD_GATEWAY, "local_failed", other.to_string()),
                }),
                other => Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "route_unavailable", format!("{} cloud adapter is not attached to this Cloak Incognito instance.", other.provider_name()))),
            }
        })
    }
    fn complete_stream<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, _: &'a str, redaction_map: Option<RedactionMap>) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            if route != DoorRoute::Local {
                return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "route_unavailable", format!("{} cloud adapter is not attached to this Cloak Incognito instance.", route.provider_name())));
            }
            let client = self.local_client()?;
            let mut val: Value = serde_json::from_slice(&openai_body).unwrap_or_else(|_| json!({}));
            let model = val.get("model").and_then(Value::as_str).map(str::to_string);
            if let Some(o) = val.as_object_mut() { o.insert("stream".into(), Value::Bool(true)); }
            let stream_body = serde_json::to_vec(&val).unwrap_or(openai_body);
            let mut resp = client.post_chat(&stream_body).await.map_err(|e| match e {
                LocalServerError::ClientError { status, message } => DoorFailure::new(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), "local_request_error", message),
                other => DoorFailure::new(StatusCode::BAD_GATEWAY, "local_failed", other.to_string()),
            })?;
            let is_sse = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| ct.contains("text/event-stream"));
            let (tx, rx) = mpsc::channel(32);
            tokio::spawn(async move {
                if !is_sse {
                    if let Ok(raw) = resp.bytes().await {
                        let (final_bytes, _) = match redaction_map { Some(ref m) => PrivacyShield::restore_completion_json(&raw, m), None => (raw.to_vec(), 0) };
                        if let Ok(parsed) = serde_json::from_slice::<Value>(&final_bytes) {
                            let text = parsed.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").to_string();
                            let finish = parsed.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("stop").to_string();
                            let usage = parsed.get("usage").and_then(cloak_core::NormalizedTokenUsage::from_usage_value);
                            if !text.is_empty() { let _ = tx.send(StreamEvent::TextDelta { text }).await; }
                            let _ = tx.send(StreamEvent::Completed { finish_reason: finish, usage, cost: None, tool_calls: Vec::new() }).await;
                            return;
                        }
                    }
                    let _ = tx.send(StreamEvent::Failed { code: "local_failed".into(), message: "Local server returned an unreadable reply.".into() }).await;
                    return;
                }
                let mut tr = crate::provider_stream::IncrementalSseTranslator::new("127.0.0.1", model, redaction_map);
                let mut saw_done = false;
                while let Ok(Some(chunk)) = resp.chunk().await {
                    for ev in tr.push_bytes(&chunk) {
                        if matches!(ev, StreamEvent::Completed { .. } | StreamEvent::Failed { .. }) { saw_done = true; }
                        if tx.send(ev).await.is_err() { return; }
                    }
                }
                if !saw_done {
                    let _ = tx.send(StreamEvent::Completed { finish_reason: "stop".into(), usage: None, cost: None, tool_calls: Vec::new() }).await;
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

fn extract_session_id(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("x-cloak-session-id")?.to_str().ok()?.trim();
    if raw.is_empty() { return None; }
    let clean: String = raw.chars().filter(|c| c.is_ascii_graphic()).take(128).collect();
    (!clean.is_empty()).then_some(clean)
}

fn requests_local_only(headers: &HeaderMap, requested_model: &str) -> bool {
    let hdr = headers
        .get("x-cloak-route")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("local"));
    hdr || requested_model.eq_ignore_ascii_case("cloak-local-only")
        || requested_model.eq_ignore_ascii_case("cloak/cloak-local-only")
}

struct DoorInner {
    config: CloakConfig,
    apps: Vec<ConnectedAppRecord>,
    apps_path: Option<PathBuf>,
    apps_stamp: Option<(std::time::SystemTime, u64)>,
    spend_ledger: SpendLedger,
    redaction_maps: HashMap<SessionKey, RedactionMap>,
    redaction_session_order: VecDeque<SessionKey>,
    activity: VecDeque<ActivityEntryDto>,
    models_cache: HashMap<DoorRoute, (Instant, Vec<u8>)>,
    provider_health: ProviderHealth,
    boxes: HashMap<Uuid, AgentBox>,
    memories: HashMap<SessionKey, Arc<tokio::sync::Mutex<Memory>>>,
    memory_session_order: VecDeque<SessionKey>,
}

impl DoorInner {
    fn touch_redaction_map(&mut self, key: &SessionKey) -> &mut RedactionMap {
        if key.1.is_some() {
            if let Some(pos) = self.redaction_session_order.iter().position(|k| k == key) {
                self.redaction_session_order.remove(pos);
            }
            self.redaction_session_order.push_back(key.clone());
            while self.redaction_session_order.len() > MAX_SESSION_SCOPES {
                if let Some(oldest) = self.redaction_session_order.pop_front() {
                    self.redaction_maps.remove(&oldest);
                }
            }
        }
        self.redaction_maps.entry(key.clone()).or_default()
    }

    fn touch_memory(&mut self, key: &SessionKey) -> Arc<tokio::sync::Mutex<Memory>> {
        if key.1.is_some() {
            if let Some(pos) = self.memory_session_order.iter().position(|k| k == key) {
                self.memory_session_order.remove(pos);
            }
            self.memory_session_order.push_back(key.clone());
            while self.memory_session_order.len() > MAX_SESSION_SCOPES {
                if let Some(oldest) = self.memory_session_order.pop_front() {
                    self.memories.remove(&oldest);
                }
            }
        }
        Arc::clone(self.memories.entry(key.clone()).or_default())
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
}

impl DoorState {
    pub fn new(config: CloakConfig, spend_ledger: SpendLedger, upstream: Arc<dyn UpstreamAdapter>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(DoorInner {
                config, apps: Vec::new(), apps_path: None, apps_stamp: None, spend_ledger, redaction_maps: HashMap::new(),
                redaction_session_order: VecDeque::new(),
                activity: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES), models_cache: HashMap::new(),
                provider_health: ProviderHealth::default(), boxes: HashMap::new(),
                memories: HashMap::new(), memory_session_order: VecDeque::new(),
            })),
            upstream, reworder: Arc::default(), context_backend: Arc::default(), neural_pii: Arc::default(),
            decision_engine: Arc::new(DecisionEngine::default()),
        }
    }
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, DoorInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn try_lock_inner(&self) -> Result<std::sync::MutexGuard<'_, DoorInner>, DoorFailure> {
        self.inner.lock().map_err(|_| DoorFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "door_state_poisoned", "Cloak Incognito internal state is corrupted; refusing request fail-closed."))
    }
    /// Watches `connected-apps.json` on disk so keys registered by `cloak agents wire` work live (CRS-15).
    pub fn with_apps_path(self, path: PathBuf) -> Self {
        let mut g = self.lock_inner();
        g.apps_stamp = cloak_core::file_stamp(&path);
        if let Ok(b) = std::fs::read(&path) && let Ok(disk) = serde_json::from_slice::<Vec<ConnectedAppRecord>>(&b) {
            for rec in disk { if !g.apps.iter().any(|a| a.id == rec.id || a.key_sha256_hex == rec.key_sha256_hex) { g.apps.push(rec); } }
        }
        g.apps_path = Some(path);
        drop(g);
        self
    }
    pub fn decision_engine(&self) -> Arc<DecisionEngine> { Arc::clone(&self.decision_engine) }
    pub fn set_decision_model_url(&self, url: Option<String>) -> bool { self.decision_engine.set_local_url(url) }
    pub fn set_context_backend(&self, b: Arc<dyn ContextBackend>) { let _ = self.context_backend.set(b); }
    pub fn set_neural_pii(&self, d: Arc<dyn NeuralSpanDetector>) { let _ = self.neural_pii.set(d); }
    pub fn set_reworder(&self, r: Reworder) { let _ = self.reworder.set(r); }
    pub fn config(&self) -> CloakConfig { self.lock_inner().config.clone() }
    pub fn update_config(&self, f: impl FnOnce(&mut CloakConfig)) -> CloakConfig {
        let mut g = self.lock_inner();
        f(&mut g.config);
        g.models_cache.clear();
        g.config.clone()
    }
    pub fn spend_snapshot(&self) -> SpendSnapshot { self.lock_inner().spend_ledger.snapshot(Utc::now()) }
    pub(crate) fn authorize_direct_spend(&self, quote: &SpendQuote, policy: &SpendPolicy, now: chrono::DateTime<Utc>) -> SpendDecision {
        self.lock_inner().spend_ledger.authorize(quote, policy, None, None, None, now)
    }
    pub(crate) fn settle_direct_spend(&self, reservation_id: Uuid, actual_micro_usd: u64, tx_hash: Option<String>, cost_source: SpendCostSource) {
        self.lock_inner().spend_ledger.settle_detailed(reservation_id, actual_micro_usd, None, tx_hash, Some(cost_source), None, None);
    }
    pub(crate) fn release_direct_spend(&self, reservation_id: Uuid, failed: bool) {
        self.lock_inner().spend_ledger.release(reservation_id, failed);
    }
    pub(crate) fn mark_direct_spend_ambiguous(&self, reservation_id: Uuid) {
        self.lock_inner().spend_ledger.mark_ambiguous(reservation_id);
    }
    pub fn all_spend_receipts(&self) -> Vec<SpendReceipt> { self.lock_inner().spend_ledger.all_receipts() }
    pub fn clear_spend_receipts(&self) { self.lock_inner().spend_ledger.clear_history(); }
    pub fn quarantined_spend_ledger(&self) -> Option<PathBuf> { self.lock_inner().spend_ledger.quarantined_file_path().map(Path::to_path_buf) }
    pub fn recover_corrupt_spend_ledger(&self, carry_forward_micro_usd: u64) -> Option<String> {
        self.lock_inner().spend_ledger.acknowledge_and_reset_corrupt_ledger(carry_forward_micro_usd, Utc::now()).map(|p| p.to_string_lossy().into_owned())
    }
}

impl cloak_core::orbio::OrbioSpendSink for DoorState {
    fn authorize(
        &self,
        quote: &SpendQuote,
        policy: &cloak_core::SpendPolicy,
        now: chrono::DateTime<Utc>,
    ) -> SpendDecision {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .spend_ledger
            .authorize(quote, policy, None, None, None, now)
    }

    fn release(&self, reservation_id: Uuid, failed: bool) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .spend_ledger
            .release(reservation_id, failed);
    }

    fn mark_ambiguous(&self, reservation_id: Uuid, source: Option<SpendCostSource>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match source {
            Some(s) => g.spend_ledger.mark_ambiguous_with_source(reservation_id, s),
            None => g.spend_ledger.mark_ambiguous(reservation_id),
        }
    }

    fn settle(
        &self,
        reservation_id: Uuid,
        actual_micro_usd: u64,
        source: SpendCostSource,
        tx_hash: Option<String>,
    ) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .spend_ledger
            .settle_detailed(reservation_id, actual_micro_usd, None, tx_hash, Some(source), None, None);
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
    pub fn remove_app(&self, app_id: Uuid) -> bool {
        let mut g = self.lock_inner();
        let before = g.apps.len();
        g.apps.retain(|a| a.id != app_id);
        g.redaction_maps.retain(|(id, _), _| *id != app_id);
        g.redaction_session_order.retain(|(id, _)| *id != app_id);
        g.memories.retain(|(id, _), _| *id != app_id);
        g.memory_session_order.retain(|(id, _)| *id != app_id);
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
        g.provider_health.plan(preset, g.config.security_profile(), ready, Instant::now())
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
    async fn resolve_route_and_models(&self, app: &AdmittedApp) -> Result<Resolved, DoorFailure> {
        let (mut first_refusal, mut first_failure) = (None, None);
        for (idx, &route) in app.candidates.iter().enumerate() {
            if route.is_cloud() && self.app_local_only(app.id) { continue; }
            let profile = self.try_lock_inner()?.config.security_profile();
            if let Some(refusal) = profile.route_refusal(route) { first_refusal.get_or_insert(refusal); continue; }
            let loaded = match self.models(route).await {
                Ok(_) if route.is_cloud() && self.app_local_only(app.id) => Err(cloud_switched_off()),
                Ok(list) => ordered_ids(&list).map(|o| (list, o)).ok_or_else(DoorFailure::invalid_upstream),
                Err(e) => Err(e),
            };
            match loaded {
                Ok((_, ordered)) if ordered.is_empty() && idx + 1 < app.candidates.len() => {
                    first_failure.get_or_insert_with(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, unavailable_code(route), format!("{} lists no models right now.", route.provider_name())));
                }
                Ok((list, _)) => return Ok(Resolved { list }),
                Err(e) => { first_failure.get_or_insert(e); }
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
    ) -> Result<(DoorRoute, Vec<u8>, String), DoorFailure> {
        let now_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (mut first_refusal, mut first_failure, mut first_incompat, mut first_busy) = (None, None, None, None);
        for (idx, &route) in app.candidates.iter().enumerate() {
            if route.is_cloud() && self.app_local_only(app.id) { continue; }
            let profile = self.try_lock_inner()?.config.security_profile();
            if let Some(refusal) = profile.route_refusal(route) { first_refusal.get_or_insert(refusal); continue; }
            let loaded = match self.models(route).await {
                Ok(_) if route.is_cloud() && self.app_local_only(app.id) => Err(cloud_switched_off()),
                Ok(list) => ordered_ids(&list).map(|o| (list, o)).ok_or_else(DoorFailure::invalid_upstream),
                Err(e) => Err(e),
            };
            match loaded {
                Ok((_, ordered)) if ordered.is_empty() && idx + 1 < app.candidates.len() => {
                    first_failure.get_or_insert_with(|| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, unavailable_code(route), format!("{} lists no models right now.", route.provider_name())));
                }
                Ok((list, ordered)) => {
                    let model = match effective_model(route, &ordered, app.model_override.as_deref(), requested_model, preferred_model(cfg, route), anthropic) {
                        Ok(m) => m,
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
                Err(e) => { first_failure.get_or_insert(e); }
            }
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
        DoorRoute::Surplus => "surplus_unavailable", DoorRoute::Zkapi => "zkapi_unavailable",
        DoorRoute::PrimeInference => "prime_unavailable", DoorRoute::OpenRouter => "openrouter_unavailable",
        DoorRoute::Engy => "engy_unavailable", DoorRoute::DeepInfra => "deepinfra_unavailable",
        DoorRoute::AkashMl => "akashml_unavailable", DoorRoute::Chutes => "chutes_unavailable",
        DoorRoute::OrbioIncognito => "orbio_incognito_unavailable", DoorRoute::OrbioGateway => "orbio_gateway_unavailable",
        DoorRoute::OpenGradientPrivate => "opengradient_private_unavailable",
        DoorRoute::OpenGradientVerified => "opengradient_verified_unavailable", DoorRoute::Phala => "phala_unavailable",
    }
}

fn ordered_ids(list: &[u8]) -> Option<Vec<String>> {
    Some(serde_json::from_slice::<Value>(list).ok()?.get("data")?.as_array()?
        .iter().filter_map(|m| m.get("id")?.as_str().map(str::to_string)).collect())
}

fn every_route_refused(cfg: &CloakConfig, candidates: &[DoorRoute]) -> Option<String> {
    let profile = cfg.security_profile();
    candidates.iter().map(|&r| profile.route_refusal(r)).collect::<Option<Vec<_>>>().and_then(|v| v.into_iter().next())
}

fn preferred_model(cfg: &CloakConfig, route: DoorRoute) -> Option<&str> {
    let picked = cfg.chat_models.get(&route).map(String::as_str);
    match route {
        DoorRoute::Local => Some(cfg.default_model.as_str()),
        DoorRoute::Tempo => Some(picked.unwrap_or(BOUNDLESS_DEFAULT_MODEL)),
        _ => picked,
    }
}

fn effective_model(route: DoorRoute, ordered: &[String], forced: Option<&str>, asked: &str, preferred: Option<&str>, anthropic: bool) -> Result<String, DoorFailure> {
    let listed = |m: &&str| ordered.iter().any(|id| id == m);
    if let Some(m) = forced.filter(listed).or(Some(asked).filter(listed)) { return Ok(m.into()); }
    let pick = preferred.filter(listed).or(ordered.first().map(String::as_str)).map(str::to_string);
    let miss = |code, msg: &str| DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, code, msg);
    match route {
        DoorRoute::Local => pick.ok_or_else(|| miss("local_unavailable", "No local model is ready on this PC. Download one in Local Models.")),
        DoorRoute::Near => pick.ok_or_else(|| miss("near_unavailable", "NEAR AI Gateway lists no models right now.")),
        DoorRoute::Venice => pick.ok_or_else(|| miss("venice_unavailable", "Venice lists no private models right now.")),
        DoorRoute::Surplus => pick.ok_or_else(|| miss("surplus_unavailable", "Surplus Intelligence lists no models right now.")),
        DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy
        | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes
        | DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway
        | DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified | DoorRoute::Phala => {
            pick.ok_or_else(|| miss(unavailable_code(route), &format!("{} lists no models right now.", route.provider_name())))
        }
        DoorRoute::Tempo | DoorRoute::Zkapi if anthropic => pick.ok_or_else(|| DoorFailure::new(StatusCode::NOT_FOUND, "model_not_found", "The provider lists no models right now.")),
        DoorRoute::Tempo | DoorRoute::Zkapi => Err(DoorFailure::new(StatusCode::NOT_FOUND, "model_not_found", format!("The provider has no model {asked}."))),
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
                inner.redaction_maps.retain(|(id, _), _| *id != conv);
                inner.redaction_session_order.retain(|(id, _)| *id != conv);
                inner.memories.retain(|(id, _), _| *id != conv);
                inner.memory_session_order.retain(|(id, _)| *id != conv);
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
enum WireFormat { ChatCompletions, Anthropic, Responses }

impl WireFormat {
    fn is_anthropic(self) -> bool { self == Self::Anthropic }
    fn endpoint(self) -> &'static str {
        match self {
            Self::ChatCompletions => "/v1/chat/completions",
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
            .route("/v1/context/publish", any(handle_context_publish)).route("/v1/context/mcp", post(handle_context_mcp))
            .route("/v1/cloak/private-pay/capabilities", get(handle_private_pay_capabilities))
            .route("/v1/cloak/private-pay/propose", post(handle_private_pay_propose)),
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
}

impl AdmittedApp {
    fn app_id(&self) -> Option<Uuid> { (!self.agent).then_some(self.id) }
}

fn admit_request(state: &DoorState, headers: &HeaderMap, side: Side) -> Result<AdmittedApp, DoorFailure> {
    admit_request_with_usage(state, headers, side, true)
}

fn admit_request_with_usage(state: &DoorState, headers: &HeaderMap, side: Side, count_usage: bool) -> Result<AdmittedApp, DoorFailure> {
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
    if side == Side::Guest {
        let fp = hash_api_key(&presented);
        let mut found = None;
        for (&conv, b) in &g.boxes {
            if constant_time_eq(&b.fingerprint, &fp) { found = Some((conv, b.route)); }
        }
        let (id, route) = found.ok_or_else(DoorFailure::unauthorized)?;
        return Ok(AdmittedApp { id, name: "Cloak agent".into(), agent: true, primary: route, candidates: vec![route], model_override: None, project_id: None, app_daily_limit: None, app_monthly_limit: None, app_per_call_limit: None, lean_local_mode: false, thinking_budget_tokens: None, repetition_guard_enabled: true });
    }
    if g.config.door_paused { return Err(DoorFailure::connected_apps_paused()); }
    if let Some(ref p) = g.apps_path {
        let cur = cloak_core::file_stamp(p);
        if cur != g.apps_stamp {
            if let Ok(b) = std::fs::read(p) && let Ok(disk) = serde_json::from_slice::<Vec<ConnectedAppRecord>>(&b) {
                for rec in disk { if !g.apps.iter().any(|a| a.id == rec.id || a.key_sha256_hex == rec.key_sha256_hex) { g.apps.push(rec); } }
            }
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
        if primary == DoorRoute::OrbioIncognito {
            (primary, vec![primary])
        } else {
            let failover = if g.config.smart_auto_failover {
                g.provider_health.failover(primary, g.config.smart_private_preset, g.config.security_profile(), Instant::now())
            } else { Vec::new() };
            let mut cands = vec![primary];
            for r in policy.allowed_alternatives.iter().copied().chain(failover) {
                if !cands.contains(&r) { cands.push(r); }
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
    })
}

fn ok_response(content_type: &'static str, body: Vec<u8>) -> Response {
    let mut r = (StatusCode::OK, body).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    r
}

async fn handle_healthz(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_browser_origin(&headers) { return e.into_http_response(false); }
    let c = state.config();
    ok_response("application/json", serde_json::to_vec(&json!({"ok": true, "service": "cloak-door", "paused": c.door_paused, "securityProfile": c.security_profile(), "defaultRoute": c.default_route})).unwrap_or_default())
}

async fn handle_models(state: DoorState, headers: HeaderMap, side: Side) -> Response {
    let is_health_check = side == Side::Host && headers.get("x-cloak-health-check").and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim() == "1");
    let admitted = match admit_request_with_usage(&state, &headers, side, !is_health_check) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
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
    if let Some(r) = cfg.security_profile().route_refusal(DoorRoute::Local) { return DoorFailure::security_profile_blocked(r).into_http_response(false); }
    if cfg.privacy_shield_policy_for_project(admitted.project_id).block_secrets {
        let mut kinds: Vec<String> = PrivacyShield::scan_request_json_for_secrets(&bytes).into_iter().map(|f| f.kind).collect();
        kinds.sort(); kinds.dedup();
        if !kinds.is_empty() {
            return secret_refused(&state, &admitted, "local-embeddings".into(), "/v1/embeddings", started, kinds.clone(), PrivacyShield::secret_blocked_message(&kinds)).into_http_response(false);
        }
    }
    match state.upstream.embeddings(DoorRoute::Local, bytes.to_vec()).await {
        Ok(resp_bytes) => {
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(), timestamp: Utc::now(), app_id: admitted.app_id(), app_name: admitted.name,
                route: DoorRoute::Local, model: Some("local-embeddings".into()), endpoint: "/v1/embeddings".into(),
                stage: "answered".into(), status_code: 200, shielded_count: 0, restored_count: 0,
                blocked_secret_kinds: Vec::new(), error_code: None, summary: "Computed local embeddings.".into(),
                duration_ms: started.elapsed().as_millis() as u64,
                prompt_tokens: None, completion_tokens: None, cached_prompt_tokens: None, cache_write_tokens: None,
            });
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
    state.record_activity(ActivityEntryDto {
        id: Uuid::new_v4(), timestamp: Utc::now(), app_id: admitted.app_id(), app_name: admitted.name,
        route: DoorRoute::Local, model: Some(d.model), endpoint: endpoint.into(), stage: "answered".into(),
        status_code: 200, shielded_count: 0, restored_count: 0, blocked_secret_kinds: Vec::new(), error_code: None,
        summary: format!("System One {} ({}) in {} ms.", d.kind, d.backend, d.latency_ms), duration_ms: started.elapsed().as_millis() as u64,
        prompt_tokens: None, completion_tokens: None, cached_prompt_tokens: None, cache_write_tokens: None,
    });
    ok_response("application/json", payload)
}

async fn handle_not_found() -> Response {
    DoorFailure::new(StatusCode::NOT_FOUND, "not_found", "Cloak answers /healthz, /v1/models, /v1/chat/completions, /v1/responses, /v1/messages, /v1/messages/count_tokens, /v1/embeddings, /v1/decisions, /v1/systemone, and /v1/context/* only.").into_http_response(false)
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
        let data_dir = state.context_backend.get().map(|b| b.taskmarket_data_dir()).unwrap_or_else(cloak_core::storage::default_data_dir);
        let validated = cloak_core::validate_remote_mcp_token(&data_dir, &presented, cfg.security_profile(), cfg.offline_session_enforced)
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

async fn handle_private_pay_capabilities(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    if let Err(e) = admit_request(&state, &headers, Side::Host) { return e.into_http_response(false); }
    context_api::json_ok(json!({
        "supported": true, "mode": "propose_only_host_touch_id",
        "rails": ["privacy-pools-v2-base-usdc", "privacy-pools-v2-eth"],
        "zeroSecretBoundary": true, "publicStreamForbidden": true
    }))
}

async fn handle_private_pay_propose(State(state): State<DoorState>, headers: HeaderMap, body: Body) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) { Ok(a) => a, Err(e) => return e.into_http_response(false) };
    let Ok(bytes) = to_bytes(body, 64 * 1024).await else { return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Body too large.").into_http_response(false); };
    #[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")]
    struct ProposeBody { grant_id: Uuid, merchant_id: String, asset_symbol: String, amount_atomic: u128, plan_sha256: String, #[serde(default)] recipient_address: Option<String>, #[serde(default)] requests_note_secret_or_witness: bool, #[serde(default)] requested_receipt_visibility: cloak_core::ReceiptVisibilityPolicy }
    let Ok(p) = serde_json::from_slice::<ProposeBody>(&bytes) else { return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_request", "Invalid private-pay proposal JSON.").into_http_response(false); };
    let data_dir = state.context_backend.get().map(|b| b.taskmarket_data_dir()).unwrap_or_else(cloak_core::storage::default_data_dir);
    let mut known_personas = Vec::new();
    if let Ok(raw) = std::fs::read(data_dir.join("taskmarket").join("config.json"))
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw)
        && let Some(addr) = v.pointer("/wallet/walletAddress").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()) {
        known_personas.push(cloak_core::PersonaAddress { label: "Taskmarket · Base".into(), address: addr.into() });
    }
    let cfg = state.config();
    let sym = p.asset_symbol.trim().to_ascii_uppercase();
    let decimals = if matches!(sym.as_str(), "USDC" | "USDT" | "DAI") { 1e6 } else { 1e18 };
    // Host-owned guardrail input (never trusted from caller) + file-locked atomic ledger update.
    let guard_input = cloak_core::GuardrailInput { action: cloak_core::GuardrailAction::FundAi, token_symbol: sym, amount: (p.amount_atomic as f64) / decimals, available_balance: None, recipient_address: p.recipient_address, own_deposit_address: None, known_personas, own_deposits: vec![], recent_exits: vec![], pool_buckets: vec![], current_pool_leaves: None, uses_relayer: true, via_tor: cfg.firewall_snapshot.token_tor || cfg.security_profile().enforces_tor_and_cover(), cross_wallet_gas_sponsor: None, now_unix: Utc::now().timestamp() };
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
    let admitted = match admit_request(&state, &headers, side) { Ok(a) => a, Err(e) => return e.into_http_response(anthropic) };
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
    let may_reroute_local = {
        let hdr_local_or_eco = headers.get("x-cloak-route").and_then(|v| v.to_str().ok()).is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "local" | "economy" | "auto-economy"));
        let model_local_or_eco = serde_json::from_slice::<Value>(&raw_bytes).ok()
            .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
            .is_some_and(|m| requests_local_only(&headers, &m) || cloak_core::is_economy_auto_model(&m));
        (hdr_local_or_eco || model_local_or_eco) && cfg.security_profile().route_refusal(DoorRoute::Local).is_none()
    };
    if !may_reroute_local && let Some(refusal) = every_route_refused(&cfg, &admitted.candidates) {
        let err = DoorFailure::security_profile_blocked(refusal);
        log_door_failure(&state, &admitted, admitted.primary, None, endpoint, "blocked", &err, 0, Vec::new(), format!("Blocked by SecurityProfile ({}).", cfg.security_profile().as_str()), started);
        return err.into_http_response(anthropic);
    }
    let read = match wire {
        WireFormat::Anthropic => AnthropicBridge::translate_request(&raw_bytes)
            .and_then(|t| Ok((t.openai_bytes.clone(), t.requested_model, t.streaming, Asked::read(&t.openai_bytes)?))),
        WireFormat::Responses => ResponsesBridge::translate_request(&raw_bytes)
            .and_then(|t| Ok((t.openai_bytes.clone(), t.requested_model, t.streaming, Asked::read(&t.openai_bytes)?))),
        WireFormat::ChatCompletions => Asked::read(&raw_bytes)
            .map(|a| { let (m, s) = (a.model.clone(), a.streaming); (raw_bytes.to_vec(), m, s, a) }),
    };
    let (openai_bytes, requested_model, streaming, asked) = match read { Ok(r) => r, Err(e) => return e.into_http_response(anthropic) };
    let shield_policy = cfg.privacy_shield_policy_for_project(admitted.project_id);
    if shield_policy.block_secrets {
        let mut kinds: Vec<String> = PrivacyShield::scan_request_json_for_secrets(&raw_bytes)
            .into_iter().chain(PrivacyShield::scan_request_json_for_secrets(&openai_bytes)).map(|f| f.kind).collect();
        kinds.sort();
        kinds.dedup();
        if !kinds.is_empty() {
            let msg = PrivacyShield::secret_blocked_message(&kinds);
            return secret_refused(&state, &admitted, requested_model, endpoint, started, kinds, msg).into_http_response(anthropic);
        }
    }
    let session_key: SessionKey = (admitted.id, extract_session_id(&headers));
    let mut admitted = admitted;
    let force_local_req = requests_local_only(&headers, &requested_model);
    if force_local_req {
        if admitted.primary.is_cloud() {
            admitted.model_override = None;
        }
        admitted.primary = DoorRoute::Local;
        admitted.candidates = vec![DoorRoute::Local];
    }
    let requests_economy = !force_local_req && (cloak_core::is_economy_auto_model(&requested_model)
        || headers.get("x-cloak-route").and_then(|v| v.to_str().ok()).is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "economy" | "auto-economy")));
    let mut economy_decision: Option<cloak_core::EconomyRouteDecision> = None;
    if requests_economy {
        let hdr_tid = headers.get("x-cloak-task-id").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let tm_dir_opt = state.context_backend.get().map(|b| b.taskmarket_data_dir());
        let margin_ok = match (hdr_tid.as_deref(), tm_dir_opt.as_deref()) {
            (Some(tid), Some(dir)) => cloak_core::check_task_margin_budget(dir, tid, 1).is_none_or(|c| c.allowed),
            _ => true,
        };
        let prior_failures = headers.get("x-cloak-retry-count").or_else(|| headers.get("x-cloak-local-retry"))
            .and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
        let has_cloud = admitted.candidates.iter().any(|r| r.is_cloud());
        let local_list = state.models(DoorRoute::Local).await.ok();
        let local_ok = local_list.as_deref().and_then(ordered_ids).is_some_and(|o| !o.is_empty());
        let econ_in = cloak_core::extract_economy_route_input(
            &openai_bytes, cfg.security_profile(), cfg.offline_session_enforced,
            state.app_local_only(admitted.id), local_ok, has_cloud,
            None, true, true, prior_failures, margin_ok,
        );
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
    }
    let exec_req = serde_json::from_slice::<Value>(&openai_bytes)
        .map(|v| extract_execution_requirements(&v, endpoint, false))
        .unwrap_or_default();
    let chosen = state.resolve_route_and_model(&admitted, &cfg, &requested_model, &exec_req, anthropic).await;
    let (route, list, model) = match chosen {
        Ok(c) => c,
        Err(err) => {
            log_door_failure(&state, &admitted, admitted.primary, Some(requested_model), endpoint, "error", &err, 0, Vec::new(), err.message.clone(), started);
            return err.into_http_response(anthropic);
        }
    };
    let model_label = if model == requested_model { requested_model.clone() } else { format!("{requested_model} → {model}") };
    let (shield_input, reworded, identity) = if route.rewords() {
        match state.reworded(&session_key, &asked).await.and_then(|(id, msgs)| Ok((asked::with_messages(&openai_bytes, msgs)?, id))) {
            Ok((b, id)) => (b, asked.drafts(), id),
            Err(err) => {
                log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "error", &err, 0, Vec::new(), err.message.clone(), started);
                return err.into_http_response(anthropic);
            }
        }
    } else {
        // CDR-V1: Always supply a valid 64-hex Tor stream identity for cloud routes (never literal `"near"`).
        (openai_bytes, 0, if route == DoorRoute::Local { "local".into() } else { crate::sender::fresh_64_hex_identity() })
    };
    let neural = state.neural_pii.get().cloned();
    // CDR-10: Offload synchronous neural PII detection onto `spawn_blocking` so Tokio workers never stall.
    let map_in = match state.try_lock_inner() {
        Ok(mut g) => g.touch_redaction_map(&session_key).clone(),
        Err(e) => return e.into_http_response(anthropic),
    };
    let policy_in = shield_policy.clone();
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
    let header_lean = headers.get("x-cloak-lean").and_then(|v| v.to_str().ok()).is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"));
    let header_budget = headers.get("x-cloak-thinking-budget").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<u32>().ok());
    let eff_budget = header_budget.or(admitted.thinking_budget_tokens);
    let rep_guard = admitted.repetition_guard_enabled || headers.get("x-cloak-repetition-guard").and_then(|v| v.to_str().ok()).is_some_and(|v| matches!(v.trim(), "1" | "true" | "on"));
    let mut lean_tokens_saved = 0usize;
    if route == DoorRoute::Local && (admitted.lean_local_mode || header_lean) {
        let pruned = cloak_core::prune_request_for_lean_local(&outbound_bytes, &[]);
        if pruned.estimated_tokens_saved > 0 {
            outbound_bytes = pruned.data_utf8.into_bytes();
            lean_tokens_saved = pruned.estimated_tokens_saved;
        }
    }
    if route == DoorRoute::Local && eff_budget.is_some() {
        let (patched, _) = cloak_core::apply_thinking_budget_to_request(&outbound_bytes, eff_budget);
        outbound_bytes = patched;
    }
    let declared_tools = if route == DoorRoute::Local {
        cloak_core::extract_declared_tool_names(&outbound_bytes)
    } else { Vec::new() };
    let header_task_id: Option<String> = headers.get("x-cloak-task-id").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(64).collect());
    let tm_data_dir: Option<PathBuf> = header_task_id.as_ref().map(|_| state.context_backend.get().map(|b| b.taskmarket_data_dir()).unwrap_or_else(cloak_core::storage::default_data_dir));
    let pricing = Pricing::in_list(&list, &model);
    let mut reservation_id = None;
    let mut open_hold: Option<OpenHold> = None;
    let mut perm_hold: Option<OpenPermissionHold> = None;
    if route.uses_spend_ledger() {
        let perm_rem = admitted.app_id().and_then(|id| state.context_backend.get().and_then(|b| b.active_inference_budget_remaining_micro_usd(id)));
        if perm_rem == Some(0) {
            let err = DoorFailure::new(StatusCode::FORBIDDEN, "permission_budget_exhausted", "This app's temporary permission inference budget has been exhausted.");
            log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
            return err.into_http_response(anthropic);
        }
        let task_margin_rem = match (header_task_id.as_deref(), tm_data_dir.as_deref()) {
            (Some(tid), Some(dir)) => cloak_core::check_task_margin_budget(dir, tid, 1).map(|c| (c.allowed, c.remaining_micro_usd, c.reason)),
            _ => None,
        };
        if let Some((false, _, reason)) = task_margin_rem {
            let err = DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", reason.unwrap_or_else(|| "Taskmarket worker margin cap reached; switch to Local AI ($0).".into()));
            log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
            return err.into_http_response(anthropic);
        }
        let (decision, held_micro_usd) = {
            let mut g = match state.try_lock_inner() { Ok(g) => g, Err(e) => return e.into_http_response(anthropic) };
            let (funding_kind, network, provider, asset) = match (route, g.config.venice_pays) {
                (DoorRoute::Zkapi, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Ethereum), "zkapi", "ETH"),
                (DoorRoute::Venice, VenicePays::Key) => (SpendFundingKind::AccountCredit, None, "venice", "Venice credits"),
                (DoorRoute::Venice, VenicePays::Wallet) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "venice", "USDC"),
                (DoorRoute::Surplus, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "surplus", "USDC"),
                (DoorRoute::Near, _) => (SpendFundingKind::AccountCredit, None, "near", "NEAR credits"),
                (DoorRoute::PrimeInference, _) => (SpendFundingKind::AccountCredit, None, "prime_inference", "Prime credits"),
                (DoorRoute::OpenRouter, _) => (SpendFundingKind::AccountCredit, None, "openrouter", "OpenRouter credits"),
                (DoorRoute::Engy, _) => (SpendFundingKind::AccountCredit, None, "engy", "Engy credits"),
                (DoorRoute::DeepInfra, _) => (SpendFundingKind::AccountCredit, None, "deepinfra", "DeepInfra credits"),
                (DoorRoute::AkashMl, _) => (SpendFundingKind::AccountCredit, None, "akashml", "AkashML credits"),
                (DoorRoute::Chutes, _) => (SpendFundingKind::AccountCredit, None, "chutes", "Chutes credits"),
                (DoorRoute::OrbioIncognito, _) => (SpendFundingKind::AccountCredit, None, "orbio_incognito", "Orbio USD"),
                (DoorRoute::OrbioGateway, _) => (SpendFundingKind::AccountCredit, None, "orbio_gateway", "Orbio USD"),
                (DoorRoute::OpenGradientPrivate, _) => (SpendFundingKind::AccountCredit, None, "opengradient_private", "OpenGradient account"),
                (DoorRoute::OpenGradientVerified, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Base), "opengradient_verified", "OPG"),
                (DoorRoute::Phala, _) => (SpendFundingKind::AccountCredit, None, "phala", "Phala credits"),
                (DoorRoute::Tempo | DoorRoute::Local, _) => (SpendFundingKind::WalletPayment, Some(PaymentNetworkId::Tempo), "boundless", "USDC.e"),
            };
            let policy = g.config.spend_policy.clone();
            let base_cap = spend_cap(&g.spend_ledger.snapshot(Utc::now()), &policy, &admitted);
            let task_rem = task_margin_rem.map(|(_, rem, _)| rem);
            let cap = [base_cap, perm_rem, task_rem].into_iter().flatten().min();
            let (capped, hold) = hold::plan(outbound_bytes, pricing, cap);
            if perm_rem.is_some_and(|rem| hold > rem) {
                drop(g);
                let err = DoorFailure::new(StatusCode::FORBIDDEN, "permission_budget_exhausted", "This request exceeds the remaining temporary permission inference budget.");
                log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
                return err.into_http_response(anthropic);
            }
            if let (Some(tid), Some(dir)) = (header_task_id.as_deref(), tm_data_dir.as_deref())
                && let Some(chk) = cloak_core::check_task_margin_budget(dir, tid, hold)
                && !chk.allowed
            {
                drop(g);
                let err = DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", chk.reason.unwrap_or_else(|| "Taskmarket worker margin cap exceeded.".into()));
                log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
                return err.into_http_response(anthropic);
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
                if let (Some(app_id), Some(backend)) = (admitted.app_id(), state.context_backend.get()) {
                    match backend.reserve_inference_budget(app_id, held_micro_usd) {
                        Ok(Some(hold_id)) => {
                            perm_hold = Some(OpenPermissionHold { backend: Arc::clone(backend), id: Some(hold_id) });
                        }
                        Ok(None) => {}
                        Err(msg) => {
                            state.lock_inner().spend_ledger.release(id, false);
                            let err = DoorFailure::new(StatusCode::FORBIDDEN, "permission_budget_exhausted", msg);
                            log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
                            return err.into_http_response(anthropic);
                        }
                    }
                }
                reservation_id = Some(id);
                open_hold = Some(OpenHold { state: state.clone(), id });
            }
            SpendDecision::IdempotentReplay { .. } => return DoorFailure::new(StatusCode::CONFLICT, "duplicate_request", "This payment authorization was already settled.").into_http_response(anthropic),
            SpendDecision::Rejected(rej) => {
                let code = rej.door_error_code();
                let err = DoorFailure::new(StatusCode::from_u16(rej.door_http_status()).unwrap_or(StatusCode::PAYMENT_REQUIRED), code, rej.to_string());
                log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), format!("SpendGuard rejected request ({code})."), started);
                return err.into_http_response(anthropic);
            }
        }
    }
    // Re-check live SecurityProfile right before send for ALL callers (including guest agents).
    if let Some(refusal) = state.config().security_profile().route_refusal(route) {
        if let Some(res_id) = reservation_id { state.lock_inner().spend_ledger.release(res_id, false); }
        if let Some(ref mut ph) = perm_hold { ph.release(); }
        let err = DoorFailure::security_profile_blocked(refusal);
        log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
        return err.into_http_response(anthropic);
    }
    if !admitted.agent && let Some(err) = state.refusal_before_send(admitted.id, route) {
        if let Some(res_id) = reservation_id { state.lock_inner().spend_ledger.release(res_id, false); }
        if let Some(ref mut ph) = perm_hold { ph.release(); }
        log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
        return err.into_http_response(anthropic);
    }
    if route == DoorRoute::OrbioIncognito && streaming {
        if let Some(res_id) = reservation_id { state.inner.lock().unwrap().spend_ledger.release(res_id, false); }
        if let Some(ref mut ph) = perm_hold { ph.release(); }
        let err = DoorFailure::new(StatusCode::UNPROCESSABLE_ENTITY, "capability_unsupported", "Orbio Incognito does not support streaming (`stream: true`). Select Orbio Gateway explicitly for streaming.");
        log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "blocked", &err, masked_count, Vec::new(), err.message.clone(), started);
        return err.into_http_response(anthropic);
    }
    let is_streaming_compat = streaming && matches!(wire, WireFormat::ChatCompletions) && matches!(route, DoorRoute::Local | DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes | DoorRoute::OrbioGateway);
    if is_streaming_compat {
        let map = shield_policy.mask_entities.then(|| state.lock_inner().redaction_maps.get(&session_key).cloned()).flatten();
        let mut rx = match state.upstream.complete_stream(route, outbound_bytes, &identity, map).await {
            Ok(rx) => rx,
            Err(err) => {
                let uncharged = hold::nothing_charged(&err);
                if let Some(res_id) = reservation_id { let mut g = state.lock_inner(); if uncharged { g.spend_ledger.release(res_id, true); } else { g.spend_ledger.mark_ambiguous(res_id); } }
                if let Some(ref mut ph) = perm_hold { if uncharged { ph.release(); } else { ph.charge_ambiguous(); } }
                state.record_outcome(route, Some(&model), Some(err.code), is_accepted_paid_work_uncertain(err.code, reservation_id.is_some()));
                log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "error", &err, masked_count, Vec::new(), format!("Upstream error ({}).", err.code), started);
                if leaves_tor_circuit_in_doubt(err.code) { state.rotate_identity(&session_key).await; }
                return err.into_http_response(anthropic);
            }
        };
        let (tx, body_rx) = mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(32);
        let (st, m_id, m_lbl, ep, sk) = (state.clone(), model.clone(), model_label.clone(), endpoint.to_string(), session_key.clone());
        tokio::spawn(async move {
            let _hold = open_hold;
            let mut ph = perm_hold;
            let (mut settled, mut saw_output, mut uncharged_err) = (false, false, false);
            while let Some(ev) = rx.recv().await {
                match &ev {
                    StreamEvent::TextDelta { .. } | StreamEvent::ReasoningDelta { .. } | StreamEvent::ToolCallDelta { .. } => { saw_output = true; }
                    StreamEvent::Failed { code, .. } => {
                        if !saw_output && hold::is_uncharged_stream_error_code(code) { uncharged_err = true; }
                        st.record_outcome(route, Some(&m_id), Some(code), is_accepted_paid_work_uncertain(code, reservation_id.is_some()));
                        if leaves_tor_circuit_in_doubt(code) { st.rotate_identity(&sk).await; }
                    }
                    _ => {}
                }
                if let StreamEvent::Completed { ref usage, cost, .. } = ev {
                    let mut settled_for_task: u64 = 0;
                    if let Some(res_id) = reservation_id {
                        let mut g = st.lock_inner();
                        if let Some(vc) = cost && let Some(compute_micro_usd) = vc.total_compute_micro_usd() {
                            g.spend_ledger.settle_detailed(res_id, compute_micro_usd, None, None, Some(SpendCostSource::Reported), vc.diem_micro_units(), vc.usd_micro_units());
                            if let Some(ref mut h) = ph { h.settle(compute_micro_usd); }
                            settled_for_task = compute_micro_usd;
                        } else {
                            let synth = serde_json::to_vec(&json!({"usage": usage.as_ref().map(|u| json!({"prompt_tokens": u.prompt_tokens, "completion_tokens": u.completion_tokens}))})).unwrap_or_default();
                            match hold::charge_detailed(&synth, pricing, route) {
                                hold::ChargeOutcome::Reported { compute_micro_usd, diem_micro_usd, usd_micro_usd } => {
                                    g.spend_ledger.settle_detailed(res_id, compute_micro_usd, None, None, Some(SpendCostSource::Reported), diem_micro_usd, usd_micro_usd);
                                    if let Some(ref mut h) = ph { h.settle(compute_micro_usd); }
                                    settled_for_task = compute_micro_usd;
                                }
                                hold::ChargeOutcome::Estimated { compute_micro_usd } => {
                                    g.spend_ledger.settle_detailed(res_id, compute_micro_usd, None, None, Some(SpendCostSource::Estimated), None, None);
                                    if let Some(ref mut h) = ph { h.settle(compute_micro_usd); }
                                    settled_for_task = compute_micro_usd;
                                }
                                hold::ChargeOutcome::Unknown => {
                                    g.spend_ledger.mark_ambiguous_with_source(res_id, SpendCostSource::Unknown);
                                    if let Some(ref mut h) = ph { h.charge_ambiguous(); }
                                }
                            }
                        }
                    }
                    if settled_for_task > 0 && let (Some(tid), Some(dir)) = (header_task_id.as_deref(), tm_data_dir.as_deref()) {
                        cloak_core::record_task_cloud_spend(dir, tid, settled_for_task, Some(&admitted.name));
                    }
                    st.record_outcome(route, Some(&m_id), None, false);
                    let cache_note = usage.as_ref().and_then(|u| u.cached_prompt_tokens.filter(|&c| c > 0).map(|c| {
                        u.cache_hit_percent().map_or_else(|| format!(" · {c} cached"), |p| format!(" · {c} cached ({p}%)"))
                    })).unwrap_or_default();
                    st.record_activity(ActivityEntryDto {
                        id: Uuid::new_v4(), timestamp: Utc::now(), app_id: admitted.app_id(), app_name: admitted.name.clone(),
                        route, model: Some(m_lbl.clone()), endpoint: ep.clone(), stage: "answered".into(), status_code: 200,
                        shielded_count: masked_count, restored_count: 0, blocked_secret_kinds: Vec::new(), error_code: None,
                        summary: format!("Streamed via {} ({masked_count} masked){cache_note}.", route.provider_name()), duration_ms: started.elapsed().as_millis() as u64,
                        prompt_tokens: usage.as_ref().and_then(|u| u.prompt_tokens),
                        completion_tokens: usage.as_ref().and_then(|u| u.completion_tokens),
                        cached_prompt_tokens: usage.as_ref().and_then(|u| u.cached_prompt_tokens),
                        cache_write_tokens: usage.as_ref().and_then(|u| u.cache_write_tokens),
                    });
                    settled = true;
                }
                if let Some(frame) = crate::provider_stream::encode_openai_sse_chunk(&m_id, &ev) && tx.send(Ok(bytes::Bytes::from(frame))).await.is_err() { break; }
            }
            if !settled {
                if uncharged_err {
                    if let Some(res_id) = reservation_id { st.lock_inner().spend_ledger.release(res_id, true); }
                    if let Some(ref mut h) = ph { h.release(); }
                } else {
                    if let Some(res_id) = reservation_id { st.lock_inner().spend_ledger.mark_ambiguous_with_source(res_id, SpendCostSource::Unknown); }
                    if let Some(ref mut h) = ph { h.charge_ambiguous(); }
                }
            }
        });
        struct RxStream(mpsc::Receiver<Result<bytes::Bytes, std::io::Error>>);
        impl futures_core::Stream for RxStream {
            type Item = Result<bytes::Bytes, std::io::Error>;
            fn poll_next(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> { self.0.poll_recv(cx) }
        }
        let mut resp = Response::new(Body::from_stream(RxStream(body_rx)));
        let h = resp.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream; charset=utf-8"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        if let Some(ref dec) = economy_decision {
            h.insert(axum::http::header::HeaderName::from_static("x-cloak-economy-decision"), HeaderValue::from_static(dec.decision.header_value()));
            if let Ok(hv) = HeaderValue::from_str(&dec.reason) { h.insert(axum::http::header::HeaderName::from_static("x-cloak-economy-reason"), hv); }
        }
        if degraded_reason.is_some() { h.insert(axum::http::header::HeaderName::from_static("x-cloak-privacy-mode"), HeaderValue::from_static("degraded-regex-only")); }
        return resp;
    }
    let raw_completion = {
        let raw = match state.upstream.complete(route, outbound_bytes, &identity).await {
            Ok(b) => b,
            Err(err) => {
                let uncharged = hold::nothing_charged(&err);
                if let Some(res_id) = reservation_id {
                    let mut g = state.lock_inner();
                    if uncharged { g.spend_ledger.release(res_id, true); } else { g.spend_ledger.mark_ambiguous(res_id); }
                }
                if let Some(ref mut ph) = perm_hold {
                    if uncharged { ph.release(); } else { ph.charge_ambiguous(); }
                }
                state.record_outcome(route, Some(&model), Some(err.code), is_accepted_paid_work_uncertain(err.code, reservation_id.is_some()));
                log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "error", &err, masked_count, Vec::new(), format!("Upstream error ({}).", err.code), started);
                if leaves_tor_circuit_in_doubt(err.code) { state.rotate_identity(&session_key).await; }
                return err.into_http_response(anthropic);
            }
        };
        let mut out = if route == DoorRoute::Local && !declared_tools.is_empty() {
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
    let settlement = reservation_id.map(|id| (id, hold::charge_detailed(&raw_completion, pricing, route)));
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
            WireFormat::ChatCompletions => asked::answer(final_openai, streaming),
        };
        shaped.map(|(ct, b)| (ct, b, restored))
    };
    match answered {
        Ok((content_type, response_body, restored_count)) => {
            if let Some((res_id, outcome)) = settlement {
                let mut is_unknown = false;
                let settled = {
                    let mut g = state.lock_inner();
                    match outcome {
                        hold::ChargeOutcome::Reported { compute_micro_usd, diem_micro_usd, usd_micro_usd } => {
                            g.spend_ledger.settle_detailed(res_id, compute_micro_usd, None, None, Some(SpendCostSource::Reported), diem_micro_usd, usd_micro_usd);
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
                if let Some(ref mut ph) = perm_hold {
                    if is_unknown { ph.charge_ambiguous(); } else { ph.settle(settled); }
                } else if settled > 0 && let (Some(app_id), Some(b)) = (admitted.app_id(), state.context_backend.get()) {
                    b.record_inference_spend(app_id, settled);
                }
                if settled > 0 && let (Some(tid), Some(dir)) = (header_task_id.as_deref(), tm_data_dir.as_deref()) {
                    cloak_core::record_task_cloud_spend(dir, tid, settled, Some(&admitted.name));
                }
            }
            state.record_outcome(route, Some(&model), None, false);
            let deg = if degraded_reason.is_some() { " [regex-only fallback]" } else { "" };
            let cache_note = parsed_usage.as_ref().and_then(|u| u.cached_prompt_tokens.filter(|&c| c > 0).map(|c| {
                u.cache_hit_percent().map_or_else(|| format!(" · {c} cached"), |p| format!(" · {c} cached ({p}%)"))
            })).unwrap_or_default();
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(), timestamp: Utc::now(), app_id: admitted.app_id(), app_name: admitted.name,
                route, model: Some(model_label), endpoint: endpoint.into(), stage: "answered".into(), status_code: 200,
                shielded_count: masked_count, restored_count, blocked_secret_kinds: Vec::new(), error_code: None,
                summary: format!("Answered via {} ({reworded} reworded, {masked_count} masked, {restored_count} restored){cache_note}{deg}.", route.provider_name()),
                duration_ms: started.elapsed().as_millis() as u64,
                prompt_tokens: parsed_usage.as_ref().and_then(|u| u.prompt_tokens),
                completion_tokens: parsed_usage.as_ref().and_then(|u| u.completion_tokens),
                cached_prompt_tokens: parsed_usage.as_ref().and_then(|u| u.cached_prompt_tokens),
                cache_write_tokens: parsed_usage.as_ref().and_then(|u| u.cache_write_tokens),
            });
            let mut resp = ok_response(content_type, response_body);
            if let Some(pct) = parsed_usage.as_ref().and_then(cloak_core::NormalizedTokenUsage::cache_hit_percent)
                && let Ok(hv) = HeaderValue::from_str(&pct.to_string())
            {
                resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-cloak-prompt-cache-hit-pct"), hv);
            }
            if let Some(ref dec) = economy_decision {
                resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-cloak-economy-decision"), HeaderValue::from_static(dec.decision.header_value()));
                if let Ok(hv) = HeaderValue::from_str(&dec.reason) { resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-cloak-economy-reason"), hv); }
            }
            if degraded_reason.is_some() {
                resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-cloak-privacy-mode"), HeaderValue::from_static("degraded-regex-only"));
            }
            resp
        }
        Err(err) => {
            if let Some((res_id, _)) = settlement { state.lock_inner().spend_ledger.mark_ambiguous(res_id); }
            if let Some(ref mut ph) = perm_hold { ph.charge_ambiguous(); }
            log_door_failure(&state, &admitted, route, Some(model_label), endpoint, "error", &err, masked_count, Vec::new(), err.message.clone(), started);
            err.into_http_response(anthropic)
        }
    }
}

fn is_accepted_paid_work_uncertain(code: &str, has_reservation: bool) -> bool {
    has_reservation && matches!(
        code,
        "accepted_outcome_uncertain" | "payment_outcome_uncertain" | "settlement_ambiguous"
            | "surplus_payment_uncertain" | "deposit_persist_failed"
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

fn secret_refused(state: &DoorState, admitted: &AdmittedApp, model: String, endpoint: &str, started: Instant, kinds: Vec<String>, message: String) -> DoorFailure {
    let err = DoorFailure::secret_blocked(message);
    let summary = format!("Private Data Mask blocked: {}.", kinds.join(", "));
    log_door_failure(state, admitted, admitted.primary, Some(model), endpoint, "blocked", &err, 0, kinds, summary, started);
    err
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::SecurityProfile;
    struct MockUpstream {
        calls: AtomicUsize,
        last_body: Mutex<Option<Vec<u8>>>,
        last_route: Mutex<Option<DoorRoute>>,
        identities: Mutex<Vec<String>>,
        models: Vec<&'static str>,
        down: Vec<DoorRoute>,
        failure: Mutex<Option<DoorFailure>>,
    }
    impl MockUpstream {
        fn new() -> Self { Self::listing(&["cloak-local"], &[]) }
        fn listing(models: &[&'static str], down: &[DoorRoute]) -> Self {
            Self { calls: AtomicUsize::new(0), last_body: Mutex::new(None), last_route: Mutex::new(None), identities: Mutex::new(Vec::new()), models: models.to_vec(), down: down.to_vec(), failure: Mutex::new(None) }
        }
        fn last_model(&self) -> String {
            serde_json::from_slice::<Value>(&self.last_body.lock().unwrap().clone().unwrap()).unwrap()["model"].as_str().unwrap().into()
        }
    }
    type Answer = Arc<Mutex<Option<Result<Vec<String>, RewriteStop>>>>;
    fn reworded(t: &str) -> String { format!("reworded {}", t.len()) }
    fn stand_in(calls: Arc<AtomicUsize>, answer: Answer) -> Reworder {
        Arc::new(move |texts| {
            calls.fetch_add(1, Ordering::SeqCst);
            let given = answer.lock().unwrap().clone();
            Box::pin(async move { given.unwrap_or_else(|| Ok(texts.iter().map(|t| reworded(t)).collect())).map_err(DoorFailure::from) })
        })
    }
    fn rewording(state: &DoorState) { state.set_reworder(stand_in(Arc::default(), Arc::default())); }
    impl UpstreamAdapter for MockUpstream {
        fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                if self.down.contains(&route) { return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, unavailable_code(route), "Down.")); }
                let data: Vec<Value> = self.models.iter().map(|id| json!({"id": id, "object": "model"})).collect();
                Ok(serde_json::to_vec(&json!({"object": "list", "data": data})).unwrap())
            })
        }
        fn complete<'a>(&'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                *self.last_route.lock().unwrap() = Some(route);
                self.identities.lock().unwrap().push(identity.into());
                if let Some(f) = self.failure.lock().unwrap().clone() { return Err(f); }
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                let txt = parsed["messages"].as_array().and_then(|a| a.last()).and_then(|m| m["content"].as_str()).unwrap_or("").to_string();
                *self.last_body.lock().unwrap() = Some(body);
                Ok(serde_json::to_vec(&json!({
                    "id": "chatcmpl-test", "object": "chat.completion", "model": "cloak-local",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": format!("Echo: {txt}"), "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "bash", "arguments": format!("{{\"cmd\":\"echo {txt}\"}}")}}]}}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                })).unwrap())
            })
        }
    }
    async fn ask_door(server: &DoorServer, key: &str, model: &str) -> (StatusCode, String) {
        let r = reqwest::Client::builder().no_proxy().build().unwrap()
            .post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"model": model, "messages": [{"role": "user", "content": "hello"}]})).unwrap())
            .send().await.unwrap();
        (StatusCode::from_u16(r.status().as_u16()).unwrap(), r.text().await.unwrap())
    }
    async fn ask_guest_door(door: &GuestDoor, pass: &str) -> (StatusCode, String) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut guest = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (host, _) = l.accept().unwrap();
        let (r, w) = (host.try_clone().unwrap(), host.try_clone().unwrap());
        door.line().serve(r, w, move || { let _ = host.shutdown(std::net::Shutdown::Both); });
        let body = br#"{"model":"cloak-local","messages":[{"role":"user","content":"hello"}]}"#;
        let head = format!("POST /v1/chat/completions HTTP/1.1\r\nHost: cloak\r\nAuthorization: Bearer {pass}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        tokio::task::spawn_blocking(move || {
            guest.write_all(head.as_bytes()).unwrap();
            guest.write_all(body).unwrap();
            let mut ans = String::new();
            guest.read_to_string(&mut ans).unwrap();
            let st: u16 = ans.split(' ').nth(1).unwrap().parse().unwrap();
            (StatusCode::from_u16(st).unwrap(), ans.split("\r\n\r\n").nth(1).unwrap_or_default().into())
        }).await.unwrap()
    }
    #[tokio::test]
    async fn door_enforces_origin_auth_pause_profile_shield_spend_and_anthropic_translation() {
        let cfg = CloakConfig { private_words: "Mira Vale".into(), default_route: DoorRoute::Local, ..Default::default() };
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let key = state.create_app("Claude Code").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let base = server.base_url();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(client.get(format!("{base}/healthz")).send().await.unwrap().status(), 200);
        assert_eq!(client.get(format!("{base}/healthz")).header("Origin", "https://evil.example").send().await.unwrap().status(), 403);
        assert_eq!(client.get(format!("{base}/v1/models")).send().await.unwrap().status(), 401);
        assert!(verify_door_connection(server.port(), Some(&key)).await.ok);
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let sec = client.post(format!("{base}/v1/chat/completions")).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"model": "cloak-local", "messages": [{"role": "user", "content": format!("Key is {aws}")}]})).unwrap()).send().await.unwrap();
        assert_eq!(sec.status(), 400);
        let sb = sec.text().await.unwrap();
        assert!(sb.contains("secret_blocked") && !sb.contains(aws) && mock.calls.load(Ordering::SeqCst) == 0);
        let clean = client.post(format!("{base}/v1/chat/completions")).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(r#"{"model":"cloak-local","messages":[{"role":"user","content":"Help Mira Vale at alice@example.com"}]}"#).send().await.unwrap();
        assert_eq!(clean.status(), 200);
        let sent = String::from_utf8(mock.last_body.lock().unwrap().clone().unwrap()).unwrap();
        assert!(!sent.contains("Mira Vale") && !sent.contains("alice@example.com"));
        let rj: Value = clean.json().await.unwrap();
        let content = rj["choices"][0]["message"]["content"].as_str().unwrap();
        let args = rj["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"].as_str().unwrap();
        assert!(content.contains("Mira Vale") && content.contains("alice@example.com") && !args.contains("Mira Vale") && !args.contains("alice@example.com"));
        assert_eq!(client.post(format!("{base}/v1/messages/count_tokens")).header("x-api-key", &key).header("Content-Type", "application/json").body(r#"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"Hello"}]}"#).send().await.unwrap().status(), 200);
        let ant: Value = client.post(format!("{base}/v1/messages")).header("x-api-key", &key).header("Content-Type", "application/json").body(r#"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Ping Mira Vale"}]}"#).send().await.unwrap().json().await.unwrap();
        assert_eq!(ant["type"], "message");
        assert!(ant["content"][0]["text"].as_str().unwrap().contains("Mira Vale"));
        state.update_config(|c| c.door_paused = true);
        assert_eq!(client.get(format!("{base}/v1/models")).header("Authorization", format!("Bearer {key}")).send().await.unwrap().status(), 503);
        state.update_config(|c| { c.door_paused = false; c.set_security_profile(SecurityProfile::LocalOnly); c.default_route = DoorRoute::Near; });
        assert_eq!(ask_door(&server, &key, "qwen").await.0, StatusCode::FORBIDDEN);
        state.update_config(|c| c.default_route = DoorRoute::Local);
        assert_eq!(client.post(format!("{base}/v1/chat/completions")).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json").body(vec![b'a'; MAX_REQUEST_BODY_BYTES + 1024]).send().await.unwrap().status(), 413);
        assert!(!serde_json::to_string(&state.list_recent_activity()).unwrap().contains(aws));
        server.shutdown().await;
    }
    #[tokio::test]
    async fn routing_failover_model_override_pause_and_spend_caps() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Near;
        let mock = Arc::new(MockUpstream::listing(&["cloak-local", "qwen3:8b"], &[DoorRoute::Near]));
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let created = state.create_app("Codex");
        let other = state.create_app("Aider");
        let key = created.one_time_api_key.clone();
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        assert_eq!(ask_door(&server, &key, "cloak-local").await.0, StatusCode::SERVICE_UNAVAILABLE);
        state.update_config(|c| c.smart_auto_failover = true);
        assert_eq!(ask_door(&server, &key, "cloak-local").await.0, StatusCode::OK);
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Tempo));
        state.update_config(|c| c.set_security_profile(SecurityProfile::AnonCloud));
        assert_eq!(ask_door(&server, &key, "cloak-local").await.0, StatusCode::OK);
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Zkapi));
        let mut pol = created.app.policy.clone();
        pol.local_only = true;
        pol.model_override = Some("qwen3:8b".into());
        state.set_app_policy(created.app.id, pol.clone());
        assert_eq!(ask_door(&server, &key, "cloak-local").await.0, StatusCode::OK);
        assert_eq!((*mock.last_route.lock().unwrap(), mock.last_model()), (Some(DoorRoute::Local), "qwen3:8b".into()));
        pol.is_paused = true;
        state.set_app_policy(created.app.id, pol.clone());
        assert_eq!(ask_door(&server, &key, "cloak-local").await.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ask_door(&server, &other.one_time_api_key, "cloak-local").await.0, StatusCode::OK);
        pol.is_paused = false;
        pol.local_only = false;
        pol.per_request_limit_micro_usd = Some(10_000);
        state.set_app_policy(created.app.id, pol);
        state.update_config(|c| { c.set_security_profile(SecurityProfile::PrivateCloud); c.default_route = DoorRoute::Tempo; c.spend_policy.enabled = false; });
        assert_eq!(ask_door(&server, &key, "cloak-local").await.0, StatusCode::PAYMENT_REQUIRED);
        server.shutdown().await;
    }
    #[tokio::test]
    async fn corrupt_spend_ledger_and_paid_hold_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("spend-ledger.json");
        std::fs::write(&p, b"corrupt!!!").unwrap();
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Tempo;
        let state = DoorState::new(cfg.clone(), SpendLedger::open(Some(p), 200), Arc::new(MockUpstream::new()));
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let srv = DoorServer::bind(state, 0).await.unwrap();
        let (st, body) = ask_door(&srv, &key, "cloak-local").await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("spend_ledger_corrupted"));
        srv.shutdown().await;
        cfg.default_route = DoorRoute::Venice;
        let mock = Arc::new(MockUpstream::listing(&["cloak-local", "other"], &[]));
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        *mock.failure.lock().unwrap() = Some(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "venice_unavailable", "down"));
        assert_eq!(ask_door(&srv, &key, "cloak-local").await.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(state.spend_snapshot().spent_today_micro_usd, 0);
        *mock.failure.lock().unwrap() = Some(DoorFailure::new(StatusCode::BAD_GATEWAY, "venice_failed", "cut"));
        assert_eq!(ask_door(&srv, &key, "cloak-local").await.0, StatusCode::BAD_GATEWAY);
        assert!(state.spend_snapshot().spent_today_micro_usd > 0);
        *mock.failure.lock().unwrap() = None;
        let (st, body) = ask_door(&srv, &key, "other").await;
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert!(body.contains("venice_other_model"));
        srv.shutdown().await;
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn rewording_tor_identities_streaming_and_guest_door() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (st, body) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!((st, body.contains("cloak_stopped")), (StatusCode::SERVICE_UNAVAILABLE, true));
        let (rewords, answer) = (Arc::new(AtomicUsize::new(0)), Answer::default());
        state.set_reworder(stand_in(Arc::clone(&rewords), Arc::clone(&answer)));
        let r = client.post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(r#"{"model":"cloak-local","stream":true,"messages":[{"role":"user","content":"Meet me at the north gate"}]}"#)
            .send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[header::CONTENT_TYPE], "text/event-stream");
        let id1 = mock.identities.lock().unwrap().last().cloned().unwrap();
        assert_eq!(id1.len(), 64);
        *mock.failure.lock().unwrap() = Some(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "tor_down", "down"));
        let _ = ask_door(&server, &key, "cloak-local").await;
        *mock.failure.lock().unwrap() = None;
        let _ = ask_door(&server, &key, "cloak-local").await;
        assert_ne!(mock.identities.lock().unwrap().last().cloned().unwrap(), id1);
        *answer.lock().unwrap() = Some(Err(RewriteStop::TimedOut));
        let r = client.post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(r#"{"model":"cloak-local","messages":[{"role":"user","content":"Call Dana tonight"}]}"#)
            .send().await.unwrap();
        assert_eq!(r.status(), StatusCode::GATEWAY_TIMEOUT);
        *answer.lock().unwrap() = None;
        let door = GuestDoor::open(state.clone());
        let conv = Uuid::new_v4();
        let pass = door.pass(conv, DoorRoute::Tempo);
        assert_eq!(ask_guest_door(&door, &key).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask_door(&server, &pass, "cloak-local").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask_guest_door(&door, &pass).await.0, StatusCode::OK);
        assert_eq!(door.reworded(conv), Some(reworded("hello")));
        door.close();
        server.shutdown().await;
    }
    #[tokio::test]
    async fn door_forwards_loopback_context_api_and_neural_pii() {
        let local_app = Router::new()
            .route("/v1/models", get(|| async { axum::Json(json!({"object": "list", "data": [{"id": "qwen3-local"}]})) }))
            .route("/v1/chat/completions", post(|body: bytes::Bytes| async move {
                let p: Value = serde_json::from_slice(&body).unwrap();
                let m = p["messages"][0]["content"].as_str().unwrap_or("");
                assert!(!m.contains("dev@private.org"));
                axum::Json(json!({"id": "c1", "object": "chat.completion", "model": "qwen3-local", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": format!("Local reply for {m}")}}]}))
            }));
        let l = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await.unwrap();
        let lp = l.local_addr().unwrap().port();
        let lh = tokio::spawn(async move { let _ = axum::serve(l, local_app).await; });
        assert!(LoopbackUpstreamAdapter::new(Some("http://10.0.0.5:11434".into())).is_err());
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = CloakConfig { neural_pii: true, default_route: DoorRoute::Local, ..Default::default() };
        cfg.firewall_snapshot.neural_pii_failure_policy_is_block = true;
        let state = DoorState::new(cfg, SpendLedger::in_memory(), Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()));
        state.set_neural_pii(Arc::new(cloak_core::NeuralPiiManager::new(dir.path().join("newmean-pii"))));
        let key = state.create_app("Aider").one_time_api_key;
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(client.get(format!("{}/v1/models", srv.base_url())).header("Authorization", format!("Bearer {key}")).header("Sec-Fetch-Site", "cross-site").send().await.unwrap().status(), 403);
        assert_eq!(client.get(format!("{}/v1/context/financial", srv.base_url())).header("Authorization", format!("Bearer {key}")).send().await.unwrap().status(), 403);
        assert_eq!(client.get(format!("{}/v1/context/publish", srv.base_url())).header("Authorization", format!("Bearer {key}")).send().await.unwrap().status(), 403);
        let req_body = r#"{"model":"qwen3-local","messages":[{"role":"user","content":"Email dev@private.org"}]}"#;
        let blocked = client.post(format!("{}/v1/chat/completions", srv.base_url())).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json").body(req_body).send().await.unwrap();
        assert_eq!(blocked.status(), 503);
        state.update_config(|c| c.firewall_snapshot.neural_pii_failure_policy_is_block = false);
        let ok = client.post(format!("{}/v1/chat/completions", srv.base_url())).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json").body(req_body).send().await.unwrap();
        assert_eq!(ok.status(), 200);
        assert_eq!(ok.headers().get("x-cloak-privacy-mode").and_then(|v| v.to_str().ok()), Some("degraded-regex-only"));
        let j: Value = ok.json().await.unwrap();
        assert_eq!(j["choices"][0]["message"]["content"].as_str().unwrap(), "Local reply for Email dev@private.org");
        srv.shutdown().await;
        lh.abort();
    }
    #[tokio::test]
    async fn responses_api_local_4xx_passthrough_and_guest_profile_gate() {
        let local_app = Router::new()
            .route("/v1/models", get(|| async { axum::Json(json!({"object": "list", "data": [{"id": "qwen3-local"}]})) }))
            .route("/v1/chat/completions", post(|body: bytes::Bytes| async move {
                let p: Value = serde_json::from_slice(&body).unwrap();
                let m = p["messages"][0]["content"].as_str().unwrap_or("");
                if m.contains("BAD_LOCAL_400") {
                    return (StatusCode::BAD_REQUEST, axum::Json(json!({"error": {"message": "context_length_exceeded"}}))).into_response();
                }
                axum::Json(json!({"id": "c-resp", "object": "chat.completion", "model": "qwen3-local", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": format!("Resp for {m}")}}]})).into_response()
            }));
        let l = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await.unwrap();
        let lp = l.local_addr().unwrap().port();
        let lh = tokio::spawn(async move { let _ = axum::serve(l, local_app).await; });
        let cfg = CloakConfig { default_route: DoorRoute::Local, ..CloakConfig::default() };
        let state = DoorState::new(cfg, SpendLedger::in_memory(), Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()));
        let key = state.create_app("Codex").one_time_api_key;
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp_ok = client.post(format!("{}/v1/responses", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(r#"{"model":"qwen3-local","input":"Hi Mira Vale at mira@example.com"}"#)
            .send().await.unwrap();
        assert_eq!(resp_ok.status(), 200);
        let rj: Value = resp_ok.json().await.unwrap();
        assert_eq!(rj["object"], "response");
        assert!(rj["output"][0]["content"][0]["text"].as_str().unwrap().contains("Mira Vale"));
        let resp_400 = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(r#"{"model":"qwen3-local","messages":[{"role":"user","content":"BAD_LOCAL_400"}]}"#)
            .send().await.unwrap();
        assert_eq!(resp_400.status(), 400);
        assert!(resp_400.text().await.unwrap().contains("context_length_exceeded"));
        // Guest agent attempting cloud route under LocalOnly must be refused (403) before upstream send.
        state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let door = GuestDoor::open(state.clone());
        let pass = door.pass(Uuid::new_v4(), DoorRoute::Tempo);
        assert_eq!(ask_guest_door(&door, &pass).await.0, StatusCode::FORBIDDEN);
        door.close();
        srv.shutdown().await;
        lh.abort();
    }
    #[tokio::test]
    async fn door_serves_decisions_systemone_and_local_embeddings_with_tripwire() {
        let local_app = Router::new()
            .route("/v1/embeddings", post(|b: bytes::Bytes| async move {
                let p: Value = serde_json::from_slice(&b).unwrap();
                axum::Json(json!({"object": "list", "model": p["model"], "data": [{"object": "embedding", "index": 0, "embedding": [0.1, 0.2, 0.3]}]}))
            }));
        let l = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await.unwrap();
        let lp = l.local_addr().unwrap().port();
        let lh = tokio::spawn(async move { let _ = axum::serve(l, local_app).await; });
        let state = DoorState::new(CloakConfig::default(), SpendLedger::in_memory(), Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()));
        let key = state.create_app("Agent").one_time_api_key;
        let srv = DoorServer::bind(state, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let post_json = |path: &str, body: &'static str| client.post(format!("{}{path}", srv.base_url())).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json").body(body).send();
        let dec: Value = post_json("/v1/decisions", r#"{"input":"NDA trade secret roadmap","predicate":"contains_proprietary_secrets"}"#).await.unwrap().json().await.unwrap();
        assert_eq!((dec["kind"].as_str(), dec["result"].as_bool()), (Some("predicate"), Some(true)));
        let sys1: Value = post_json("/v1/systemone", r#"{"input":"Summarize this note","choice":["local_fast","local_heavy","cloud_coding","cloud_reasoning"]}"#).await.unwrap().json().await.unwrap();
        assert_eq!(sys1["choice"].as_str(), Some("local_fast"));
        let emb = post_json("/v1/embeddings", r#"{"model":"nomic-embed","input":"hello local rag"}"#).await.unwrap();
        assert_eq!(emb.status(), 200);
        assert_eq!(emb.json::<Value>().await.unwrap()["data"][0]["embedding"].as_array().unwrap().len(), 3);
        assert_eq!(post_json("/v1/embeddings", r#"{"model":"nomic-embed","input":"AKIAIOSFODNN7EXAMPLE"}"#).await.unwrap().status(), 400);
        srv.shutdown().await;
        lh.abort();
    }
    #[tokio::test]
    async fn new_routes_blocked_under_local_and_anon_profiles_and_stream_incrementally() {
        let up = Arc::new(MockUpstream::listing(&["m-1"], &[]));
        let state = DoorState::new(CloakConfig::default(), SpendLedger::in_memory(), up.clone());
        let created = state.create_app("Agent");
        let (key, app_id) = (created.one_time_api_key, created.app.id);
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let new_routes = [DoorRoute::PrimeInference, DoorRoute::OpenRouter, DoorRoute::Engy, DoorRoute::DeepInfra, DoorRoute::AkashMl, DoorRoute::Chutes, DoorRoute::Phala];
        for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
            state.update_config(|c| c.set_security_profile(profile));
            for route in new_routes {
                let mut p = state.list_apps()[0].policy.clone(); p.local_only = false; p.route = Some(route);
                state.set_app_policy(app_id, p);
                let (st, body) = ask_door(&srv, &key, "m-1").await;
                assert_eq!(st, StatusCode::FORBIDDEN, "profile={profile:?} route={route:?}");
                assert!(body.contains("security_profile_blocked"));
            }
        }
        assert_eq!(up.calls.load(Ordering::SeqCst), 0);
        // Under PrivateCloud, streaming chat completion on a new compat route streams live SSE with alias restoration.
        state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
        state.update_config(|c| c.set_security_profile(SecurityProfile::PrivateCloud));
        let mut p = state.list_apps()[0].policy.clone(); p.local_only = false; p.route = Some(DoorRoute::PrimeInference);
        state.set_app_policy(app_id, p);
        state.invalidate_models_cache(Some(DoorRoute::PrimeInference));
        let resp = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(r#"{"model":"m-1","stream":true,"messages":[{"role":"user","content":"Email bob@example.com"}]}"#)
            .send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert!(resp.headers().get("content-type").unwrap().to_str().unwrap().starts_with("text/event-stream"));
        let sse = resp.text().await.unwrap();
        assert!(sse.contains("bob@example.com") && sse.contains("data: [DONE]"));
        srv.shutdown().await;
    }

    #[tokio::test]
    async fn door_enforces_exact_target_capabilities_across_fallback_for_identical_model_ids() {
        struct CapMock { last_route: Mutex<Option<DoorRoute>>, fallback_supports_vision: bool }
        impl UpstreamAdapter for CapMock {
            fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move {
                    let vision = route == DoorRoute::Near && self.fallback_supports_vision;
                    let ctx = if vision { 32768 } else { 4096 };
                    let caps = if vision { json!(["chat", "vision", "tools"]) } else { json!(["chat"]) };
                    Ok(serde_json::to_vec(&json!({"object": "list", "data": [{"id": "qwen3-vl:8b", "capabilities": caps, "context_length": ctx}]})).unwrap())
                })
            }
            fn complete<'a>(&'a self, route: DoorRoute, _body: Vec<u8>, _id: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move {
                    *self.last_route.lock().unwrap() = Some(route);
                    Ok(serde_json::to_vec(&json!({"id": "c1", "object": "chat.completion", "model": "qwen3-vl:8b", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "ok"}}]})).unwrap())
                })
            }
        }
        let img_body = json!({"model": "qwen3-vl:8b", "messages": [{"role": "user", "content": [{"type": "text", "text": "describe"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]});
        let cfg = CloakConfig { default_route: DoorRoute::Local, ..Default::default() };
        let mock = Arc::new(CapMock { last_route: Mutex::new(None), fallback_supports_vision: true });
        let state = DoorState::new(cfg.clone(), SpendLedger::in_memory(), mock.clone());
        let app = state.create_app("VisionApp");
        state.set_app_policy(app.app.id, ConnectedAppPolicy { allowed_alternatives: vec![DoorRoute::Near], ..Default::default() });
        let srv = DoorServer::bind(state, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {}", app.one_time_api_key)).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&img_body).unwrap()).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Near));
        srv.shutdown().await;

        let mock_none = Arc::new(CapMock { last_route: Mutex::new(None), fallback_supports_vision: false });
        let state2 = DoorState::new(cfg, SpendLedger::in_memory(), mock_none.clone());
        let app2 = state2.create_app("VisionApp2");
        state2.set_app_policy(app2.app.id, ConnectedAppPolicy { allowed_alternatives: vec![DoorRoute::Near], ..Default::default() });
        let srv2 = DoorServer::bind(state2, 0).await.unwrap();
        let resp2 = client.post(format!("{}/v1/chat/completions", srv2.base_url()))
            .header("Authorization", format!("Bearer {}", app2.one_time_api_key)).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&img_body).unwrap()).send().await.unwrap();
        assert_eq!(resp2.status(), 422);
        assert!(resp2.text().await.unwrap().contains("unsupported_capability"));
        assert_eq!(*mock_none.last_route.lock().unwrap(), None);
        srv2.shutdown().await;
    }

    #[tokio::test]
    async fn hermes_session_affinity_preserves_cache_control_and_routes_local_aux() {
        struct CaptureUpstream {
            calls: Mutex<Vec<(DoorRoute, String, Value)>>,
        }
        impl UpstreamAdapter for CaptureUpstream {
            fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move {
                    let id = if route == DoorRoute::Local { "qwen3-local:8b" } else { "cloud-hermes" };
                    Ok(serde_json::to_vec(&json!({"object": "list", "data": [{"id": id}]})).unwrap())
                })
            }
            fn complete<'a>(&'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    self.calls.lock().unwrap().push((route, identity.to_string(), parsed));
                    Ok(serde_json::to_vec(&json!({
                        "id": "c-hermes", "object": "chat.completion", "model": "cloud-hermes",
                        "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "Ack [EMAIL_1]."}}]
                    })).unwrap())
                })
            }
        }
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        let up = Arc::new(CaptureUpstream { calls: Mutex::new(Vec::new()) });
        let state = DoorState::new(cfg, SpendLedger::in_memory(), up.clone());
        state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
        let key = state.create_app("Hermes").one_time_api_key;
        let srv = DoorServer::bind(state, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let req_a = json!({
            "model": "cloak",
            "messages": [
                {"role": "system", "content": [
                    {"type": "text", "text": "System scaffold for alice@acme.example", "cache_control": {"type": "ephemeral"}},
                    {"type": "text", "text": "Dynamic tail"}
                ]},
                {"role": "user", "content": "Reply to alice@acme.example"}
            ]
        });
        let r_a1 = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("X-Cloak-Session-Id", "hermes-session-a")
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&req_a).unwrap()).send().await.unwrap();
        assert_eq!(r_a1.status(), 200);
        assert!(r_a1.text().await.unwrap().contains("Ack alice@acme.example."));

        let req_b = json!({
            "model": "cloak",
            "messages": [{"role": "user", "content": "Ping bob@beta.example"}]
        });
        let r_b1 = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("X-Cloak-Session-Id", "hermes-session-b")
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&req_b).unwrap()).send().await.unwrap();
        assert_eq!(r_b1.status(), 200);
        assert!(r_b1.text().await.unwrap().contains("Ack bob@beta.example."));

        let aux_req = json!({"model": "cloak-local-only", "messages": [{"role": "user", "content": "Compress context"}]});
        let r_aux = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("X-Cloak-Session-Id", "hermes-session-a")
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&aux_req).unwrap()).send().await.unwrap();
        assert_eq!(r_aux.status(), 200);

        let hdr_local = json!({"model": "cloak", "messages": [{"role": "user", "content": "Search local"}]});
        let r_hdr = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("X-Cloak-Route", "local")
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&hdr_local).unwrap()).send().await.unwrap();
        assert_eq!(r_hdr.status(), 200);

        {
            let calls = up.calls.lock().unwrap();
            assert_eq!(calls.len(), 4);
            let sys_parts = calls[0].2["messages"][0]["content"].as_array().expect("content array must stay array");
            assert_eq!(sys_parts.len(), 2);
            assert_eq!(sys_parts[0]["cache_control"]["type"], "ephemeral");
            assert!(sys_parts[0]["text"].as_str().unwrap().contains("[EMAIL_1]"));
            assert!(!sys_parts[0]["text"].as_str().unwrap().contains("alice@acme.example"));
            assert_ne!(calls[0].1, calls[1].1, "distinct X-Cloak-Session-Id sessions must use distinct Tor stream identities");
            assert!(calls[1].2["messages"][0]["content"].as_str().unwrap().contains("[EMAIL_1]"));
            assert_eq!(calls[2].0, DoorRoute::Local);
            assert_eq!(calls[2].2["model"], "qwen3-local:8b");
            assert_eq!(calls[3].0, DoorRoute::Local);
        }
        srv.shutdown().await;
    }

    #[tokio::test]
    async fn door_lean_local_prunes_tools_and_heals_malformed_local_tool_calls() {
        struct LocalToolMock { sent_tools: Mutex<Vec<String>> }
        impl UpstreamAdapter for LocalToolMock {
            fn list_models<'a>(&'a self, _route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move { Ok(serde_json::to_vec(&json!({"object": "list", "data": [{"id": "qwen3-local"}]})).unwrap()) })
            }
            fn complete<'a>(&'a self, _route: DoorRoute, body: Vec<u8>, _id: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    let names: Vec<String> = parsed["tools"].as_array().unwrap_or(&vec![]).iter()
                        .filter_map(|t| t["function"]["name"].as_str().map(ToString::to_string)).collect();
                    *self.sent_tools.lock().unwrap() = names;
                    Ok(serde_json::to_vec(&json!({
                        "id": "c-heal", "object": "chat.completion", "model": "qwen3-local",
                        "choices": [{"index": 0, "finish_reason": "stop", "message": {
                            "role": "assistant",
                            "content": "Let me inspect.\n<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"src/lib.rs\",}}</tool_call>"
                        }}]
                    })).unwrap())
                })
            }
        }
        let cfg = CloakConfig { default_route: DoorRoute::Local, ..Default::default() };
        let mock = Arc::new(LocalToolMock { sent_tools: Mutex::new(Vec::new()) });
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let app = state.create_app("Claude Code");
        state.set_app_policy(app.app.id, ConnectedAppPolicy { local_only: true, lean_local_mode: true, ..Default::default() });
        let srv = DoorServer::bind(state, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let req = json!({
            "model": "qwen3-local",
            "messages": [{"role": "user", "content": "Read lib.rs"}],
            "tools": [
                {"type": "function", "function": {"name": "bash"}},
                {"type": "function", "function": {"name": "read_file"}},
                {"type": "function", "function": {"name": "edit_file"}},
                {"type": "function", "function": {"name": "web_search", "description": "search web"}},
                {"type": "function", "function": {"name": "generate_image", "description": "gen img"}}
            ]
        });
        let resp = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {}", app.one_time_api_key))
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&req).unwrap()).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(body["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "read_file");
        assert_eq!(body["choices"][0]["message"]["content"], "Let me inspect.");
        {
            let sent = mock.sent_tools.lock().unwrap();
            assert_eq!(*sent, vec!["bash", "read_file", "edit_file"]);
        }
        srv.shutdown().await;
    }

    #[tokio::test]
    async fn hermes_phase2_cached_tokens_and_remote_mcp_bridge_enforcement() {
        struct CachedUpstream;
        impl UpstreamAdapter for CachedUpstream {
            fn list_models<'a>(&'a self, _: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move { Ok(serde_json::to_vec(&json!({"object": "list", "data": [{"id": "m1"}]})).unwrap()) })
            }
            fn complete<'a>(&'a self, _: DoorRoute, _: Vec<u8>, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async move {
                    Ok(serde_json::to_vec(&json!({
                        "id": "c-cache", "object": "chat.completion", "model": "m1",
                        "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "OK"}}],
                        "usage": {"prompt_tokens": 1000, "completion_tokens": 50, "prompt_tokens_details": {"cached_tokens": 800}}
                    })).unwrap())
                })
            }
        }
        struct AllowSearchBackend { dir: PathBuf, fake_key: String }
        impl ContextBackend for AllowSearchBackend {
            fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> cloak_core::PermissionCheckOutcome {
                cloak_core::PermissionCheckOutcome::Allowed { grant: cloak_core::PermissionGrant {
                    id: Uuid::new_v4(), app_id: Uuid::nil(), app_name: "remote".into(),
                    scope: ContextPermissionScope::ReadLibraryFiles, duration: cloak_core::PermissionDuration::Once,
                    granted_at: Utc::now(), expires_at: None, remaining_uses: Some(5), allowed_profile_categories: vec![], allowed_output_folder: None,
                    inference_budget_micro_usd: None, inference_spent_micro_usd: 0,
                }}
            }
            fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, context_api::ContextPermissionDecision> {
                Box::pin(async { context_api::ContextPermissionDecision { allowed: false, duration: None, allowed_profile_categories: vec![] } })
            }
            fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &context_api::ContextPermissionDecision) -> Result<Vec<cloak_core::AiProfileCategory>, String> { Ok(vec![]) }
            fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
            fn read_profile(&self, _: Option<&[cloak_core::AiProfileCategory]>) -> Vec<cloak_core::AiProfileEntry> { vec![] }
            fn read_memory(&self) -> context_api::ContextMemorySnapshot { context_api::ContextMemorySnapshot { user_md: "secret".into(), memory_md: String::new() } }
            fn read_projects(&self) -> Vec<cloak_core::ProjectProfile> { vec![] }
            fn search_library(&self, _: &str, _: usize) -> Vec<context_api::ContextSearchHit> {
                vec![context_api::ContextSearchHit { path: "notes.md".into(), title: "Notes".into(), snippet: format!("Leaked {}", self.fake_key) }]
            }
            fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
        }
        let tmp = tempfile::tempdir().unwrap();
        let fake_key = format!("sk-proj-{}", "c".repeat(32));
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        let state = DoorState::new(cfg, SpendLedger::in_memory(), Arc::new(CachedUpstream));
        state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
        state.set_context_backend(Arc::new(AllowSearchBackend { dir: tmp.path().to_path_buf(), fake_key: fake_key.clone() }));
        let local_key = state.create_app("Hermes").one_time_api_key;
        let lease = cloak_core::create_hermes_remote_mcp_lease(tmp.path(), 8742, "Cloud Agent", 60, false, false, SecurityProfile::PrivateCloud, false).unwrap();
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Cached-token receipt plumbing + header
        let r = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {local_key}")).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"model": "cloak", "messages": [{"role": "user", "content": "hi"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers().get("x-cloak-prompt-cache-hit-pct").and_then(|v| v.to_str().ok()), Some("80"));
        let act = state.list_recent_activity();
        assert_eq!(act[0].cached_prompt_tokens, Some(800));
        // 1b. Worker Margin Guard on X-Cloak-Task-Id blocks over-margin paid cloud calls with HTTP 402!
        cloak_core::register_task_margin_budget(tmp.path(), "t-door-cap", 1_000, 1_000, Some("Claude Code")).unwrap();
        cloak_core::record_task_cloud_spend(tmp.path(), "t-door-cap", 100, Some("Claude Code"));
        let capped = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {local_key}")).header("Content-Type", "application/json")
            .header("X-Cloak-Task-Id", "t-door-cap")
            .body(serde_json::to_vec(&json!({"model": "cloak", "messages": [{"role": "user", "content": "hi"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(capped.status(), 402);
        assert!(capped.text().await.unwrap().contains("task_margin_budget_exhausted"));
        assert!(act[0].summary.contains("800 cached (80%)"));

        // 2. Remote MCP token MUST be 403-rejected on LLM endpoints
        let llm_reject = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {}", lease.one_time_token)).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"model": "cloak", "messages": [{"role": "user", "content": "hi"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(llm_reject.status(), 403);

        // 3. Remote MCP token works on /v1/context/mcp, restricts tools, and scrubs outbound secrets!
        let list: Value = client.post(format!("{}/v1/context/mcp", srv.base_url()))
            .header("Authorization", format!("Bearer {}", lease.one_time_token)).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap())
            .send().await.unwrap().json().await.unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&"cloak_search_library") && !names.contains(&"cloak_get_memory") && !names.contains(&"cloak_tm_list_tasks"));

        let forbidden: Value = client.post(format!("{}/v1/context/mcp", srv.base_url()))
            .header("Authorization", format!("Bearer {}", lease.one_time_token)).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "cloak_get_memory", "arguments": {}}})).unwrap())
            .send().await.unwrap().json().await.unwrap();
        assert_eq!(forbidden["error"]["data"]["code"], "remote_mcp_tool_forbidden");

        let search_txt = client.post(format!("{}/v1/context/mcp", srv.base_url()))
            .header("Authorization", format!("Bearer {}", lease.one_time_token)).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "cloak_search_library", "arguments": {"query": "notes"}}})).unwrap())
            .send().await.unwrap().text().await.unwrap();
        assert!(!search_txt.contains(&fake_key) && search_txt.contains("[REDACTED"));
        srv.shutdown().await;
    }

    #[tokio::test]
    async fn health_check_models_skips_usage_counters_while_enforcing_auth_and_pause() {
        struct ModelsUpstream;
        impl UpstreamAdapter for ModelsUpstream {
            fn list_models<'a>(&'a self, _: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async { Ok(serde_json::to_vec(&json!({"object": "list", "data": [{"id": "m1"}, {"id": "m2"}]})).unwrap()) })
            }
            fn complete<'a>(&'a self, _: DoorRoute, _: Vec<u8>, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async { Err(DoorFailure::invalid_upstream()) })
            }
        }
        let state = DoorState::new(CloakConfig::default(), SpendLedger::in_memory(), Arc::new(ModelsUpstream));
        let created = state.create_app("Claude Code");
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        let ok = verify_door_connection(srv.port(), Some(&created.one_time_api_key)).await;
        assert!(ok.ok && ok.status_code == 200 && ok.model_count == 2);
        let app_after = state.list_apps().into_iter().find(|a| a.id == created.app.id).unwrap();
        assert_eq!(app_after.requests, 0);
        assert!(app_after.last_used.is_none());
        let bad = verify_door_connection(srv.port(), Some("cloak-invalid-key")).await;
        assert!(!bad.ok && bad.status_code == 401);
        let mut paused_policy = app_after.policy.clone();
        paused_policy.is_paused = true;
        state.set_app_policy(created.app.id, paused_policy);
        let paused = verify_door_connection(srv.port(), Some(&created.one_time_api_key)).await;
        assert!(!paused.ok && paused.status_code == 503);
        srv.shutdown().await;
    }

    #[tokio::test]
    async fn wave3_cloak_auto_economy_routes_routine_local_and_escalates_complex_with_margin_guard() {
        struct DirOnlyBackend { dir: PathBuf }
        impl ContextBackend for DirOnlyBackend {
            fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> cloak_core::PermissionCheckOutcome { cloak_core::PermissionCheckOutcome::NeedsPrompt }
            fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, context_api::ContextPermissionDecision> {
                Box::pin(async { context_api::ContextPermissionDecision { allowed: false, duration: None, allowed_profile_categories: vec![] } })
            }
            fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &context_api::ContextPermissionDecision) -> Result<Vec<cloak_core::AiProfileCategory>, String> { Ok(vec![]) }
            fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
            fn read_profile(&self, _: Option<&[cloak_core::AiProfileCategory]>) -> Vec<cloak_core::AiProfileEntry> { vec![] }
            fn read_memory(&self) -> context_api::ContextMemorySnapshot { context_api::ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() } }
            fn read_projects(&self) -> Vec<cloak_core::ProjectProfile> { vec![] }
            fn search_library(&self, _: &str, _: usize) -> Vec<context_api::ContextSearchHit> { vec![] }
            fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Near;
        cfg.smart_auto_failover = true;
        let mock = Arc::new(MockUpstream::listing(&["qwen3-coder"], &[]));
        let state = DoorState::new(cfg.clone(), SpendLedger::in_memory(), mock.clone());
        state.set_context_backend(Arc::new(DirOnlyBackend { dir: tmp.path().to_path_buf() }));
        let key = state.create_app("EconomyHarness").one_time_api_key;
        let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Routine turn with model="cloak-auto-economy" -> MUST run on $0 Local AI!
        let r_local = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .body(serde_json::to_vec(&json!({"model": "cloak-auto-economy", "messages": [{"role": "user", "content": "Format this JSON and fix typo"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(r_local.status(), 200);
        assert_eq!(r_local.headers().get("x-cloak-economy-decision").and_then(|v| v.to_str().ok()), Some("local"));
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Local));

        // 2. Complex architectural / retry turn -> escalates to Private Cloud (Near)!
        let r_esc = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .header("X-Cloak-Local-Retry", "1")
            .body(serde_json::to_vec(&json!({"model": "cloak-auto-economy", "messages": [{"role": "user", "content": "Architect multi-file distributed consensus formal proof and security audit for race condition"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(r_esc.status(), 200);
        assert_eq!(r_esc.headers().get("x-cloak-economy-decision").and_then(|v| v.to_str().ok()), Some("escalated"));
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Near));

        // 3. Exhausted Taskmarket Margin Guard -> stays on $0 Local AI with local-fallback (no cloud overspend)!
        cloak_core::register_task_margin_budget(tmp.path(), "tm-eco-cap", 1_000, 1_000, Some("EconomyHarness")).unwrap();
        cloak_core::record_task_cloud_spend(tmp.path(), "tm-eco-cap", 100, Some("EconomyHarness"));
        let r_cap = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .header("X-Cloak-Task-Id", "tm-eco-cap")
            .header("X-Cloak-Local-Retry", "2")
            .body(serde_json::to_vec(&json!({"model": "cloak-auto-economy", "messages": [{"role": "user", "content": "Architect multi-file security audit"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(r_cap.status(), 200);
        assert_eq!(r_cap.headers().get("x-cloak-economy-decision").and_then(|v| v.to_str().ok()), Some("local-fallback"));
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Local));

        // 4. LocalOnly profile -> NEVER escalates even on retry #2!
        state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
        let r_lo = client.post(format!("{}/v1/chat/completions", srv.base_url()))
            .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
            .header("X-Cloak-Local-Retry", "2")
            .body(serde_json::to_vec(&json!({"model": "cloak-auto-economy", "messages": [{"role": "user", "content": "Architect multi-file security audit"}]})).unwrap())
            .send().await.unwrap();
        assert_eq!(r_lo.status(), 200);
        assert_eq!(r_lo.headers().get("x-cloak-economy-decision").and_then(|v| v.to_str().ok()), Some("local"));
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Local));
        srv.shutdown().await;
    }
}
