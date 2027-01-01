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
use chrono::{DateTime, Utc};
use cloak_core::state::CloudBackupPlan;
use cloak_core::{
    ActivityEntryDto, CloakConfig, ConnectedAppDto, ConnectedAppPolicy, ConnectedAppRecord,
    ContextPermissionScope, CreatedAppResponse, DoorConnectionCheck, DoorRoute, NeuralSpanDetector,
    PaymentNetworkId, PrivacyShield, PrivacyShieldError, RedactionMap, SmartPrivatePreset,
    SpendCostSource, SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote,
    SpendReceipt, SpendSnapshot, VenicePays, constant_time_eq, generate_app_api_key, hash_api_key,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;
use crate::anthropic::AnthropicBridge;
use crate::asked::{self, Asked, Memory};
use crate::chat_stream::ReplyTools;
use crate::cloud::venice_other_model;
use crate::context_api::{self, ContextBackend};
use crate::decisions::{DecisionEngine, DecisionRequest, SystemOneResponse};
use crate::error::DoorFailure;
use crate::failover::{ProviderCooldownSnapshot, ProviderHealth};
use crate::hold::{self, Pricing};
use crate::local_server::{
    EvidenceSource, ExecutionRequirements, LocalLoopbackClient, LocalServerError,
    evaluate_target_candidates, extract_execution_requirements, is_loopback_url,
    parse_target_evidence_from_models_list,
};
use crate::provider_stream::StreamEvent;
use crate::responses::ResponsesBridge;
use crate::rewrite::RewriteStop;

mod connected_apps;
pub use connected_apps::FileAppState;

pub const MAX_REQUEST_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ACTIVITY_ENTRIES: usize = 200;
const MODELS_CACHE_TTL: Duration = Duration::from_secs(60);
const BOUNDLESS_DEFAULT_MODEL: &str = "deepseek/deepseek-v4-flash-0731";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type Reworder = Arc<dyn Fn(Vec<String>) -> BoxFuture<'static, Result<Vec<String>, DoorFailure>> + Send + Sync>;

pub trait UpstreamAdapter: Send + Sync {
    fn local_identity(&self, _app: Uuid) -> String { "local".into() }
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    fn complete<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    /// Carry the amount approved for this request to adapters that sign a provider's quote.
    fn complete_reserved<'a>(
        &'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str, _reserved_micro_usd: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.complete(route, body, identity)
    }
    fn complete_stream_reserved<'a>(
        &'a self, route: DoorRoute, body: Vec<u8>, identity: &'a str, map: Option<RedactionMap>, _reserved_micro_usd: u64,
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
            Err(DoorFailure::unavailable(
                "embeddings_unavailable",
                format!("Local embeddings are not available on route {}.", route.provider_name()),
            ))
        })
    }
}

pub struct LoopbackUpstreamAdapter {
    local_server_url: Mutex<Option<String>>,
    resolve: Option<Box<dyn Fn() -> Result<LocalLoopbackClient, LocalServerError> + Send + Sync>>,
}

impl LoopbackUpstreamAdapter {
    fn validate_loopback(url: &Option<String>) -> Result<(), LocalServerError> {
        if let Some(u) = url && !is_loopback_url(u) { return Err(LocalServerError::NonLoopbackRejected(u.clone())); }
        Ok(())
    }
    pub fn new(local_server_url: Option<String>) -> Result<Self, LocalServerError> {
        Self::validate_loopback(&local_server_url)?;
        Ok(Self { local_server_url: Mutex::new(local_server_url), resolve: None })
    }

    pub fn for_managed(client: std::sync::Weak<LocalLoopbackClient>) -> Self {
        Self::from_resolver(move || client.upgrade().as_deref().cloned().ok_or(LocalServerError::NotConnected))
    }
    /// Resolve one client per call without publishing a temporary port or credential to other requests.
    pub fn from_resolver(f: impl Fn() -> Result<LocalLoopbackClient, LocalServerError> + Send + Sync + 'static) -> Self {
        Self { local_server_url: Mutex::new(None), resolve: Some(Box::new(f)) }
    }
    pub fn set_local_server_url(&self, url: Option<String>) -> Result<(), LocalServerError> {
        Self::validate_loopback(&url)?;
        if let Ok(mut g) = self.local_server_url.lock() { *g = url; }
        Ok(())
    }
    fn ensure_local(route: DoorRoute) -> Result<(), DoorFailure> {
        (route == DoorRoute::Local).then_some(()).ok_or_else(|| DoorFailure::unavailable(
            "route_unavailable",
            format!("{} cloud adapter is not attached to this Cloak Incognito instance.", route.provider_name()),
        ))
    }
    fn map_local_chat_err(err: LocalServerError) -> DoorFailure {
        use crate::chat_stream::ChatStreamError;
        match err {
            LocalServerError::Stream(ChatStreamError::EmptyReply) => DoorFailure::bad_gateway("empty_result", err.to_string()),
            LocalServerError::Stream(ChatStreamError::ThinkingLimit | ChatStreamError::Unfinished) => {
                DoorFailure::bad_gateway("incomplete_result", err.to_string())
            }
            LocalServerError::NotConnected => DoorFailure::unavailable("local_unavailable", err.to_string()),
            LocalServerError::ClientError { status, message } => {
                DoorFailure::from_u16(status, StatusCode::BAD_REQUEST, "local_request_error", message)
            }
            other => DoorFailure::bad_gateway("local_failed", other.to_string()),
        }
    }
    fn local_client(&self) -> Result<LocalLoopbackClient, DoorFailure> {
        if let Some(resolve) = &self.resolve {
            return resolve().map_err(|_| DoorFailure::unavailable("local_unavailable", "Start a local model in Local Models."));
        }
        let url = self.local_server_url.lock().ok().and_then(|g| g.clone()).ok_or_else(|| DoorFailure::unavailable(
            "local_unavailable",
            "No local loopback AI server is configured (configure Ollama, LM Studio, or llama-server on 127.0.0.1).",
        ))?;
        LocalLoopbackClient::new(url).map_err(|err| match err {
            LocalServerError::NonLoopbackRejected(bad) => {
                DoorFailure::forbidden("non_loopback_rejected", format!("Refused non-loopback local server address '{bad}'."))
            }
            other => DoorFailure::unavailable("local_unavailable", other.to_string()),
        })
    }
}

impl UpstreamAdapter for LoopbackUpstreamAdapter {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            Self::ensure_local(route)?;
            self.local_client()?.fetch_models().await.map_err(|e| DoorFailure::unavailable("local_unavailable", e.to_string()))
        })
    }
    fn complete<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            Self::ensure_local(route)?;
            self.local_client()?.with_local_identity(identity).chat_completions(&openai_body).await.map_err(Self::map_local_chat_err)
        })
    }
    fn complete_stream<'a>(
        &'a self, route: DoorRoute, openai_body: Vec<u8>, identity: &'a str, redaction_map: Option<RedactionMap>,
    ) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            Self::ensure_local(route)?;
            let client = self.local_client()?.with_local_identity(identity);
            let mut val: Value = serde_json::from_slice(&openai_body).unwrap_or_else(|_| json!({}));
            let model = val.get("model").and_then(Value::as_str).map(str::to_string);
            let stream_body = if val.get("stream").and_then(Value::as_bool) == Some(true) {
                openai_body
            } else {
                if let Some(o) = val.as_object_mut() {
                    o.insert("stream".into(), Value::Bool(true));
                }
                serde_json::to_vec(&val).unwrap_or(openai_body)
            };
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
                    for event in events { if tx.send(event).await.is_err() { return; } }
                }
            });
            Ok(rx)
        })
    }
    fn embeddings<'a>(&'a self, route: DoorRoute, openai_body: Vec<u8>) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            if route != DoorRoute::Local {
                return Err(DoorFailure::forbidden(
                    "embeddings_local_only",
                    "Cloak serves /v1/embeddings strictly on local on-device runners (zero cloud embedding leaks).",
                ));
            }
            self.local_client()?.embeddings(&openai_body).await
                .map_err(|e| DoorFailure::bad_gateway("local_embeddings_failed", e.to_string()))
        })
    }
}

type SessionKey = (Uuid, Option<String>);
const MAX_SESSION_SCOPES: usize = 64;

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteHeader {
    None,
    Economy,
    Route(DoorRoute),
}

fn parse_route_header(headers: &HeaderMap) -> Result<RouteHeader, DoorFailure> {
    let mut values = headers.get_all("x-cloak-route").iter();
    let Some(first) = values.next() else {
        return Ok(RouteHeader::None);
    };
    if values.next().is_some() {
        return Err(DoorFailure::bad_request(
            "invalid_route",
            "Multiple X-Cloak-Route headers are not allowed. Specify at most one route.",
        ));
    }
    let raw = first.to_str().map_err(|_| {
        DoorFailure::bad_request("invalid_route", "Header X-Cloak-Route must be valid UTF-8.")
    })?;
    if raw.contains(',') {
        return Err(DoorFailure::bad_request(
            "invalid_route",
            "Multiple X-Cloak-Route values are not allowed. Specify a single route.",
        ));
    }
    let slug = raw.trim();
    if slug.is_empty() {
        return Err(DoorFailure::bad_request(
            "invalid_route",
            "Header X-Cloak-Route must not be empty.",
        ));
    }
    if slug.eq_ignore_ascii_case("economy") || slug.eq_ignore_ascii_case("auto-economy") {
        return Ok(RouteHeader::Economy);
    }
    DoorRoute::from_cli_slug(slug)
        .map(RouteHeader::Route)
        .ok_or_else(|| {
            DoorFailure::bad_request(
                "invalid_route",
                format!(
                    "Unknown X-Cloak-Route '{slug}'. Use a valid Cloak provider slug, 'local', or 'economy'."
                ),
            )
        })
}

fn is_economy_route_header(headers: &HeaderMap) -> bool {
    matches!(parse_route_header(headers), Ok(RouteHeader::Economy))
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

pub(crate) fn is_local_model_alias(requested_model: &str) -> bool {
    let model = requested_model.trim();
    model.eq_ignore_ascii_case("cloak-local")
        || model.eq_ignore_ascii_case("cloak/cloak-local")
        || model.eq_ignore_ascii_case("cloak-local-only")
        || model.eq_ignore_ascii_case("cloak/cloak-local-only")
}

pub(crate) fn is_concrete_model(model: &str) -> bool {
    !is_local_model_alias(model) && !cloak_core::is_economy_auto_model(model)
        && !["cloak", "cloak/cloak", "cloak-auto", "cloak/cloak-auto"].iter()
            .any(|alias| model.trim().eq_ignore_ascii_case(alias))
}

fn requests_local_only(headers: &HeaderMap, requested_model: &str) -> bool {
    header_str(headers, "x-cloak-route").is_some_and(|v| v.eq_ignore_ascii_case("local"))
        || is_local_model_alias(requested_model)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorTransportKind {
    Local,
    Tor,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorRoutingOutcome {
    Answered,
    Blocked,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedRouteAttempt {
    pub route: DoorRoute,
    pub provider_name: String,
    pub reason: String,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorRoutingEvent {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub app_id: Option<Uuid>,
    pub app_name: String,
    pub endpoint: String,
    pub requested_route: DoorRoute,
    pub requested_provider: String,
    pub selected_route: DoorRoute,
    pub selected_provider: String,
    pub model: Option<String>,
    pub skipped_alternatives: Vec<SkippedRouteAttempt>,
    pub fallback_reason: Option<String>,
    pub transport: DoorTransportKind,
    pub destination_host: Option<String>,
    pub masked_count: usize,
    pub restored_count: usize,
    pub reworded_count: usize,
    pub blocked_secret_kinds: Vec<String>,
    pub prompt_tokens: Option<u64>,
    pub cached_prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub duration_ms: u64,
    pub status_code: u16,
    pub outcome: DoorRoutingOutcome,
    pub error_code: Option<String>,
    pub summary: String,
    pub blocked_action_hint: Option<String>,
}

impl DoorRoutingEvent {
    pub fn reply_withheld(&self) -> bool { self.error_code.as_deref() == Some("tool_reply_blocked") }

    pub fn request_blocked(&self) -> bool { self.outcome == DoorRoutingOutcome::Blocked && !self.reply_withheld() }

    pub fn display_provider(&self) -> &str {
        if self.request_blocked() { &self.requested_provider } else { &self.selected_provider }
    }
}

pub fn effective_transport_for_route(cfg: &CloakConfig, route: DoorRoute) -> DoorTransportKind {
    if route == DoorRoute::Local {
        return DoorTransportKind::Local;
    }
    if route == DoorRoute::Zkapi || cfg.effective_security_profile().enforces_tor_and_cover() {
        return DoorTransportKind::Tor;
    }
    let uses_tor = match route {
        DoorRoute::Near => cfg.firewall_snapshot.near_tor,
        DoorRoute::PrimeInference => cfg.prime_tor,
        DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway => cfg.orbio_tor,
        DoorRoute::Pearl => cfg.pearl_tor,
        DoorRoute::Blackthorn => cfg.blackthorn_tor,
        DoorRoute::Gray => cfg.gray_via_tor,
        DoorRoute::Venice
        | DoorRoute::Surplus
        | DoorRoute::Tempo
        | DoorRoute::BoundlessX402
        | DoorRoute::BoundlessKey
        | DoorRoute::Fluence
        | DoorRoute::OffRouter => cfg.firewall_snapshot.token_tor,
        _ => false,
    };
    if uses_tor { DoorTransportKind::Tor } else { DoorTransportKind::Direct }
}

fn blocked_action_hint_for(code: &str) -> Option<String> {
    let hint = match code {
        "secret_blocked" => "Remove or rotate the detected secret before resending.",
        "app_paused" => "Resume this app in Connected Apps to allow new requests.",
        "connected_apps_paused" => "Resume Connected Apps to allow new requests.",
        "security_profile_blocked" | "private_cloud_off" => {
            "Change the security posture or switch this app to an allowed route."
        }
        "local_only_blocked" => {
            "Switch this app from Local Only to Private Cloud in Connected Apps to allow cloud routing."
        }
        "route_override_forbidden" => {
            "Switch this app to Waterfall/default in Connected Apps to select providers per request."
        }
        "budget_limit_exceeded" | "permission_budget_exhausted" | "task_margin_budget_exhausted" => {
            "Raise the spend cap or wait for the current budget window to reset."
        }
        "spend_ledger_corrupted" | "spend_clock_rollback" | "spend_ledger_persistence_failed" => {
            "Inspect and recover Spend Guardrails in Connected Apps before sending paid requests."
        }
        "neural_pii_unavailable" => {
            "Start or reinstall the local privacy model, or allow standard masking."
        }
        "paranoid_payload_rejected" => {
            "Review and confirm the exact outbound preview before resending."
        }
        "request_too_large" => "Trim the request size below 8 MiB and try again.",
        _ => return None,
    };
    Some(hint.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveParanoidReadiness {
    pub tor_ready: bool,
    pub cover_state: cloak_core::CoverLiveState,
    pub zkapi_ready: bool,
}

impl Default for LiveParanoidReadiness {
    fn default() -> Self { Self { tor_ready: false, cover_state: cloak_core::CoverLiveState::Off, zkapi_ready: false } }
}

struct DoorInner {
    config: CloakConfig, apps: Vec<ConnectedAppRecord>, apps_path: Option<PathBuf>, saved_apps: Vec<ConnectedAppRecord>,
    apps_local_only: bool,
    saved_apps_digest: Option<[u8; 32]>, app_revisions: HashMap<Uuid, watch::Sender<Uuid>>, apps_unavailable: bool,
    spend_ledger: SpendLedger, redaction_maps: SessionLruMap<RedactionMap>, activity: VecDeque<ActivityEntryDto>,
    routing_events: VecDeque<DoorRoutingEvent>,
    models_cache: HashMap<DoorRoute, (Instant, Vec<u8>)>, provider_health: ProviderHealth, boxes: HashMap<Uuid, AgentBox>,
    backup_sessions: SessionLruMap<Option<(Instant, u64)>>,
    next_backup_session: u64,
    memories: SessionLruMap<Arc<tokio::sync::Mutex<Memory>>>, live_paranoid_readiness: LiveParanoidReadiness,
    internal_agent_fingerprints: Vec<[u8; 32]>,
}

impl DoorInner {
    // Suspending cloud access is an overlay. Never write it into an individual app's policy.
    fn request_policy(&self, app: &ConnectedAppRecord) -> ConnectedAppPolicy {
        let mut policy = app.policy.clone();
        policy.local_only |= self.apps_local_only;
        policy
    }

    // Model listings and connection probes can inspect an existing session but
    // must not advance the weighted rotation or keep idle conversations alive.
    fn backup_session(&mut self, key: &SessionKey, completion: bool, now: Instant) -> u64 {
        let active = self.backup_sessions.get(key).copied().flatten()
            .filter(|(last, _)| now.saturating_duration_since(*last) < Duration::from_secs(300));
        let slot = active.map_or(self.next_backup_session, |(_, slot)| slot);
        if completion {
            if active.is_none() {
                self.next_backup_session = slot.wrapping_add(1);
            }
            *self.backup_sessions.touch(key) = Some((now, slot));
        }
        slot
    }

    fn touch_redaction_map(&mut self, key: &SessionKey) -> &mut RedactionMap { self.redaction_maps.touch(key) }
    fn touch_memory(&mut self, key: &SessionKey) -> Arc<tokio::sync::Mutex<Memory>> { Arc::clone(self.memories.touch(key)) }
}

struct AgentBox {
    pass: String,
    fingerprint: [u8; 32],
    route: DoorRoute,
    replies: watch::Sender<Uuid>,
}

mod boundless;
pub use boundless::{
    BoundlessApprovalChoice, BoundlessReview, BoundlessReviewStep, BoundlessTaskSession,
};
#[derive(Clone)]
pub struct DoorState {
    boundless: Option<Arc<boundless::Checkout>>, shutdown: Option<watch::Receiver<()>>,
    changes: tokio::sync::watch::Sender<()>, inner: Arc<Mutex<DoorInner>>, upstream: Arc<dyn UpstreamAdapter>,
    reworder: Arc<OnceLock<Reworder>>, context_backend: Arc<OnceLock<Arc<dyn ContextBackend>>>,
    neural_pii: Arc<OnceLock<Arc<dyn NeuralSpanDetector>>>, decision_engine: Arc<DecisionEngine>, affinity_salt: Uuid,
}

impl DoorState {
    pub fn new(config: CloakConfig, spend_ledger: SpendLedger, upstream: Arc<dyn UpstreamAdapter>) -> Self {
        Self {
            boundless: None, shutdown: None,
            changes: tokio::sync::watch::channel(()).0,
            inner: Arc::new(Mutex::new(DoorInner {
                config, apps: Vec::new(), apps_path: None, saved_apps: Vec::new(), saved_apps_digest: None,
                apps_local_only: false,
                app_revisions: HashMap::new(), apps_unavailable: false, spend_ledger, redaction_maps: SessionLruMap::default(),
                activity: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES),
                routing_events: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES),
                models_cache: HashMap::new(),
                backup_sessions: SessionLruMap::default(), next_backup_session: 0,
                provider_health: ProviderHealth::default(), boxes: HashMap::new(), memories: SessionLruMap::default(),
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
    // Waits for the lock like lock_inner, but reports a poisoned mutex instead of recovering it.
    fn try_lock_inner(&self) -> Result<std::sync::MutexGuard<'_, DoorInner>, DoorFailure> {
        self.inner.lock().map_err(|_| DoorFailure::internal(
            "door_state_poisoned",
            "Cloak Incognito internal state is corrupted; blocking requests until Cloak restarts.",
        ))
    }
    /// Watches `connected-apps.json` on disk so keys registered by `cloak agents wire` work live (CRS-15).
    pub fn with_apps_path(self, path: PathBuf) -> Self {
        let mut g = self.lock_inner();
        g.apps_path = Some(path);
        let _ = g.refresh_apps();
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
    pub fn connected_app_route(&self) -> (DoorRoute, bool) {
        let g = self.lock_inner();
        (g.config.default_route, g.apps_local_only)
    }
    pub fn set_connected_app_route(&self, route: DoorRoute) {
        let mut g = self.lock_inner();
        let suspended = route == DoorRoute::Local;
        if (g.config.default_route, g.apps_local_only) != (route, suspended) {
            g.config.default_route = route;
            g.apps_local_only = suspended;
            g.app_revisions.clear();
            g.models_cache.clear();
            g.backup_sessions = SessionLruMap::default();
            g.next_backup_session = 0;
        }
    }
    pub fn cloud_backup_plan(&self) -> (bool, CloudBackupPlan) {
        let g = self.lock_inner();
        (g.config.smart_auto_failover, g.config.cloud_backups())
    }
    pub fn set_cloud_backup_plan(&self, expected: &(bool, CloudBackupPlan), next: (bool, CloudBackupPlan)) -> bool {
        let mut g = self.lock_inner();
        let c = &mut g.config;
        if !next.1.is_valid() || c.offline_session_enforced || c.paranoid_mode_enabled
            || c.effective_security_profile() != cloak_core::SecurityProfile::PrivateCloud
            || (c.smart_auto_failover, c.cloud_backups()) != *expected
        {
            return false;
        }
        c.smart_auto_failover = next.0;
        c.cloud_backup_plan = Some(next.1);
        g.backup_sessions = SessionLruMap::default();
        g.next_backup_session = 0;
        true
    }
    pub fn update_config(&self, f: impl FnOnce(&mut CloakConfig)) -> CloakConfig {
        let mut g = self.lock_inner();
        let policy = |c: &CloakConfig| (c.effective_security_profile(), c.offline_session_enforced, c.firewall_snapshot.token_tor);
        let (paused, before) = (g.config.door_paused, policy(&g.config));
        f(&mut g.config);
        let changed = before != policy(&g.config);
        // A quick switch back must not revive replies already admitted under the old policy.
        if changed {
            for guest in g.boxes.values().filter(|guest| guest.route.is_cloud()) {
                guest.replies.send_replace(Uuid::new_v4());
            }
        }
        if changed || paused != g.config.door_paused {
            g.app_revisions.clear();
        }
        g.models_cache.clear();
        g.config.clone()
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
    pub fn insert_app_record(&self, record: ConnectedAppRecord) {
        let mut g = self.lock_inner();
        if !g.apps.iter().chain(&g.saved_apps).any(|a| a.id == record.id || a.key_sha256_hex.eq_ignore_ascii_case(&record.key_sha256_hex)) {
            g.apps.push(record);
        }
    }
    pub fn app_records(&self) -> Vec<ConnectedAppRecord> {
        let mut g = self.lock_inner();
        let _ = g.refresh_apps();
        g.apps.clone()
    }
    pub fn watch_activity(&self) -> tokio::sync::watch::Receiver<()> { self.changes.subscribe() }
    pub fn list_apps(&self) -> Vec<ConnectedAppDto> { self.app_records().iter().map(ConnectedAppRecord::to_dto).collect() }
    pub fn set_app_policy(&self, app_id: Uuid, policy: ConnectedAppPolicy) {
        let mut g = self.lock_inner();
        if let Some(app) = g.apps.iter_mut().find(|a| a.id == app_id)
            && app.policy != policy {
            app.policy = policy;
            g.invalidate_app(app_id);
        }
    }
    pub fn forget_app_context(&self, app_id: Uuid) {
        self.lock_inner().invalidate_app(app_id);
    }
    pub fn remove_app(&self, app_id: Uuid) -> bool {
        let mut g = self.lock_inner();
        let before = g.apps.len();
        g.apps.retain(|a| a.id != app_id);
        g.invalidate_app(app_id);
        g.apps.len() != before
    }
    /// Read counters for the UI without loading credentials, policies or the activity log.
    pub fn request_counts(&self) -> (HashMap<Uuid, u64>, u64) {
        let g = self.lock_inner();
        let counts = g.apps.iter().filter(|a| a.requests > 0).map(|a| (a.id, a.requests)).collect();
        (counts, g.activity.len() as u64)
    }
    pub fn list_recent_activity(&self) -> Vec<ActivityEntryDto> { self.lock_inner().activity.iter().cloned().collect() }
    pub fn list_routing_events(&self) -> Vec<DoorRoutingEvent> {
        self.lock_inner().routing_events.iter().cloned().collect()
    }
    /// Passive, zero-network snapshot of active provider and per-model cooldown timers.
    pub fn provider_cooldowns(&self) -> Vec<ProviderCooldownSnapshot> {
        self.lock_inner().provider_health.cooldown_snapshots(Instant::now())
    }
    fn record_activity_with_routing(&self, entry: ActivityEntryDto, routing: DoorRoutingEvent) {
        let mut g = self.lock_inner();
        g.activity.push_front(entry);
        while g.activity.len() > MAX_ACTIVITY_ENTRIES { g.activity.pop_back(); }
        g.routing_events.push_front(routing);
        while g.routing_events.len() > MAX_ACTIVITY_ENTRIES { g.routing_events.pop_back(); }
        drop(g);
        self.changes.send_replace(());
    }
    pub fn smart_private_plan(&self, preset: SmartPrivatePreset, ready: impl Fn(DoorRoute) -> bool) -> Vec<DoorRoute> {
        let g = self.lock_inner();
        g.provider_health.plan(preset, g.config.effective_security_profile(), ready, Instant::now())
    }
    fn record_outcome(&self, route: DoorRoute, model: Option<&str>, failure: Option<&str>, accepted_paid_work: bool) {
        self.lock_inner().provider_health.record_for_model(route, model, failure, accepted_paid_work, Instant::now());
    }
    fn app_policy(&self, app_id: Uuid) -> Option<ConnectedAppPolicy> {
        let g = self.lock_inner();
        g.apps.iter().find(|a| a.id == app_id).map(|a| g.request_policy(a))
    }
    pub(crate) fn app_local_only(&self, app_id: Uuid) -> bool { self.app_policy(app_id).is_some_and(|p| p.local_only) }
    pub(crate) fn check_registration(&self, id: Uuid, revision: Uuid) -> Result<(), DoorFailure> {
        self.try_lock_inner()?.current_app(id, Some(revision))
    }
    pub fn invalidate_models_cache(&self, route: Option<DoorRoute>) {
        let mut g = self.lock_inner();
        match route { Some(r) => { g.models_cache.remove(&r); } None => g.models_cache.clear() }
    }
    fn cached_models(&self, route: DoorRoute) -> Option<Vec<u8>> {
        self.lock_inner().models_cache.get(&route)
            .filter(|(at, _)| at.elapsed() < MODELS_CACHE_TTL)
            .map(|(_, l)| l.clone())
    }
    async fn models(&self, route: DoorRoute) -> Result<Vec<u8>, DoorFailure> {
        if let Some(list) = self.cached_models(route) {
            return Ok(list);
        }
        let fresh = self.upstream.list_models(route).await?;
        if route.is_cloud() { self.lock_inner().models_cache.insert(route, (Instant::now(), fresh.clone())); }
        Ok(fresh)
    }
    async fn load_candidate_models(
        &self, app: &AdmittedApp, route: DoorRoute, has_fallback: bool,
    ) -> Result<Option<(Vec<u8>, Vec<String>)>, Result<DoorFailure, String>> {
        app.check(self).map_err(Ok)?;
        if !app.agent && route.is_cloud() && self.app_local_only(app.id) { return Ok(None); }
        let (profile, offline) = {
            let g = self.try_lock_inner().map_err(Ok)?;
            (g.config.effective_security_profile(), g.config.offline_session_enforced)
        };
        if route.is_cloud() && offline {
            return Err(Err("Cloud routes are disabled while Offline Session is enabled.".into()));
        }
        if let Some(refusal) = profile.route_refusal(route) { return Err(Err(refusal)); }
        let models = self.models(route).await;
        app.check(self).map_err(Ok)?;
        let loaded = match models {
            Ok(list) => ordered_ids(&list).map(|o| (list, o)).ok_or_else(DoorFailure::invalid_upstream),
            Err(e) => Err(e),
        };
        match loaded {
            Ok((_, ordered)) if ordered.is_empty() && has_fallback => Err(Ok(DoorFailure::unavailable(
                unavailable_code(route), format!("{} lists no models right now.", route.provider_name()),
            ))),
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
            .unwrap_or_else(|| DoorFailure::unavailable("route_unavailable", "No configured route is available for this app.")))
    }
}

struct RouteResolveArgs<'a> {
    app: &'a AdmittedApp,
    cfg: &'a CloakConfig,
    requested_model: &'a str,
    req: &'a ExecutionRequirements,
    anthropic: bool,
    strict_exact_model: bool,
}

impl DoorState {
    async fn resolve_route_and_model(
        &self, args: RouteResolveArgs<'_>, skipped: &mut Vec<SkippedRouteAttempt>,
    ) -> Result<(DoorRoute, Vec<u8>, String), DoorFailure> {
        let RouteResolveArgs { app, cfg, requested_model, req, anthropic, strict_exact_model } = args;
        let now_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (mut first_refusal, mut first_failure, mut first_incompat, mut first_busy) = (None, None, None, None);
        for (idx, &route) in app.candidates.iter().enumerate() {
            let has_fb = idx + 1 < app.candidates.len();
            let (pref, forced) = (preferred_model(cfg, route), app.model_override.as_deref());
            let mut resolved = None;
            for attempt in 0..2 {
                let (list, ordered) = match self.load_candidate_models(app, route, has_fb).await {
                    Ok(Some(pair)) => pair,
                    Ok(None) => {
                        skipped.push(SkippedRouteAttempt {
                            route,
                            provider_name: route.provider_name().into(),
                            reason: "App is restricted to Local Only.".into(),
                            error_code: Some("local_only".into()),
                        });
                        break;
                    }
                    Err(Ok(e)) => {
                        skipped.push(SkippedRouteAttempt {
                            route,
                            provider_name: route.provider_name().into(),
                            reason: e.message.clone(),
                            error_code: Some(e.code.into()),
                        });
                        first_failure.get_or_insert(e);
                        break;
                    }
                    Err(Err(r)) => {
                        skipped.push(SkippedRouteAttempt {
                            route,
                            provider_name: route.provider_name().into(),
                            reason: r.clone(),
                            error_code: Some("security_profile_blocked".into()),
                        });
                        first_refusal.get_or_insert(r);
                        break;
                    }
                };
                match effective_model(route, &ordered, forced, requested_model, pref, anthropic, strict_exact_model) {
                    Ok(m) => { resolved = Some((list, m)); break; }
                    Err(e) if attempt == 0 && route == DoorRoute::Pearl && e.status == StatusCode::NOT_FOUND => {
                        // Watchdog Caveat #1 & SM-04: refresh Pearl GET /models once on miss, never fall back to ordered.first().
                        self.invalidate_models_cache(Some(DoorRoute::Pearl));
                    }
                    Err(e) => {
                        skipped.push(SkippedRouteAttempt {
                            route,
                            provider_name: route.provider_name().into(),
                            reason: e.message.clone(),
                            error_code: Some(e.code.into()),
                        });
                        first_failure.get_or_insert(e);
                        break;
                    }
                }
            }
            let Some((list, model)) = resolved else { continue };
            if req.has_strict_feature_requirements() && let Ok(root) = serde_json::from_slice::<Value>(&list) {
                let evs = parse_target_evidence_from_models_list(route.provider_name(), route.as_str(), &root, now_unix, 60);
                if let Some(ev) = evs.into_iter().find(|t| t.exact_model_id == model && t.source >= EvidenceSource::ProviderDeclared) {
                    let mut strict_req = req.clone();
                    strict_req.strict_capability_matching = true;
                    strict_req.minimum_evidence = Some(EvidenceSource::ProviderDeclared);
                    if ev.serving_context_limit.is_none() { strict_req.requested_context_budget = None; }
                    let decision = evaluate_target_candidates(&[ev], &strict_req, now_unix);
                    if decision.selected.is_none() {
                        let reason = decision.rejected.first().map(|r| r.reason.as_str())
                            .unwrap_or("Selected target does not satisfy request capabilities.");
                        skipped.push(SkippedRouteAttempt {
                            route,
                            provider_name: route.provider_name().into(),
                            reason: reason.to_string(),
                            error_code: Some("unsupported_capability".into()),
                        });
                        first_incompat.get_or_insert_with(|| DoorFailure::unprocessable(
                            "unsupported_capability",
                            format!("{} ({model}) cannot satisfy this request: {reason}", route.provider_name()),
                        ));
                        continue;
                    }
                }
            }
            if has_fb && self.lock_inner().provider_health.is_model_busy(route, &model, Instant::now()) {
                skipped.push(SkippedRouteAttempt {
                    route,
                    provider_name: route.provider_name().into(),
                    reason: format!("{model} is temporarily busy in cooldown."),
                    error_code: Some("model_busy".into()),
                });
                first_busy.get_or_insert((route, list, model));
                continue;
            }
            return Ok((route, list, model));
        }
        if let Some((route, list, model)) = first_busy {
            skipped.retain(|s| s.route != route);
            return Ok((route, list, model));
        }
        Err(first_incompat
            .or(first_failure)
            .or_else(|| first_refusal.map(DoorFailure::security_profile_blocked))
            .unwrap_or_else(|| {
                DoorFailure::unavailable("route_unavailable", "No configured route is available for this app.")
            }))
    }
}

impl DoorState {
    fn refusal_before_send(&self, app_id: Uuid, route: DoorRoute) -> Option<DoorFailure> {
        let g = self.lock_inner();
        let policy = g.apps.iter().find(|a| a.id == app_id).map(|a| g.request_policy(a));
        if g.config.door_paused {
            Some(DoorFailure::unavailable(
                "connected_apps_paused", "Connected apps are paused in Cloak. Resume connected apps to send new requests.",
            ))
        } else if policy.as_ref().is_some_and(|p| p.is_paused) {
            Some(DoorFailure::unavailable("app_paused", "This app is paused in Cloak. Resume it in Connected Apps to send new requests."))
        } else if route.is_cloud() && policy.is_some_and(|p| p.local_only) {
            Some(cloud_switched_off())
        } else { None }
    }
    fn has_reworder(&self) -> bool { self.reworder.get().is_some() }
    async fn reworded(&self, app: &AdmittedApp, session_key: &SessionKey, asked: &Asked) -> Result<(String, Vec<Value>), DoorFailure> {
        let Some(reword) = self.reworder.get() else { return Err(RewriteStop::Stopped.into()); };
        let mem = {
            let mut g = self.try_lock_inner()?;
            app.check_locked(&mut g)?;
            let id = session_key.0;
            if g.apps.iter().any(|a| a.id == id) || g.boxes.contains_key(&id) {
                g.touch_memory(session_key)
            } else { Arc::default() }
        };
        let mut memory = mem.lock().await;
        app.check(self)?;
        memory.rewrite(asked, reword).await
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
    use DoorRoute as R;
    match route {
        R::Local => "local_unavailable", R::Near => "near_unavailable", R::Venice => "venice_unavailable",
        R::Tempo => "tempo_unavailable", R::Surplus => "surplus_unavailable",
        R::BoundlessX402 => "boundless_x402_unavailable", R::BoundlessKey => "boundless_key_unavailable",
        R::Zkapi => "zkapi_unavailable", R::PrimeInference => "prime_unavailable",
        R::OpenRouter => "openrouter_unavailable", R::Engy => "engy_unavailable", R::DeepInfra => "deepinfra_unavailable",
        R::AkashMl => "akashml_unavailable", R::Malibu => "malibu_unavailable", R::Gray => "gray_unavailable",
        R::Antseed => "antseed_unavailable", R::Chutes => "chutes_unavailable",
        R::OrbioIncognito => "orbio_incognito_unavailable", R::OrbioGateway => "orbio_gateway_unavailable",
        R::OpenGradientPrivate => "opengradient_private_unavailable",
        R::OpenGradientVerified => "opengradient_verified_unavailable", R::Phala => "phala_unavailable",
        R::Pearl => "pearl_unavailable", R::Blackthorn => "blackthorn_unavailable",
        R::Dolphin => "dolphin_unavailable", R::Fireworks => "fireworks_unavailable",
        R::Fluence => "fluence_unavailable", R::Lutheos => "lutheos_unavailable",
        R::Morph => "morph_unavailable", R::OffRouter => "offrouter_unavailable",
    }
}

fn ordered_ids(list: &[u8]) -> Option<Vec<String>> {
    Some(serde_json::from_slice::<Value>(list).ok()?.get("data")?.as_array()?
        .iter().filter_map(|m| m.get("id")?.as_str().map(str::to_string)).collect())
}

fn every_route_refused(cfg: &CloakConfig, candidates: &[DoorRoute]) -> Option<String> {
    let profile = cfg.effective_security_profile();
    candidates.iter().map(|&r| {
        if r.is_cloud() && cfg.offline_session_enforced {
            Some("Cloud routes are disabled while Offline Session is enabled.".into())
        } else {
            profile.route_refusal(r)
        }
    }).collect::<Option<Vec<_>>>().and_then(|v| v.into_iter().next())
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
        if forced.is_some_and(|pin| pin != asked) {
            return Err(DoorFailure::forbidden(
                "model_override_forbidden", "This app has a different model pinned. Omit model to use that choice.",
            ));
        }
        if listed(&asked) { return Ok(asked.into()); }
        return Err(match route {
            DoorRoute::Local => DoorFailure::not_found(
                "local_model_not_found",
                format!("Selected local model '{asked}' is unavailable. Choose an installed model in Local Models."),
            ),
            _ => DoorFailure::not_found(
                "model_not_found", format!("{} does not list model '{asked}'.", route.provider_name()),
            ),
        });
    }
    let is_economy_alias = cloak_core::is_economy_auto_model(asked);
    let is_virtual_alias = is_economy_alias || matches!(asked, "cloak-local" | "cloak-auto");
    let pick = preferred.filter(listed).or_else(|| ordered.first().map(String::as_str)).map(str::to_string);
    // SM-03 & Watchdog Caveat #1: Never silently substitute a missing concrete model on Pearl;
    // only allow explicit `cloak-auto-economy` virtual escalation when Pearl is the chosen tier.
    if route == DoorRoute::Pearl {
        if let Some(f) = forced {
            return listed(&f).then(|| f.into()).ok_or_else(|| DoorFailure::not_found(
                "pearl_model_not_found",
                format!("Pinned Pearl model '{f}' is not in the live catalog. Refresh models and reselect explicitly."),
            ));
        }
        if listed(&asked) { return Ok(asked.into()); }
        if is_economy_alias && let Some(p) = pick { return Ok(p); }
        return Err(DoorFailure::not_found(
            "pearl_model_not_found",
            format!("Pearl does not list model '{asked}'. Refresh GET /models and select an available model explicitly."),
        ));
    }
    if let Some(f) = forced {
        return listed(&f).then(|| f.into()).ok_or_else(|| {
            DoorFailure::not_found(
                "model_not_found",
                format!(
                    "Pinned model '{f}' is not offered by {}.",
                    route.provider_name()
                ),
            )
        });
    }
    if listed(&asked) { return Ok(asked.into()); }
    if matches!(
        route,
        DoorRoute::Tempo
            | DoorRoute::Zkapi
            | DoorRoute::Fluence
            | DoorRoute::OffRouter
            | DoorRoute::Venice
            | DoorRoute::Surplus
            | DoorRoute::Gray
            | DoorRoute::Malibu
            | DoorRoute::OrbioGateway
    ) {
        return if anthropic || is_virtual_alias || matches!(asked, "cloak" | "cloak/cloak") {
            pick.ok_or_else(|| DoorFailure::not_found("model_not_found", "The provider lists no models right now."))
        } else {
            Err(DoorFailure::not_found("model_not_found", format!("The provider has no model {asked}.")))
        };
    }
    pick.ok_or_else(|| {
        let msg = match route {
            DoorRoute::Local => "No local model is ready on this PC. Download one in Local Models.".into(),
            DoorRoute::Venice => "Venice lists no private models right now.".into(),
            _ => format!("{} lists no models right now.", route.provider_name()),
        };
        DoorFailure::unavailable(unavailable_code(route), msg)
    })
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

pub struct DoorServer { port: u16, shutdown_tx: Option<watch::Sender<()>>, join_handle: tokio::task::JoinHandle<()> }

// A bind owns the only sender. Dropping it also wakes requests that start polling after shutdown.
async fn wait_for_shutdown(signal: Option<watch::Receiver<()>>) {
    match signal {
        Some(mut rx) => { let _ = rx.changed().await; }
        None => std::future::pending().await,
    }
}

impl DoorServer {
    pub async fn bind(state: DoorState, port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
        let bound_port = listener.local_addr()?.port();
        let (tx, rx) = watch::channel(());
        let router = build_router(DoorState { shutdown: Some(rx.clone()), ..state });
        let join_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).with_graceful_shutdown(wait_for_shutdown(Some(rx))).await;
        });
        Ok(Self { port: bound_port, shutdown_tx: Some(tx), join_handle })
    }
    pub fn port(&self) -> u16 { self.port }
    pub fn base_url(&self) -> String { format!("http://127.0.0.1:{}", self.port) }
    pub fn openai_base_url(&self) -> String { format!("http://127.0.0.1:{}/v1", self.port) }
    pub fn abort_handle(&self) -> tokio::task::AbortHandle { self.join_handle.abort_handle() }
    pub async fn shutdown(mut self) { drop(self.shutdown_tx.take()); let _ = self.join_handle.await; }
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
            AgentBox { fingerprint: hash_api_key(&pass), pass, route, replies: watch::channel(Uuid::new_v4()).0 }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WireFormat { ChatCompletions, Completions, Anthropic, Responses }

impl WireFormat {
    fn is_anthropic(self) -> bool { self == Self::Anthropic }
    fn endpoint(self) -> &'static str {
        match self {
            Self::ChatCompletions => "/v1/chat/completions", Self::Completions => "/v1/completions",
            Self::Anthropic => "/v1/messages", Self::Responses => "/v1/responses",
        }
    }
}

// Codex retries HTTP 412 up to five times, even when the provider has already processed the request.
// Only translate our own policy errors. Other APIs and provider status codes pass through unchanged.
fn completion_status(endpoint: &str, err: &DoorFailure) -> StatusCode {
    if endpoint == WireFormat::Responses.endpoint()
        && matches!(err.code, "tool_reply_blocked" | "tool_results_local" | "app_changed")
    {
        StatusCode::BAD_REQUEST
    } else { err.status }
}

#[derive(Clone)]
pub struct GuestLine { connections: mpsc::UnboundedSender<DuplexStream>, runtime: tokio::runtime::Handle, open: Arc<AtomicUsize> }

impl GuestLine {
    const MAX_CONNECTIONS: usize = 64;
    pub fn serve(&self, mut reader: impl Read + Send + 'static, mut writer: impl Write + Send + 'static, hang_up: impl FnOnce() + Send + 'static) {
        let (door_end, guest_end) = tokio::io::duplex(64 * 1024);
        if self.open.fetch_add(1, Ordering::SeqCst) >= Self::MAX_CONNECTIONS || self.connections.send(door_end).is_err() {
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
            .route("/v1/context/profile", get(|State(s): State<DoorState>, h: HeaderMap| async move {
                run_context_get(&s, &h, ContextPermissionScope::ReadAiProfile, "GET /v1/context/profile", |b, c| {
                    json!({"entries": b.read_profile((!c.is_empty()).then_some(c.as_slice()))})
                }).await
            }))
            .route("/v1/context/memory", get(|State(s): State<DoorState>, h: HeaderMap| async move {
                run_context_get(&s, &h, ContextPermissionScope::ReadMemory, "GET /v1/context/memory", |b, _| {
                    serde_json::to_value(b.read_memory()).unwrap_or_else(|_| json!({}))
                }).await
            }))
            .route("/v1/context/projects", get(|State(s): State<DoorState>, h: HeaderMap| async move {
                run_context_get(&s, &h, ContextPermissionScope::ReadProjects, "GET /v1/context/projects", |b, _| {
                    json!({"projects": b.read_projects()})
                }).await
            }))
            .route("/v1/context/search", post(handle_context_search))
            .route("/v1/context/drafts", post(handle_context_drafts))
            .route("/v1/context/financial", any(|State(s): State<DoorState>, h: HeaderMap| async move {
                handle_context_blocked(&s, &h, ContextPermissionScope::ReadFinancialInfo,
                    "Reading financial or wallet info via Local Context API is permanently blocked.").await
            }))
            .route("/v1/context/publish", any(|State(s): State<DoorState>, h: HeaderMap| async move {
                handle_context_blocked(&s, &h, ContextPermissionScope::ExternalPublication,
                    "External publication via Local Context API is permanently blocked.").await
            }))
            .route("/v1/context/posture", any(|State(s): State<DoorState>, h: HeaderMap| async move {
                handle_context_blocked(&s, &h, ContextPermissionScope::ModifySecurityPosture,
                    "Modifying security posture or policy via Local Context API is permanently blocked.").await
            }))
            .route("/v1/context/mcp", post(handle_context_mcp))
            .route("/v1/cloak/private-pay/capabilities", get(handle_private_pay_capabilities))
            .route("/v1/cloak/private-pay/propose", post(handle_private_pay_propose))
            .route("/v1/cloak/paranoid/status", get(handle_paranoid_status)),
        Side::Guest => routes,
    };
    routes.fallback(handle_not_found).with_state(state)
}

pub async fn verify_door_connection(port: u16, api_key: Option<&str>) -> DoorConnectionCheck {
    let Ok(client) = crate::local_server::pooled_loopback_probe_client() else {
        return DoorConnectionCheck {
            ok: false,
            status_code: 0,
            latency_ms: 0,
            model_count: 0,
            summary: "Could not build loopback HTTP client.".into(),
        };
    };
    let (with_key, req) = match api_key {
        Some(k) if !k.is_empty() => (
            true,
            client
                .get(format!("http://127.0.0.1:{port}/v1/models"))
                .header("Authorization", format!("Bearer {k}"))
                .header("X-Cloak-Health-Check", "1"),
        ),
        _ => (false, client.get(format!("http://127.0.0.1:{port}/healthz"))),
    };
    let req = req.timeout(Duration::from_secs(5));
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
    guest_replies: Option<watch::Receiver<Uuid>>,
    id: Uuid, revision: Option<Uuid>, name: String, agent: bool, primary: DoorRoute, candidates: Vec<DoorRoute>,
    model_override: Option<String>, local_only: bool, pinned_route: Option<DoorRoute>, project_id: Option<Uuid>,
    app_daily_limit: Option<u64>, app_monthly_limit: Option<u64>, app_per_call_limit: Option<u64>,
    text_replies_only: bool, local_tool_results: bool,
    lean_local_mode: bool, thinking_budget_tokens: Option<u32>, repetition_guard_enabled: bool,
}

impl AdmittedApp {
    fn agent(id: Uuid, name: &str, route: DoorRoute) -> Self {
        Self {
            guest_replies: None, id, revision: None, name: name.into(), agent: true, primary: route, candidates: vec![route],
            model_override: None, local_only: route == DoorRoute::Local, pinned_route: Some(route),
            project_id: None, app_daily_limit: None, app_monthly_limit: None,
            app_per_call_limit: None, lean_local_mode: false, thinking_budget_tokens: None,
            repetition_guard_enabled: true, text_replies_only: false, local_tool_results: false,
        }
    }
    fn app_id(&self) -> Option<Uuid> { (!self.agent).then_some(self.id) }
    fn check(&self, state: &DoorState) -> Result<(), DoorFailure> {
        let mut inner = state.try_lock_inner()?;
        self.check_locked(&mut inner)
    }
    fn check_locked(&self, inner: &mut DoorInner) -> Result<(), DoorFailure> {
        if !self.agent { return inner.current_app(self.id, self.revision); }
        if self.guest_replies.as_ref().is_some_and(|rx| rx.has_changed().unwrap_or(true)) {
            return Err(DoorFailure::security_profile_blocked("The guest session or its privacy settings changed."));
        }
        Ok(())
    }
    fn observe(&self, state: &DoorState) -> Result<Option<watch::Receiver<Uuid>>, DoorFailure> {
        if self.agent { return self.check(state).map(|()| None); }
        let mut g = state.try_lock_inner()?;
        self.check_locked(&mut g)?;
        Ok(g.app_revisions.get(&self.id).map(watch::Sender::subscribe))
    }
    async fn dispatch<T>(&self, state: &DoorState, route: DoorRoute, request: impl Future<Output = T>) -> T {
        if self.revision.is_some() && matches!(route, DoorRoute::Tempo | DoorRoute::Surplus | DoorRoute::Venice) {
            CONTEXT_CALL.scope((state.clone(), self.id, self.revision), request).await
        } else {
            request.await
        }
    }
}

fn admit_request(state: &DoorState, headers: &HeaderMap, side: Side) -> Result<AdmittedApp, DoorFailure> {
    admit_request_scoped(state, headers, side, true, None)
}

fn admit_request_with_usage(state: &DoorState, headers: &HeaderMap, side: Side, count_usage: bool) -> Result<AdmittedApp, DoorFailure> {
    admit_request_scoped(state, headers, side, count_usage, None)
}

fn admit_request_scoped(
    state: &DoorState, headers: &HeaderMap, side: Side, count_usage: bool, completion: Option<WireFormat>,
) -> Result<AdmittedApp, DoorFailure> {
    check_browser_origin(headers)?;
    let presented = extract_bearer_or_api_key(headers)?;
    if side == Side::Host && presented.starts_with(cloak_core::HERMES_REMOTE_MCP_TOKEN_PREFIX) {
        return Err(DoorFailure::forbidden(
            "remote_mcp_scope_violation",
            "Remote MCP Bridge tokens are restricted to /v1/context/mcp and cannot call LLM or billing endpoints.",
        ));
    }
    let mut g = state.try_lock_inner()?;
    if side == Side::Host && presented.starts_with("cloak-agent-") {
        let fp = hash_api_key(&presented);
        let ok_fp = g.internal_agent_fingerprints.iter().any(|expected| constant_time_eq(expected, &fp));
        let wants = header_str(headers, "x-cloak-agent-policy").is_some_and(|v| v.eq_ignore_ascii_case("project_agent"));
        return (ok_fp && completion == Some(WireFormat::Responses) && wants)
            .then(|| AdmittedApp::agent(Uuid::nil(), "Cloak Agent", DoorRoute::Local))
            .ok_or_else(DoorFailure::unauthorized);
    }
    if side == Side::Guest {
        let fp = hash_api_key(&presented);
        let found = g.boxes.iter().fold(None, |acc, (&conv, b)| {
            if constant_time_eq(&b.fingerprint, &fp) { Some((conv, b)) } else { acc }
        });
        let (id, guest) = found.ok_or_else(DoorFailure::unauthorized)?;
        let mut app = AdmittedApp::agent(id, "Cloak agent", guest.route);
        app.guest_replies = Some(guest.replies.subscribe());
        return Ok(app);
    }
    if g.config.door_paused { return Err(DoorFailure::connected_apps_paused()); }
    let _ = g.refresh_apps();
    let idx = g.apps.iter().enumerate().fold(None, |acc, (i, a)| if a.matches_key(&presented) { Some(i) } else { acc })
        .ok_or_else(DoorFailure::unauthorized)?;
    admit_app_by_index(state, g, idx, headers, count_usage, completion)
}

fn admit_app_by_id(
    state: &DoorState,
    app_id: Uuid,
    headers: &HeaderMap,
    count_usage: bool,
    completion: Option<WireFormat>,
) -> Result<AdmittedApp, DoorFailure> {
    let context_rev = CONTEXT_CALL
        .try_with(|(s, cid, rev)| (Arc::ptr_eq(&state.inner, &s.inner) && *cid == app_id).then_some(*rev))
        .ok()
        .flatten()
        .flatten();
    let mut g = state.try_lock_inner()?;
    if g.config.door_paused { return Err(DoorFailure::connected_apps_paused()); }
    let _ = g.refresh_apps();
    if let Some(rev) = context_rev {
        g.current_app(app_id, Some(rev))?;
    }
    let idx = g.apps.iter().position(|a| a.id == app_id).ok_or_else(DoorFailure::unauthorized)?;
    admit_app_by_index(state, g, idx, headers, count_usage, completion)
}

fn admit_app_by_index(
    state: &DoorState,
    mut g: std::sync::MutexGuard<'_, DoorInner>,
    idx: usize,
    headers: &HeaderMap,
    count_usage: bool,
    completion: Option<WireFormat>,
) -> Result<AdmittedApp, DoorFailure> {
    g.check_available(g.apps[idx].id)?;
    if g.apps[idx].policy.is_paused {
        let app = &g.apps[idx];
        let err = DoorFailure::app_paused(&app.name);
        let (app_id, app_name, route) = (Some(app.id), app.name.clone(), app.policy.route.unwrap_or(g.config.default_route));
        drop(g);
        let mut trace = ReqTrace::raw(state, app_id, app_name, route, "Local API", Instant::now());
        trace.duration_zero = true;
        trace.log_stage("blocked", &err, Vec::new(), "This app is paused.".into(), None);
        return Err(err);
    }
    let app = &mut g.apps[idx];
    if count_usage {
        app.requests = app.requests.saturating_add(1);
        app.last_used = Some(Utc::now());
    }
    let (id, name) = (app.id, app.name.clone());
    let policy = g.request_policy(&g.apps[idx]);
    let eff = g.config.effective_door_model(policy.project_id);
    let model_override = [policy.model_override.as_deref(), Some(eff.as_str())]
        .into_iter().flatten().map(str::trim).find(|m| !m.is_empty()).map(str::to_string);
    let now = Instant::now();
    let slot = if g.config.smart_auto_failover && policy.route.is_none() && !policy.local_only && model_override.is_none() {
        g.backup_session(&(id, extract_session_id(headers)), completion.is_some(), now)
    } else {
        0
    };
    let (primary, candidates) = g.provider_health.connected_app_candidates(&g.config, &policy, model_override.is_some(), slot, now);
    let admitted = AdmittedApp {
        guest_replies: None, id, revision: Some(g.revision(id)), name, agent: false, primary, candidates, model_override,
        local_only: policy.local_only, pinned_route: policy.route,
        text_replies_only: policy.text_replies_only, local_tool_results: policy.local_tool_results,
        project_id: policy.project_id, app_daily_limit: policy.daily_limit_micro_usd,
        app_monthly_limit: policy.monthly_limit_micro_usd, app_per_call_limit: policy.per_request_limit_micro_usd,
        lean_local_mode: policy.lean_local_mode, thinking_budget_tokens: policy.thinking_budget_tokens,
        repetition_guard_enabled: policy.repetition_guard_enabled,
    };
    drop(g);
    if count_usage { state.changes.send_replace(()); }
    Ok(admitted)
}

fn apply_explicit_route_header(
    cfg: &CloakConfig,
    admitted: &mut AdmittedApp,
    target_route: DoorRoute,
    trace: Option<&mut ReqTrace>,
) -> Result<(), DoorFailure> {
    if target_route.is_cloud() {
        if admitted.local_only {
            return Err(DoorFailure::forbidden(
                "local_only_blocked",
                "This app is restricted to Local Only ($0) and cannot route to cloud providers via X-Cloak-Route.",
            ));
        }
        if let Some(pinned) = admitted.pinned_route
            && pinned != target_route
        {
            return Err(DoorFailure::forbidden(
                "route_override_forbidden",
                format!(
                    "This app is pinned to {}. Switch it to Waterfall/default in Connected Apps to select providers per request.",
                    pinned.provider_name(),
                ),
            ));
        }
        if cfg.offline_session_enforced {
            return Err(DoorFailure::security_profile_blocked(
                "Cloud routes are disabled while Offline Session is enabled.",
            ));
        }
        if let Some(refusal) = cfg.effective_security_profile().route_refusal(target_route) {
            return Err(DoorFailure::security_profile_blocked(refusal));
        }
        if target_route != admitted.primary {
            admitted.model_override = None;
        }
        admitted.primary = target_route;
        admitted.candidates = vec![target_route];
    } else {
        if admitted.agent && admitted.primary != DoorRoute::Local {
            return Err(DoorFailure::forbidden(
                "route_override_forbidden",
                "Guest pass route is pinned and cannot be overridden via X-Cloak-Route.",
            ));
        }
        if admitted.primary.is_cloud() {
            admitted.model_override = None;
        }
        admitted.primary = DoorRoute::Local;
        admitted.candidates = vec![DoorRoute::Local];
    }
    if let Some(tr) = trace {
        tr.requested_route = target_route;
        tr.route = target_route;
    }
    Ok(())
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

fn respond(res: Result<Response, DoorFailure>, anthropic: bool) -> Response {
    res.unwrap_or_else(|e| e.into_http_response(anthropic))
}

async fn handle_healthz(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    respond((|| {
        check_browser_origin(&headers)?;
        let c = state.config();
        Ok(ok_response("application/json", serde_json::to_vec(&json!({
            "ok": true, "service": "cloak-door", "paused": c.door_paused,
            "securityProfile": c.effective_security_profile(), "defaultRoute": c.default_route,
        })).unwrap_or_default()))
    })(), false)
}

async fn handle_models(state: DoorState, headers: HeaderMap, side: Side) -> Response {
    respond(async {
        let is_health_check = side == Side::Host && header_str(&headers, "x-cloak-health-check") == Some("1");
        let mut admitted = admit_request_with_usage(&state, &headers, side, !is_health_check)?;
        let route_header = parse_route_header(&headers)?;
        let boundless_base = admitted.primary == DoorRoute::BoundlessX402;
        if (boundless_base || requests_boundless_base(&headers)) && (
            !boundless_base
            || !matches!(route_header, RouteHeader::None | RouteHeader::Route(DoorRoute::BoundlessX402))
            || headers.get_all("x-cloak-boundless-network").iter().any(|v| v != "eip155:8453")
        ) {
            if matches!(route_header, RouteHeader::Route(r) if r.is_cloud()) && admitted.local_only {
                return Err(DoorFailure::forbidden(
                    "local_only_blocked",
                    "This app is restricted to Local Only ($0) and cannot route to cloud providers via X-Cloak-Route.",
                ));
            }
            return Err(DoorFailure::boundless_unavailable());
        }
        let cfg = state.config();
        if let RouteHeader::Route(target_route) = route_header {
            apply_explicit_route_header(&cfg, &mut admitted, target_route, None)?;
        }
        if let Some(r) = every_route_refused(&cfg, &admitted.candidates) {
            return Err(DoorFailure::security_profile_blocked(r));
        }
        Ok(ok_response("application/json", state.resolve_route_and_models(&admitted).await?.list))
    }.await, false)
}

async fn handle_count_tokens(state: DoorState, headers: HeaderMap, body: Body, side: Side) -> Response {
    respond(async {
        let admitted = admit_request(&state, &headers, side)?;
        if let Some(r) = every_route_refused(&state.config(), &admitted.candidates) {
            return Err(DoorFailure::security_profile_blocked(r));
        }
        check_json_content_type(&headers)?;
        let bytes = to_bytes(body, MAX_REQUEST_BODY_BYTES).await.map_err(|_| DoorFailure::request_too_large())?;
        admitted.check(&state)?;
        let n = AnthropicBridge::count_tokens(&bytes)?;
        Ok(ok_response("application/json", format!("{{\"input_tokens\":{n}}}").into_bytes()))
    }.await, true)
}

async fn read_body_json<T: serde::de::DeserializeOwned>(
    body: Body, max_bytes: usize, size_err: DoorFailure, parse_msg: &'static str,
) -> Result<T, DoorFailure> {
    let bytes = to_bytes(body, max_bytes).await.map_err(|_| size_err)?;
    serde_json::from_slice(&bytes).map_err(|_| DoorFailure::bad_request("invalid_request", parse_msg))
}

async fn handle_embeddings(state: DoorState, headers: HeaderMap, body: Body, side: Side) -> Response {
    respond(async {
        let started = Instant::now();
        let admitted = admit_request(&state, &headers, side)?;
        check_json_content_type(&headers)?;
        let bytes = to_bytes(body, MAX_REQUEST_BODY_BYTES).await.map_err(|_| DoorFailure::request_too_large())?;
        let cfg = state.config();
        if let Some(r) = cfg.effective_security_profile().route_refusal(DoorRoute::Local) {
            return Err(DoorFailure::security_profile_blocked(r));
        }
        if cfg.privacy_shield_policy_for_project(admitted.project_id).block_secrets
            && let Some(err) = check_blocked_secrets(&state, &admitted, "local-embeddings", "/v1/embeddings", started, &[&bytes])
        { return Err(err); }
        admitted.check(&state)?;
        let mut trace = ReqTrace::new(&state, &admitted, "/v1/embeddings", started);
        trace.route = DoorRoute::Local;
        trace.model = Some("local-embeddings".into());
        let resp_bytes = state.upstream.embeddings(DoorRoute::Local, bytes.to_vec()).await.map_err(|e| trace.err(e))?;
        admitted.check(&state)?;
        trace.log_answered(0, "Computed local embeddings.".into(), None);
        Ok(ok_response("application/json", resp_bytes))
    }.await, false)
}

async fn handle_decisions(state: DoorState, headers: HeaderMap, body: Body, side: Side, systemone_wire: bool) -> Response {
    respond(async {
        let started = Instant::now();
        let endpoint = if systemone_wire { "/v1/systemone" } else { "/v1/decisions" };
        let admitted = admit_request(&state, &headers, side)?;
        check_json_content_type(&headers)?;
        let req: DecisionRequest = read_body_json(
            body, 512 * 1024, DoorFailure::request_too_large(), "Expected valid Decision/SystemOne JSON.",
        ).await?;
        admitted.check(&state)?;
        let d = state.decision_engine.evaluate(&req).await;
        admitted.check(&state)?;
        let payload = if systemone_wire { serde_json::to_vec(&SystemOneResponse::from(d.clone())) } else { serde_json::to_vec(&d) }
            .unwrap_or_default();
        let mut trace = ReqTrace::new(&state, &admitted, endpoint, started);
        trace.route = DoorRoute::Local;
        trace.model = Some(d.model);
        trace.log_answered(0, format!("System One {} ({}) in {} ms.", d.kind, d.backend, d.latency_ms), None);
        Ok(ok_response("application/json", payload))
    }.await, false)
}

async fn handle_not_found() -> Response {
    DoorFailure::not_found(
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
    state.context_backend.get().cloned().ok_or_else(|| DoorFailure::unavailable(
        "context_api_unavailable", "Local Context API is not attached to this Cloak Incognito instance.",
    ))
}

// Bind backend calls to the registration which admitted the HTTP request,
// including calls made after a prompt or provider wait. Remote MCP uses a separate lease.
tokio::task_local! {
    pub(crate) static CONTEXT_CALL: (DoorState, Uuid, Option<Uuid>);
}

const APP_DISPATCH_REVOKED: &str = "app_dispatch_revoked";

/// Check only before handing work to the sender. A later error cannot prove that nothing was charged.
pub(crate) fn check_queued_app_request() -> Result<(), DoorFailure> {
    if let Ok((state, id, Some(revision))) = CONTEXT_CALL.try_with(Clone::clone) {
        state.check_registration(id, revision)
            .map_err(|err| DoorFailure::forbidden(APP_DISPATCH_REVOKED, err.message))?;
    }
    Ok(())
}

impl DoorState {
    /// Run only a synchronous permission-store operation in this closure.
    /// It must not wait for a prompt or call back into Door.
    pub fn with_current_app_request<T>(&self, app_id: Uuid, f: impl FnOnce() -> T) -> Option<T> {
        let call = CONTEXT_CALL.try_with(|(state, id, revision)| {
            (Arc::ptr_eq(&self.inner, &state.inner) && *id == app_id).then_some(*revision)
        });
        let mut g = self.try_lock_inner().ok()?;
        match call {
            Ok(None) => return None,
            Ok(Some(None)) if g.config.door_paused => return None,
            Ok(Some(None)) => {} // Already authenticated remote lease.
            Ok(Some(revision)) => g.current_app(app_id, revision).ok()?,
            Err(_) => g.current_app(app_id, None).ok()?,
        }
        Some(f())
    }

    async fn context_response(&self, app: &AdmittedApp, request: impl Future<Output = Response>) -> Response {
        let mut revision = match app.observe(self) {
            Ok(Some(rx)) => rx,
            Ok(None) => return DoorFailure::unauthorized().into_http_response(false),
            Err(e) => return e.into_http_response(false),
        };
        let response = tokio::select! {
            biased;
            _ = revision.changed() => {
                return app.check(self).err().unwrap_or_else(DoorFailure::unauthorized).into_http_response(false);
            }
            response = CONTEXT_CALL.scope((self.clone(), app.id, app.revision), request) => response,
        };
        match app.check(self) {
            Ok(()) => response,
            Err(e) => e.into_http_response(false),
        }
    }
}

pub(crate) fn check_context_request(id: Uuid) -> Result<(), DoorFailure> {
    if let Ok(state) = CONTEXT_CALL.try_with(|(state, _, _)| state.clone()) {
        state.with_current_app_request(id, || ()).ok_or_else(DoorFailure::unauthorized)?;
    }
    Ok(())
}

enum ContextMcpCaller {
    Local(AdmittedApp),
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
            &data_dir, &presented, cfg.effective_security_profile(), cfg.offline_session_enforced,
        ).ok_or_else(DoorFailure::unauthorized)?;
        return Ok(ContextMcpCaller::Remote {
            lease_id: validated.lease_id, app_name: format!("[Remote Agent: {}]", validated.label),
            allowed_tools: validated.allowed_tools, data_dir,
        });
    }
    admit_request(state, headers, Side::Host).map(ContextMcpCaller::Local)
}

async fn handle_context_capabilities(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    respond(admit_context_mcp_caller(&state, &headers).map(|caller| {
        let mut caps = context_api::capabilities_json();
        match caller {
            ContextMcpCaller::Remote { allowed_tools, .. } => {
                caps["remoteBridge"] = json!(true);
                caps["mcpTools"] = json!(allowed_tools);
            }
            ContextMcpCaller::Local(app) => caps["agentFirewall"] = json!({
                "localOnly": app.local_only, "textRepliesOnly": app.text_replies_only,
                "localToolResults": app.local_tool_results, "scope": "cloak_inference",
            }),
        }
        context_api::json_ok(caps)
    }), false)
}

async fn run_context_get(
    state: &DoorState, headers: &HeaderMap, scope: ContextPermissionScope, detail: &str,
    build: impl FnOnce(&Arc<dyn ContextBackend>, Vec<cloak_core::AiProfileCategory>) -> Value,
) -> Response {
    respond(async {
        let app = admit_request(state, headers, Side::Host)?;
        let backend = require_context_backend(state)?;
        Ok(state.context_response(&app, async {
            respond(context_api::authorize_scope(&backend, app.id, &app.name, scope, detail).await
                .map(|cats| context_api::json_ok(build(&backend, cats))), false)
        }).await)
    }.await, false)
}

async fn handle_context_search(State(s): State<DoorState>, h: HeaderMap, body: Body) -> Response {
    let Ok(bytes) = to_bytes(body, 256 * 1024).await else {
        return DoorFailure::bad_request("invalid_request", "Search request body too large or unreadable.").into_http_response(false);
    };
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let q = v.get("query").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let lim = v.get("limit").and_then(Value::as_u64).unwrap_or(8).clamp(1, 20) as usize;
    run_context_get(&s, &h, ContextPermissionScope::ReadLibraryFiles, &format!("POST /v1/context/search ({q})"), |b, _| {
        json!({"hits": b.search_library(&q, lim)})
    }).await
}

async fn handle_context_drafts(State(state): State<DoorState>, headers: HeaderMap, body: Body) -> Response {
    respond(async {
        let (app, backend) = (admit_request(&state, &headers, Side::Host)?, require_context_backend(&state)?);
        let req: context_api::ContextDraftRequest = read_body_json(
            body, 512 * 1024, DoorFailure::bad_request("invalid_request", "Draft request body too large or unreadable."),
            "Expected JSON with title and content.",
        ).await?;
        Ok(state.context_response(&app, async {
            respond(async {
                let detail = format!("POST /v1/context/drafts ({})", req.title.trim());
                let g = context_api::authorize_scope_grant(
                    &backend, app.id, &app.name, ContextPermissionScope::WriteDrafts, &detail,
                ).await?;
                let res = context_api::validate_and_write_draft(&backend, app.id, &app.name, &req, g.allowed_output_folder.as_deref())?;
                Ok(context_api::json_ok(serde_json::to_value(res).unwrap_or_else(|_| json!({}))))
            }.await, false)
        }).await)
    }.await, false)
}

async fn handle_context_blocked(state: &DoorState, headers: &HeaderMap, scope: ContextPermissionScope, message: &'static str) -> Response {
    respond((|| {
        let app = admit_request(state, headers, Side::Host)?;
        if let Ok(b) = require_context_backend(state) { let _ = b.check_permission(app.id, &app.name, scope); }
        Err(DoorFailure::forbidden("permission_forbidden", message))
    })(), false)
}

async fn handle_private_pay_capabilities(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    respond((|| {
        admit_request(&state, &headers, Side::Host)?;
        let cfg = state.config();
        let (profile, offline) = (cfg.effective_security_profile(), cfg.offline_session_enforced);
        let (active_scopes, pending_proposals, corrupt) =
            cloak_core::ShieldedGrantLedger::read_only_counts(&state.taskmarket_data_dir().join("wallet").join("shielded-grants.json"));
        let checks = [
            (offline, "strict_offline_session", "disable_strict_offline_session"),
            (profile == cloak_core::SecurityProfile::LocalOnly, "local_only_profile", "switch_security_profile_to_anon_or_private_cloud"),
            (corrupt, "shielded_grant_ledger_corrupt", "recover_shielded_grant_ledger"),
            (active_scopes == 0, "no_shielded_grant_scope", "owner_create_shielded_grant_scope"),
        ];
        let blockers: Vec<&'static str> = checks.iter().filter(|(hit, _, _)| *hit).map(|(_, c, _)| *c).collect();
        let next_action = checks.iter().find(|(hit, _, _)| *hit).map_or("propose_private_pay_for_human_approval", |(_, _, a)| *a);
        Ok(context_api::json_ok(json!({
            "supported": true, "mode": "propose_only_host_touch_id",
            "rails": ["privacy-pools-v2-base-usdc", "privacy-pools-v2-eth"],
            "railPosture": {
                "privacyPoolsV2": "live_tor_required", "railgunMainnet": "audit_locked_preview_only", "railgunSepolia": "testnet_live"
            },
            "zeroSecretBoundary": true, "publicStreamForbidden": true,
            "readiness": {
                "canPropose": blockers.is_empty(), "securityProfile": format!("{profile:?}"), "offlineEnforced": offline,
                "torEnforced": cfg.firewall_snapshot.token_tor || profile.enforces_tor_and_cover(),
                "activeGrantScopes": active_scopes, "pendingOwnerProposals": pending_proposals,
                "blockers": blockers, "nextAction": next_action
            }
        })))
    })(), false)
}

async fn handle_paranoid_status(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    respond(async {
        let app = admit_request(&state, &headers, Side::Host)?;
        let (cfg, live) = (state.config(), state.live_paranoid_readiness());
        let local_ok = state.models(DoorRoute::Local).await.ok().and_then(|b| ordered_ids(&b)).is_some_and(|o| !o.is_empty());
        app.check(&state)?;
        let eff = if state.app_local_only(app.id) { cloak_core::SecurityProfile::LocalOnly } else { cfg.effective_security_profile() };
        let platform = cloak_core::PlatformKind::current();
        let snap = cloak_core::evaluate_paranoid_status(&cloak_core::ParanoidReadinessInput {
            paranoid_enabled: cfg.paranoid_mode_enabled, security_profile: eff,
            offline_session_enforced: cfg.offline_session_enforced, platform, local_model_ready: local_ok,
            installed_model_label: (!cfg.default_model.trim().is_empty()).then(|| cfg.default_model.clone()),
            host_ram_gb: cloak_core::detect_system_memory_gib().unwrap_or(16),
            remote_route: if eff.allows_zkapi() { DoorRoute::Zkapi } else { DoorRoute::Local },
            tor_ready: live.tor_ready, cover_state: live.cover_state,
            cover_required: cfg.paranoid_mode_enabled || eff.enforces_tor_and_cover() || cfg.firewall_snapshot.cover,
            zkapi_ready: cloak_core::zkapi_supported_on_platform(platform) && live.zkapi_ready,
            rewriter_ready: state.reworder.get().is_some(), budget_enforceable: cfg.spend_policy.enabled,
            remaining_budget_micro_usd: cfg.spend_policy.enabled
                .then(|| state.spend_snapshot().remaining_today_micro_usd(cfg.spend_policy.daily_limit_micro_usd)),
            pending_question_review: false, caller_requested_remote: header_str(&headers, "x-cloak-paranoid-remote") == Some("1"),
        });
        Ok(context_api::json_ok(serde_json::to_value(snap).unwrap_or_else(|_| json!({}))))
    }.await, false)
}

async fn handle_private_pay_propose(State(state): State<DoorState>, headers: HeaderMap, body: Body) -> Response {
    respond(async {
        let app = admit_request(&state, &headers, Side::Host)?;
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ProposeBody {
            grant_id: Uuid, merchant_id: String, asset_symbol: String, amount_atomic: u128, plan_sha256: String,
            #[serde(default)] recipient_address: Option<String>,
            #[serde(default)] requests_note_secret_or_witness: bool,
            #[serde(default)] requested_receipt_visibility: cloak_core::ReceiptVisibilityPolicy,
        }
        let p: ProposeBody = read_body_json(
            body, 64 * 1024, DoorFailure::bad_request("invalid_request", "Body too large."), "Invalid private-pay proposal JSON.",
        ).await?;
        let data_dir = state.taskmarket_data_dir();
        let known_personas = std::fs::read(data_dir.join("taskmarket").join("config.json")).ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|v| v.pointer("/wallet/walletAddress").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned))
            .map(|address| cloak_core::PersonaAddress { label: "Taskmarket · Base".into(), address })
            .into_iter().collect();
        let (cfg, sym) = (state.config(), p.asset_symbol.trim().to_ascii_uppercase());
        let decimals = if matches!(sym.as_str(), "USDC" | "USDT") { 1e6 } else { 1e18 };
        // Host-owned guardrail input (never trusted from caller) + file-locked atomic ledger update.
        let guard_input = cloak_core::GuardrailInput {
            action: cloak_core::GuardrailAction::FundAi, token_symbol: sym, amount: (p.amount_atomic as f64) / decimals,
            available_balance: None, recipient_address: p.recipient_address, own_deposit_address: None, known_personas,
            own_deposits: vec![], recent_exits: vec![], pool_buckets: vec![], current_pool_leaves: None, uses_relayer: true,
            via_tor: cfg.firewall_snapshot.token_tor || cfg.effective_security_profile().enforces_tor_and_cover(),
            cross_wallet_gas_sponsor: None, now_unix: Utc::now().timestamp(),
        };
        let req = cloak_core::ShieldedSpendRequest {
            merchant_id: p.merchant_id, asset_symbol: p.asset_symbol, amount_atomic: p.amount_atomic, host_owner_approved: false,
            requests_note_secret_or_witness: p.requests_note_secret_or_witness,
            requested_receipt_visibility: p.requested_receipt_visibility,
        };
        app.check(&state)?;
        match cloak_core::ShieldedGrantLedger::with_locked(data_dir.join("wallet").join("shielded-grants.json"), |l| {
            l.propose_or_reserve(p.grant_id, &app.name, &req, p.plan_sha256, Some(&guard_input), false, Utc::now())
        }) {
            Ok(Ok(receipt)) => Ok(context_api::json_ok(json!({ "ok": true, "receipt": receipt }))),
            Ok(Err(cloak_core::GrantDecision::Denied { code, reason })) => {
                Err(DoorFailure::forbidden("private_pay_denied", format!("{code}: {reason}")))
            }
            Ok(Err(cloak_core::GrantDecision::Allowed)) => Err(DoorFailure::internal("internal", "Unexpected grant state.")),
            Err(e) => Err(DoorFailure::internal("ledger_lock_failed", e)),
        }
    }.await, false)
}

async fn handle_context_mcp(
    State(state): State<DoorState>, axum::extract::RawQuery(query): axum::extract::RawQuery, headers: HeaderMap, body: Body,
) -> Response {
    respond(async {
        let caller = admit_context_mcp_caller(&state, &headers)?;
        let backend = require_context_backend(&state)?;
        let bytes = to_bytes(body, 512 * 1024).await
            .map_err(|_| DoorFailure::bad_request("invalid_request", "MCP request body too large or unreadable."))?;
        Ok(match caller {
            ContextMcpCaller::Local(app) => {
                let compact = query.is_some_and(|q| url::form_urlencoded::parse(q.as_bytes())
                    .any(|(k, v)| k == "compact" && v == "1"));
                state.context_response(&app, async {
                    context_api::mcp_reply(&backend, app.id, &app.name, &bytes, None, false, compact).await.0
                }).await
            }
            ContextMcpCaller::Remote { lease_id, app_name, allowed_tools, data_dir } => {
                let (resp, redacted) = CONTEXT_CALL.scope((state.clone(), lease_id, None),
                    context_api::handle_mcp_jsonrpc_scoped(&backend, lease_id, &app_name, &bytes, Some(&allowed_tools), true)).await;
                cloak_core::record_remote_mcp_call(&data_dir, lease_id, redacted);
                state.changes.send_replace(());
                resp
            }
        })
    }.await, false)
}

#[derive(Clone)]
struct ReqTrace {
    state: DoorState,
    app_id: Option<Uuid>,
    app_name: String,
    requested_route: DoorRoute,
    route: DoorRoute,
    model: Option<String>,
    endpoint: &'static str,
    shielded: usize,
    reworded: usize,
    skipped: Vec<SkippedRouteAttempt>,
    fallback_reason: Option<String>,
    started: Instant,
    duration_zero: bool,
}

struct RoutingRecordInput<'a> {
    id: Uuid,
    timestamp: DateTime<Utc>,
    outcome: DoorRoutingOutcome,
    status_code: u16,
    restored_count: usize,
    blocked_secret_kinds: Vec<String>,
    error_code: Option<String>,
    summary: String,
    usage: Option<&'a cloak_core::NormalizedTokenUsage>,
}

impl ReqTrace {
    fn raw(
        state: &DoorState, app_id: Option<Uuid>, app_name: String, route: DoorRoute, endpoint: &'static str, started: Instant,
    ) -> Self {
        Self {
            state: state.clone(),
            app_id,
            app_name,
            requested_route: route,
            route,
            model: None,
            endpoint,
            shielded: 0,
            reworded: 0,
            skipped: Vec::new(),
            fallback_reason: None,
            started,
            duration_zero: false,
        }
    }
    fn new(state: &DoorState, app: &AdmittedApp, endpoint: &'static str, started: Instant) -> Self {
        Self::raw(state, app.app_id(), app.name.clone(), app.primary, endpoint, started)
    }
    fn duration_ms(&self) -> u64 { if self.duration_zero { 0 } else { self.started.elapsed().as_millis() as u64 } }
    fn build_routing_event(&self, input: RoutingRecordInput<'_>) -> DoorRoutingEvent {
        let cfg = self.state.config();
        let transport = effective_transport_for_route(&cfg, self.route);
        let destination_host = Some(if self.route == DoorRoute::Local {
            "127.0.0.1".into()
        } else {
            self.route.destination_host().into()
        });
        let fallback_reason = self.fallback_reason.clone().or_else(|| {
            (self.route != self.requested_route).then(|| {
                self.skipped
                    .first()
                    .map(|s| format!("{} skipped: {}", s.provider_name, s.reason))
                    .unwrap_or_else(|| "Switched to next available provider.".into())
            })
        });
        let blocked_action_hint = (input.outcome == DoorRoutingOutcome::Blocked)
            .then(|| input.error_code.as_deref().and_then(blocked_action_hint_for))
            .flatten();
        DoorRoutingEvent {
            id: input.id,
            timestamp: input.timestamp,
            app_id: self.app_id,
            app_name: self.app_name.clone(),
            endpoint: self.endpoint.into(),
            requested_route: self.requested_route,
            requested_provider: self.requested_route.provider_name().into(),
            selected_route: self.route,
            selected_provider: self.route.provider_name().into(),
            model: self.model.clone(),
            skipped_alternatives: self.skipped.clone(),
            fallback_reason,
            transport,
            destination_host,
            masked_count: self.shielded,
            restored_count: input.restored_count,
            reworded_count: self.reworded,
            blocked_secret_kinds: input.blocked_secret_kinds,
            prompt_tokens: input.usage.and_then(|u| u.prompt_tokens),
            cached_prompt_tokens: input.usage.and_then(|u| u.cached_prompt_tokens),
            completion_tokens: input.usage.and_then(|u| u.completion_tokens),
            duration_ms: self.duration_ms(),
            status_code: input.status_code,
            outcome: input.outcome,
            error_code: input.error_code,
            summary: input.summary,
            blocked_action_hint,
        }
    }
    fn record(&self, stage: &str, input: RoutingRecordInput<'_>) -> Uuid {
        let cache_write_tokens = input.usage.and_then(|u| u.cache_write_tokens);
        let r = self.build_routing_event(input);
        let entry = ActivityEntryDto {
            id: r.id, timestamp: r.timestamp, app_id: r.app_id, app_name: r.app_name.clone(),
            route: r.selected_route, model: r.model.clone(), endpoint: r.endpoint.clone(),
            stage: stage.into(), status_code: r.status_code, shielded_count: r.masked_count,
            restored_count: r.restored_count, blocked_secret_kinds: r.blocked_secret_kinds.clone(),
            error_code: r.error_code.clone(), summary: r.summary.clone(), duration_ms: r.duration_ms,
            prompt_tokens: r.prompt_tokens, completion_tokens: r.completion_tokens,
            cached_prompt_tokens: r.cached_prompt_tokens, cache_write_tokens,
        };
        let id = r.id;
        self.state.record_activity_with_routing(entry, r);
        id
    }
    fn log_stage(
        &self, stage: &str, err: &DoorFailure, blocked_secret_kinds: Vec<String>, summary: String,
        usage: Option<&cloak_core::NormalizedTokenUsage>,
    ) {
        let outcome = match stage {
            "blocked" => DoorRoutingOutcome::Blocked,
            "cancelled" => DoorRoutingOutcome::Cancelled,
            _ => DoorRoutingOutcome::Error,
        };
        self.record(stage, RoutingRecordInput {
            id: Uuid::new_v4(), timestamp: Utc::now(), outcome, status_code: completion_status(self.endpoint, err).as_u16(),
            restored_count: 0, blocked_secret_kinds, error_code: Some(err.code.into()), summary, usage,
        });
    }
    fn withheld(&self, reason: &str, usage: Option<&cloak_core::NormalizedTokenUsage>) -> DoorFailure {
        let err = DoorFailure::precondition("tool_reply_blocked", format!("{reason} The model received the request."));
        self.log_stage("blocked", &err, Vec::new(), err.message.clone(), usage);
        err
    }
    fn fail(&self, stage: &str, err: DoorFailure, summary: Option<String>) -> DoorFailure {
        self.log_stage(stage, &err, Vec::new(), summary.unwrap_or_else(|| err.message.clone()), None);
        err
    }
    fn err(&self, err: DoorFailure) -> DoorFailure { self.fail("error", err, None) }
    fn block(&self, err: DoorFailure, summary: Option<String>) -> DoorFailure { self.fail("blocked", err, summary) }
    fn log_answered(&self, restored_count: usize, summary: String, usage: Option<&cloak_core::NormalizedTokenUsage>) -> Uuid {
        self.record("answered", RoutingRecordInput {
            id: Uuid::new_v4(), timestamp: Utc::now(), outcome: DoorRoutingOutcome::Answered, status_code: 200,
            restored_count, blocked_secret_kinds: Vec::new(), error_code: None, summary, usage,
        })
    }
}

async fn process_completion_request(state: DoorState, headers: HeaderMap, body: Body, wire: WireFormat, side: Side) -> Response {
    tokio::select! {
        biased;
        () = wait_for_shutdown(state.shutdown.clone()) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        response = async { respond(run_completion_inner(state, headers, body, wire, side).await, wire.is_anthropic()) } => response,
    }
}

struct ParsedCompletionPayload {
    openai_bytes: Vec<u8>,
    requested_model: String,
    streaming: bool,
    asked: Asked,
    response_tools: Option<crate::responses::ResponseToolMap>,
}

fn parse_completion_payload(wire: WireFormat, raw_bytes: &[u8]) -> Result<ParsedCompletionPayload, DoorFailure> {
    let finish = |openai_bytes: Vec<u8>,
                  requested_model: String,
                  streaming: bool,
                  response_tools: Option<crate::responses::ResponseToolMap>| {
        Asked::read(&openai_bytes).map(|asked| ParsedCompletionPayload {
            openai_bytes,
            requested_model,
            streaming,
            asked,
            response_tools,
        })
    };
    match wire {
        WireFormat::Anthropic => {
            let t = AnthropicBridge::translate_request(raw_bytes)?;
            finish(t.openai_bytes, t.requested_model, t.streaming, None)
        }
        WireFormat::Responses => {
            let t = ResponsesBridge::translate_request(raw_bytes)?;
            finish(t.openai_bytes, t.requested_model, t.streaming, Some(t.tool_bindings))
        }
        WireFormat::ChatCompletions => Asked::read(raw_bytes).map(|asked| {
            let (requested_model, streaming) = (asked.model.clone(), asked.streaming);
            ParsedCompletionPayload {
                openai_bytes: raw_bytes.to_vec(),
                requested_model,
                streaming,
                asked,
                response_tools: None,
            }
        }),
        WireFormat::Completions => {
            // Translate legacy /v1/completions prompt payload into chat-completions for unified firewall & spend enforcement.
            let v: Value = serde_json::from_slice(raw_bytes)
                .map_err(|_| DoorFailure::invalid("Expected valid JSON body for /v1/completions."))?;
            let obj = v.as_object().ok_or_else(|| DoorFailure::invalid("Expected JSON object body for /v1/completions."))?;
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
            let mut chat = json!({"model": m, "messages": [{"role": "user", "content": prompt_txt}], "stream": s});
            for k in ["max_tokens", "temperature"] { if let Some(val) = obj.get(k) { chat[k] = val.clone(); } }
            let synth = serde_json::to_vec(&chat).map_err(|e| DoorFailure::invalid(e.to_string()))?;
            Asked::read(&synth).map(|asked| {
                let (requested_model, streaming) = (asked.model.clone(), asked.streaming);
                ParsedCompletionPayload {
                    openai_bytes: synth,
                    requested_model,
                    streaming,
                    asked,
                    response_tools: None,
                }
            })
        }
    }
}

async fn apply_economy_routing(
    state: &DoorState, headers: &HeaderMap, cfg: &CloakConfig, openai_bytes: &[u8], admitted: &mut AdmittedApp,
) -> Result<cloak_core::EconomyRouteDecision, DoorFailure> {
    let hdr_tid = header_str(headers, "x-cloak-task-id").filter(|s| !s.is_empty());
    let margin_check = hdr_tid.and_then(|tid| cloak_core::check_task_margin_budget(&state.taskmarket_data_dir(), tid, 1));
    let margin_ok = margin_check.as_ref().is_none_or(|c| c.allowed);
    let prior_failures = header_str(headers, "x-cloak-retry-count")
        .or_else(|| header_str(headers, "x-cloak-local-retry")).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let has_cloud = admitted.candidates.iter().any(|r| r.is_cloud());
    let local_list = state.models(DoorRoute::Local).await.ok();
    let local_ok = local_list.as_deref().and_then(ordered_ids).is_some_and(|o| !o.is_empty());
    if !margin_ok && !local_ok {
        let reason = margin_check.and_then(|c| c.reason).unwrap_or_else(|| {
            "Taskmarket worker margin cap reached and no local model is ready. Load a local model ($0) or raise workerMarginCapBps.".into()
        });
        return Err(DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", reason));
    }
    let (local_ctx, local_vision, local_tools) = local_list.as_deref()
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| v.get("data")?.as_array()?.first().cloned())
        .map(|f| (
            f.get("context_length").or_else(|| f.get("ctx_size")).and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32),
            f.get("supports_vision").or_else(|| f.get("vision")).and_then(Value::as_bool).unwrap_or(true),
            f.get("supports_tools").or_else(|| f.get("tools")).and_then(Value::as_bool).unwrap_or(true),
        )).unwrap_or((None, true, true));
    let econ_in = cloak_core::extract_economy_route_input(
        openai_bytes, cfg.effective_security_profile(), cfg.offline_session_enforced,
        state.app_local_only(admitted.id), local_ok, has_cloud, local_ctx, local_vision, local_tools, prior_failures, margin_ok,
    );
    let dec = cloak_core::classify_economy_turn(&econ_in);
    if dec.prefer_local_first {
        if admitted.primary.is_cloud() { admitted.model_override = None; }
        let mut reordered = vec![DoorRoute::Local];
        if dec.decision == cloak_core::EconomyDecisionKind::LocalZeroCost && margin_ok {
            reordered.extend(admitted.candidates.iter().copied().filter(|&r| r != DoorRoute::Local));
        }
        (admitted.primary, admitted.candidates) = (DoorRoute::Local, reordered);
    } else {
        let mut reordered: Vec<DoorRoute> = admitted.candidates.iter().copied().filter(|r| r.is_cloud()).collect();
        if !reordered.is_empty() {
            reordered.push(DoorRoute::Local);
            (admitted.primary, admitted.candidates) = (reordered[0], reordered);
        }
    }
    Ok(dec)
}

fn billing_meta(route: DoorRoute, venice_pays: VenicePays) -> (SpendFundingKind, Option<PaymentNetworkId>, &'static str, &'static str) {
    use DoorRoute as R;
    let w = |net, p, a| (SpendFundingKind::WalletPayment, Some(net), p, a);
    let c = |p, a| (SpendFundingKind::AccountCredit, None, p, a);
    match (route, venice_pays) {
        (R::Zkapi, _) => w(PaymentNetworkId::Ethereum, "zkapi", "ETH"),
        (R::Venice, VenicePays::Wallet) => w(PaymentNetworkId::Base, "venice", "USDC"),
        (R::Venice, VenicePays::Key) => c("venice", "Venice credits"),
        (R::Surplus, _) => w(PaymentNetworkId::Base, "surplus", "USDC"),
        (R::BoundlessX402, _) => w(PaymentNetworkId::Base, "boundless_x402", "USDC"),
        (R::Antseed, _) => w(PaymentNetworkId::Base, "antseed", "USDC"),
        (R::OpenGradientVerified, _) => w(PaymentNetworkId::Base, "opengradient_verified", "OPG"),
        (R::Tempo | R::Local, _) => w(PaymentNetworkId::Tempo, "boundless", "USDC.e"),
        (R::BoundlessKey, _) => c("boundless_key", "Boundless credits"), (R::Near, _) => c("near", "NEAR credits"),
        (R::PrimeInference, _) => c("prime_inference", "Prime credits"), (R::OpenRouter, _) => c("openrouter", "OpenRouter credits"),
        (R::Engy, _) => c("engy", "Engy credits"), (R::DeepInfra, _) => c("deepinfra", "DeepInfra credits"),
        (R::AkashMl, _) => c("akashml", "AkashML credits"), (R::Malibu, _) => c("malibu", "Malibu quota"),
        (R::Gray, _) => c("gray", "Gray gCREDIT"), (R::Chutes, _) => c("chutes", "Chutes credits"),
        (R::OrbioIncognito, _) => c("orbio_incognito", "Orbio USD"), (R::OrbioGateway, _) => c("orbio_gateway", "Orbio USD"),
        (R::OpenGradientPrivate, _) => c("opengradient_private", "OpenGradient account"), (R::Phala, _) => c("phala", "Phala credits"),
        (R::Pearl, _) => c("pearl", "Pearl USD credits"), (R::Blackthorn, _) => c("blackthorn", "Blackthorn credits"),
        (R::Dolphin, _) => c("dolphin", "Dolphin credits"),
        (R::Fireworks, _) => c("fireworks", "Fireworks credits"),
        (R::Fluence, _) => c("fluence", "Fluence credits"),
        (R::Lutheos, _) => c("lutheos", "Lutheos credits"),
        (R::Morph, _) => c("morph", "Morph credits"),
        (R::OffRouter, _) => c("offrouter", "OffRouter prepaid credits"),
    }
}

/// Recorded by Cloak for this response, independent of the upstream model label.
#[derive(Clone)]
pub struct AppSelection {
    pub activity_id: Uuid,
    pub route: DoorRoute,
    pub model: String,
}

impl DoorState {
    /// Invokes the shared CloakDoor non-streaming Chat Completions pipeline on behalf of an
    /// already-registered Connected App (`app_id`), preserving full admission, routing,
    /// PrivacyShield, SpendLedger, SecurityProfile, and Tor enforcement.
    pub async fn invoke_chat_completion_for_app(
        &self,
        app_id: Uuid,
        route_header: Option<&str>,
        session_id: Option<&str>,
        body: Vec<u8>,
    ) -> Result<(StatusCode, Vec<u8>), DoorFailure> {
        let (status, bytes, _) = self.routed_app_completion(app_id, route_header, session_id, body).await?;
        Ok((status, bytes))
    }

    pub(crate) async fn routed_app_completion(
        &self,
        app_id: Uuid,
        route_header: Option<&str>,
        session_id: Option<&str>,
        body: Vec<u8>,
    ) -> Result<(StatusCode, Vec<u8>, Option<AppSelection>), DoorFailure> {
        let started = Instant::now();
        if body.len() > MAX_REQUEST_BODY_BYTES {
            return Err(DoorFailure::request_too_large());
        }
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(route) = route_header {
            let hv = HeaderValue::from_str(route).map_err(|_| {
                DoorFailure::bad_request("invalid_route", "Header X-Cloak-Route contains invalid characters.")
            })?;
            headers.insert(axum::http::header::HeaderName::from_static("x-cloak-route"), hv);
        }
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty())
            && let Ok(hv) = HeaderValue::from_str(sid)
        {
            headers.insert(axum::http::header::HeaderName::from_static("x-cloak-session-id"), hv);
        }
        let admitted = admit_app_by_id(self, app_id, &headers, true, Some(WireFormat::ChatCompletions))?;
        let normalized_body = match serde_json::from_slice::<Value>(&body) {
            Ok(Value::Object(mut obj)) => {
                obj.insert("stream".into(), Value::Bool(false));
                obj.remove("stream_options");
                serde_json::to_vec(&Value::Object(obj)).unwrap_or(body)
            }
            _ => body,
        };
        let mut resp = tokio::select! {
            biased;
            () = wait_for_shutdown(self.shutdown.clone()) => {
                return Err(DoorFailure::unavailable(
                    "door_shutting_down",
                    "Cloak Incognito is shutting down.",
                ));
            }
            res = run_completion_admitted(
                self.clone(),
                admitted,
                headers,
                Body::from(normalized_body),
                WireFormat::ChatCompletions,
                started,
                true,
            ) => res?,
        };
        let status = resp.status();
        let selection = resp.extensions_mut().remove::<AppSelection>();
        let bytes = to_bytes(resp.into_body(), MAX_REQUEST_BODY_BYTES * 2)
            .await
            .map_err(|_| DoorFailure::invalid_upstream())?;
        Ok((status, bytes.to_vec(), selection))
    }
}

async fn run_completion_inner(
    state: DoorState, headers: HeaderMap, body: Body, wire: WireFormat, side: Side,
) -> Result<Response, DoorFailure> {
    let started = Instant::now();
    let admitted = admit_request_scoped(&state, &headers, side, true, Some(wire))?;
    run_completion_admitted(state, admitted, headers, body, wire, started, false).await.map_err(|mut err| {
        err.status = completion_status(wire.endpoint(), &err);
        err
    })
}

async fn run_completion_admitted(
    state: DoorState, mut admitted: AdmittedApp, headers: HeaderMap, body: Body, wire: WireFormat, started: Instant,
    delegated: bool,
) -> Result<Response, DoorFailure> {
    let (anthropic, endpoint) = (wire.is_anthropic(), wire.endpoint());
    let route_header = parse_route_header(&headers)?;
    let boundless_base = admitted.primary == DoorRoute::BoundlessX402;
    if (boundless_base || requests_boundless_base(&headers)) && (
        !boundless_base || !matches!(wire, WireFormat::ChatCompletions) || admitted.agent || state.boundless.is_none()
        || headers.get_all("x-cloak-route").iter().any(|v| {
            v.to_str().ok().and_then(DoorRoute::from_cli_slug) != Some(DoorRoute::BoundlessX402)
        })
        || headers.get_all("x-cloak-boundless-network").iter().any(|v| v != "eip155:8453")
    ) {
        if matches!(route_header, RouteHeader::Route(r) if r.is_cloud()) && admitted.local_only {
            return Err(DoorFailure::forbidden(
                "local_only_blocked",
                "This app is restricted to Local Only ($0) and cannot route to cloud providers via X-Cloak-Route.",
            ));
        }
        return Err(DoorFailure::boundless_unavailable());
    }
    check_json_content_type(&headers)?;
    let mut trace = ReqTrace::new(&state, &admitted, endpoint, started);
    let raw_bytes = to_bytes(body, MAX_REQUEST_BODY_BYTES).await.map_err(|_| {
        trace.block(DoorFailure::request_too_large(), Some("Rejected oversized request (> 8 MiB).".into()))
    })?;
    admitted.check(&state)?;
    let cfg = state.config();
    if let RouteHeader::Route(target_route) = route_header
        && let Err(err) = apply_explicit_route_header(&cfg, &mut admitted, target_route, Some(&mut trace))
    {
        return Err(trace.block(err, None));
    }
    // Local delegation always names its route. An unqualified cloud task may only
    // use the owner's existing cloud choices, never fall back to the local model.
    if delegated && route_header == RouteHeader::None {
        if admitted.local_only || !admitted.primary.is_cloud() {
            return Err(trace.block(DoorFailure::forbidden(
                "local_only_blocked", "This app uses a local model. Choose a cloud provider in Connected Apps.",
            ), None));
        }
        admitted.candidates.retain(|r| r.is_cloud());
    }
    let strict_project_agent = header_str(&headers, "x-cloak-agent-policy").is_some_and(|v| v.eq_ignore_ascii_case("project_agent"));
    let may_reroute_local = !boundless_base && !admitted.agent && {
        let hdr = strict_project_agent || route_header == RouteHeader::Economy
            || route_header == RouteHeader::Route(DoorRoute::Local);
        let mdl = !matches!(route_header, RouteHeader::Route(r) if r.is_cloud())
            && serde_json::from_slice::<Value>(&raw_bytes).ok()
                .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
                .is_some_and(|m| requests_local_only(&headers, &m) || cloak_core::is_economy_auto_model(&m));
        (hdr || mdl) && cfg.effective_security_profile().route_refusal(DoorRoute::Local).is_none()
    };
    if !may_reroute_local && let Some(refusal) = every_route_refused(&cfg, &admitted.candidates) {
        let msg = format!("Blocked by SecurityProfile ({}).", cfg.effective_security_profile().as_str());
        return Err(trace.block(DoorFailure::security_profile_blocked(refusal), Some(msg)));
    }
    let ParsedCompletionPayload {
        openai_bytes,
        requested_model,
        streaming,
        asked,
        response_tools,
    } = parse_completion_payload(wire, &raw_bytes)?;
    if boundless_base {
        if strict_project_agent || requests_local_only(&headers, &requested_model)
            || is_economy_route_header(&headers) || cloak_core::is_economy_auto_model(&requested_model)
            || admitted.model_override.as_deref().is_some_and(|m| !m.is_empty() && m != requested_model)
        { return Err(DoorFailure::invalid("Choose the configured Boundless model.")); }
        std::str::from_utf8(&raw_bytes).map_err(|_| "Expected a text request.".to_string())
            .and_then(|b| cloak_core::boundless::validate_body(b, &requested_model)).map_err(DoorFailure::invalid)?;
    }
    if matches!(route_header, RouteHeader::Route(r) if r.is_cloud())
        && (strict_project_agent || is_local_model_alias(&requested_model))
    {
        return Err(trace.block(
            DoorFailure::bad_request(
                "invalid_route",
                format!(
                    "Conflicting route: X-Cloak-Route selects {}, while model '{requested_model}' forces Local ($0). \
                     Use 'cloak' or a provider model ID with X-Cloak-Route.",
                    admitted.primary.provider_name(),
                ),
            ),
            None,
        ));
    }
    let shield_policy = cfg.privacy_shield_policy_for_project(admitted.project_id);
    if shield_policy.block_secrets {
        let raw_slice: &[u8] = &raw_bytes;
        let openai_slice: &[u8] = &openai_bytes;
        let secret_payloads: &[&[u8]] = if raw_slice == openai_slice {
            &[raw_slice]
        } else {
            &[raw_slice, openai_slice]
        };
        if let Some(err) = check_blocked_secrets(&state, &admitted, &requested_model, endpoint, started, secret_payloads) {
            return Err(err);
        }
    }
    let session_key: SessionKey = (admitted.id, extract_session_id(&headers));
    let force_local_req = strict_project_agent || (!admitted.agent && requests_local_only(&headers, &requested_model));
    if force_local_req {
        if strict_project_agent || admitted.primary.is_cloud() { admitted.model_override = None; }
        (admitted.primary, admitted.candidates) = (DoorRoute::Local, vec![DoorRoute::Local]);
        trace.requested_route = DoorRoute::Local;
        trace.route = DoorRoute::Local;
    }
    let requests_economy = !force_local_req
        && !matches!(route_header, RouteHeader::Route(_))
        && (cloak_core::is_economy_auto_model(&requested_model) || route_header == RouteHeader::Economy);
    let economy_decision = if requests_economy {
        let dec = apply_economy_routing(&state, &headers, &cfg, &openai_bytes, &mut admitted)
            .await
            .map_err(|err| {
                (trace.route, trace.model) = (admitted.primary, Some(requested_model.clone()));
                trace.block(err, None)
            })?;
        if admitted.primary != trace.requested_route {
            trace.fallback_reason = Some(dec.reason.clone());
        }
        Some(dec)
    } else { None };
    // Apply the app's rule after route selection, before catalog lookup, rewriting or payment.
    if admitted.local_tool_results && asked.has_tool_results() {
        if admitted.primary.is_cloud() {
            (trace.route, trace.model) = (admitted.primary, Some(requested_model));
            return Err(trace.block(DoorFailure::precondition(
                "tool_results_local", "This app keeps tool results on this device. Choose a local model or start a new chat.",
            ), None));
        }
        admitted.candidates.retain(|route| !route.is_cloud());
    }
    let exec_req = serde_json::from_slice::<Value>(&openai_bytes)
        .map(|v| extract_execution_requirements(&v, endpoint, false)).unwrap_or_default();
    // A named route and concrete model are one selection, including for HTTP clients.
    // Anthropic clients send their own model names for translation.
    let explicit_model = (delegated || (!anthropic && matches!(route_header, RouteHeader::Route(_))))
        && is_concrete_model(&requested_model);
    let (route, list, model) = match state.resolve_route_and_model(
        RouteResolveArgs {
            app: &admitted,
            cfg: &cfg,
            requested_model: &requested_model,
            req: &exec_req,
            anthropic,
            strict_exact_model: strict_project_agent || explicit_model,
        },
        &mut trace.skipped,
    ).await {
        Ok(resolved) => resolved,
        Err(err) => {
            (trace.route, trace.model) = (admitted.primary, Some(requested_model.clone()));
            return Err(trace.err(err));
        }
    };
    if boundless_base && (route != admitted.primary || model != requested_model) {
        return Err(DoorFailure::invalid("The selected Boundless model is unavailable."));
    }
    let model_label = if model == requested_model { requested_model.clone() } else { format!("{requested_model} → {model}") };
    (trace.route, trace.model) = (route, Some(model_label.clone()));
    let paranoid_consultation = cfg.paranoid_mode_enabled
        || header_str(&headers, "x-cloak-paranoid-consultation").is_some_and(|v| matches!(v, "1" | "true"));
    if route.rewords() && !state.has_reworder() { return Err(trace.err(RewriteStop::Stopped.into())); }
    let paranoid_expected_sha = if paranoid_consultation && route.is_cloud() {
        Some(header_str(&headers, "x-cloak-paranoid-sha256").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| {
            trace.block(
                DoorFailure::unprocessable(
                    "paranoid_payload_rejected",
                    "Missing required x-cloak-paranoid-sha256 preview digest header; consultation blocked.",
                ),
                Some("Blocked Paranoid consultation without preview digest.".into()),
            )
        })?)
    } else { None };
    let (shield_input, reworded, identity, input_already_secret_scanned) = if route.rewords() {
        // When the caller already reviewed the exact abstract question text (matching the preview SHA-256),
        // skip double-rewriting after approval so non-identity rewriters never mutate reviewed text.
        if paranoid_expected_sha.as_deref().is_some_and(|sha| cloak_core::incoming_matches_reviewed_digest(&openai_bytes, sha)) {
            (openai_bytes, 0, crate::sender::fresh_64_hex_identity(), true)
        } else {
            let (id, msgs) = state.reworded(&admitted, &session_key, &asked).await.map_err(|e| trace.err(e))?;
            let b = asked::with_messages(&openai_bytes, msgs).map_err(|e| trace.err(e))?;
            (b, asked.drafts(), if paranoid_consultation { crate::sender::fresh_64_hex_identity() } else { id }, false)
        }
    } else {
        // CDR-V1: Always supply a valid 64-hex Tor stream identity for cloud routes (never literal `"near"`).
        let id = if route == DoorRoute::Local {
            state
                .local_identity(&admitted, &headers, &list, &model)
                .unwrap_or_else(|| state.upstream.local_identity(admitted.id))
        } else {
            crate::sender::fresh_64_hex_identity()
        };
        (openai_bytes, 0, id, true)
    };
    let mut policy_in = shield_policy.clone();
    if route == DoorRoute::Local { policy_in.neural_pii = false; }
    // `check_blocked_secrets` already scanned the exact unmodified `openai_bytes`
    // under `shield_policy.block_secrets`; only re-scan if rewording mutated the payload.
    if input_already_secret_scanned { policy_in.block_secrets = false; }
    let (protected_bytes, masked_count, degraded_reason, map) = if !policy_in.is_active() {
        admitted.check(&state)?;
        (shield_input, 0, None, None)
    } else {
        // CDR-10: Offload synchronous neural PII detection onto `spawn_blocking` so Tokio workers never stall.
        let map_in = {
            let mut g = state.try_lock_inner()?;
            admitted.check_locked(&mut g)?;
            g.touch_redaction_map(&session_key).clone()
        };
        let neural = state.neural_pii.get().cloned();
        let protect_res = tokio::task::spawn_blocking(move || {
            let mut map = map_in;
            let res = PrivacyShield::protect_request_json_with_neural(&shield_input, &mut map, &policy_in, neural.as_deref());
            (res, map)
        }).await;
        match protect_res {
            Ok((Ok(p), updated_map)) => {
                let mut g = state.lock_inner();
                admitted.check_locked(&mut g)?;
                let map = shield_policy.mask_entities.then(|| updated_map.clone());
                *g.touch_redaction_map(&session_key) = updated_map;
                (p.data, p.masked_count, p.degraded_privacy_reason, map)
            }
            Ok((Err(PrivacyShieldError::SecretBlocked { kinds, message }), _)) => {
                return Err(secret_refused(&state, &admitted, model_label, endpoint, started, kinds, message));
            }
            Ok((Err(PrivacyShieldError::NeuralPiiUnavailable { message, .. }), _)) => {
                return Err(trace.block(DoorFailure::unavailable("neural_pii_unavailable", message.clone()), Some(message)));
            }
            Ok((Err(PrivacyShieldError::InvalidJson(m)), _)) => return Err(DoorFailure::bad_request("invalid_json", m)),
            Ok((Err(PrivacyShieldError::EncodeFailed(m)), _)) => return Err(DoorFailure::internal("shield_encode_failed", m)),
            Err(_) => return Err(DoorFailure::internal("shield_task_failed", "Privacy shield task failed.")),
        }
    };
    trace.reworded = reworded;
    trace.shielded = masked_count;
    let mut outbound_bytes = if boundless_base {
        // Keep the approved stream flag and usage options. The generic bridge rewrites them.
        let mut value: Value = serde_json::from_slice(&protected_bytes).map_err(|_| DoorFailure::invalid("Invalid request."))?;
        value["stream"] = json!(streaming);
        serde_json::to_vec(&value).map_err(|_| DoorFailure::invalid_upstream())?
    } else {
        asked::outbound(&protected_bytes, &model, admitted.text_replies_only)?
    };
    if let Some(expected_sha) = paranoid_expected_sha.as_deref()
        && let Err(reason) = cloak_core::verify_final_outbound_payload(
            &outbound_bytes, expected_sha, &shield_policy.private_terms, &shield_policy,
        )
    {
        return Err(trace.block(
            DoorFailure::unprocessable("paranoid_payload_rejected", reason),
            Some("Blocked Paranoid consultation payload.".into()),
        ));
    }
    let flag_on = |name, allow_yes| header_str(&headers, name)
        .is_some_and(|v| matches!(v, "1" | "true" | "on") || (allow_yes && v == "yes"));
    let eff_budget = header_str(&headers, "x-cloak-thinking-budget").and_then(|s| s.parse::<u32>().ok())
        .or(admitted.thinking_budget_tokens);
    let rep_guard = admitted.repetition_guard_enabled || flag_on("x-cloak-repetition-guard", false);
    if route == DoorRoute::Local {
        if admitted.lean_local_mode || flag_on("x-cloak-lean", true) {
            let pruned = cloak_core::prune_request_for_lean_local(&outbound_bytes, &[]);
            if pruned.estimated_tokens_saved > 0 { outbound_bytes = pruned.data_utf8.into_bytes(); }
        }
        if eff_budget.is_some() { outbound_bytes = cloak_core::apply_thinking_budget_to_request(&outbound_bytes, eff_budget).0; }
    }
    let reply_tools = ReplyTools::from_request(&outbound_bytes, admitted.text_replies_only, shield_policy.block_secrets);
    let header_task_id: Option<String> = header_str(&headers, "x-cloak-task-id").filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect());
    let tm_data_dir = header_task_id.as_ref().map(|_| state.taskmarket_data_dir());
    let input_bound = matches!(route, DoorRoute::Fluence | DoorRoute::OffRouter).then_some(outbound_bytes.len() as u64);
    let pricing = Pricing::for_request(&list, &model, input_bound);
    let mut holds = RequestHolds::new(
        &state, &admitted, header_task_id, tm_data_dir, (route == DoorRoute::Pearl).then(|| state.taskmarket_data_dir()),
    );
    if route == DoorRoute::Pearl
        && let Ok(snap) = cloak_core::parse_models_response(&list, state.config().pearl_residency, String::new(), String::new(), Utc::now())
        && let Ok(rec) = cloak_core::resolve_model_strict(&snap, &model)
        && let Ok(req_val) = serde_json::from_slice::<Value>(&outbound_bytes)
        && let Err(e) = cloak_core::validate_pearl_request_capabilities(rec, &req_val)
    {
        return Err(holds.reject_before_send(&trace, DoorFailure::unprocessable(e.code(), e.to_string()), None));
    }
    if route == DoorRoute::OrbioGateway
        && let Ok(gw_models) = cloak_core::parse_gateway_models(&list)
        && let Some(rec) = gw_models.iter().find(|m| m.id == model)
        && let Ok(req_val) = serde_json::from_slice::<Value>(&outbound_bytes)
        && let Err(e) = cloak_core::validate_gateway_request_against_model(rec, &req_val)
    {
        return Err(holds.reject_before_send(
            &trace,
            DoorFailure::unprocessable("orbio_gateway_invalid_request", e.to_string()),
            None,
        ));
    }
    if route == DoorRoute::Venice && pricing.is_none() {
        return Err(holds.reject_before_send(
            &trace,
            DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "venice_price_missing",
                format!("Venice catalog is missing valid USD pricing for '{model}'; blocked before sending."),
            ),
            None,
        ));
    }
    if route == DoorRoute::Gray
        && let Ok(req_val) = serde_json::from_slice::<Value>(&outbound_bytes)
        && let Err(err) = crate::providers::preflight_gray_chat_body(
            Some(&state.taskmarket_data_dir()),
            &req_val,
            state.config().gray_pin_ref.as_deref(),
            false,
        )
    {
        return Err(holds.reject_before_send(&trace, err, None));
    }
    if route == DoorRoute::Malibu
        && let Ok(req_val) = serde_json::from_slice::<Value>(&outbound_bytes)
        && let Err(err) = crate::providers::preflight_malibu_chat_model(
            Some(&state.taskmarket_data_dir()),
            &req_val,
        )
    {
        return Err(holds.reject_before_send(&trace, err, None));
    }
    let (held_micro_usd_est, boundless_checkout) = if route.uses_spend_ledger() {
        authorize_spend_ctx(SpendAuthCtx {
            state: &state, headers: &headers, cfg: &cfg, admitted: &admitted, trace: &trace, route, model: &model,
            pricing, boundless_base, reworded, mask_entities: shield_policy.mask_entities,
        }, &mut holds, &mut outbound_bytes).await?
    } else { (50_000, None) };
    // Re-check live effective SecurityProfile and offline state right before send for ALL callers.
    let live_cfg = state.config();
    if route.is_cloud() && live_cfg.offline_session_enforced {
        return Err(holds.reject_before_send(
            &trace,
            DoorFailure::security_profile_blocked("Cloud routes are disabled while Offline Session is enabled."),
            None,
        ));
    }
    if let Some(refusal) = live_cfg.effective_security_profile().route_refusal(route) {
        return Err(holds.reject_before_send(&trace, DoorFailure::security_profile_blocked(refusal), None));
    }
    if route == DoorRoute::OrbioIncognito && streaming {
        return Err(holds.reject_before_send(&trace, DoorFailure::unprocessable(
            "capability_unsupported",
            "Orbio Incognito does not support streaming (`stream: true`). Select Orbio Gateway explicitly for streaming.",
        ), None));
    }
    if let Err(e) = holds.reserve_pearl(held_micro_usd_est, masked_count) {
        return Err(holds.reject_before_send(&trace, e, None));
    }
    let revision = match admitted.observe(&state) {
        Ok(rx) => rx.or_else(|| admitted.guest_replies.clone()),
        Err(err) => return Err(holds.reject_before_send(&trace, err, None)),
    };
    let paid = if let Some(review) = boundless_checkout {
        let amount = review.amount();
        match state.submit_boundless(review).await {
            Ok(answer) => { holds.settle_boundless(amount); Some(answer) }
            Err(err) => {
                holds.finalize_unsettled(err.code != "boundless_payment_pending", true, false);
                return Err(trace.err(err));
            }
        }
    } else { None };
    let is_streaming_compat = streaming
        && matches!(wire, WireFormat::ChatCompletions)
        && (matches!(route, DoorRoute::Local | DoorRoute::Near | DoorRoute::Venice | DoorRoute::Surplus | DoorRoute::BoundlessX402)
            || crate::cloud::CompositeUpstreamAdapter::is_compat_route(route));
    holds.mark_pearl_sent();
    if is_streaming_compat {
        let stream = match paid {
            Some(answer) => answer.stream(&model, map),
            None => admitted.dispatch(
                &state, route, state.upstream.complete_stream_reserved(route, outbound_bytes, &identity, map, held_micro_usd_est),
            ).await,
        };
        let rx = match stream {
            Ok(rx) => rx,
            Err(err) => return Err(holds.handle_dispatch_err(&trace, &model, &session_key, err, "Door Pearl stream error").await),
        };
        return Ok(spawn_streaming_inner(StreamSetup {
            state, admitted, trace, holds, rx, revision, model, session_key, pricing,
            economy_decision, reply_tools, degraded: degraded_reason.is_some(),
        }));
    }
    let completion = match paid {
        Some(answer) => answer.whole(&model).await,
        None => admitted.dispatch(
            &state, route, state.upstream.complete_reserved(route, outbound_bytes, &identity, held_micro_usd_est),
        ).await,
    };
    let mut raw_completion = match completion {
        Ok(b) => b,
        Err(err) => return Err(holds.handle_dispatch_err(&trace, &model, &session_key, err, "Door Pearl error").await),
    };
    if route == DoorRoute::Local && !strict_project_agent && !reply_tools.names.is_empty() {
        let healed = cloak_core::heal_local_completion_tool_calls(&raw_completion, &reply_tools.names, shield_policy.block_secrets);
        if healed.healed_count > 0 || healed.stripped_markup_count > 0 { raw_completion = healed.data_utf8.into_bytes(); }
    }
    if route == DoorRoute::Local && rep_guard { raw_completion = cloak_core::guard_completion_json_loops(&raw_completion).0; }
    let (parsed_usage, refusal) = {
        let reply = serde_json::from_slice::<Value>(&raw_completion).unwrap_or(Value::Null);
        let usage = reply.get("usage").and_then(cloak_core::NormalizedTokenUsage::from_usage_value);
        (usage, reply_tools.choice_refusal(&reply["choices"][0]))
    };
    let charge = holds.reservation_id.is_some().then(|| hold::charge_detailed(&raw_completion, pricing, route));
    let answered = if route == DoorRoute::Venice && names_other_model(&raw_completion, &model) {
        Err(venice_other_model())
    } else {
        let (final_openai, restored) = match map {
            Some(m) => PrivacyShield::restore_completion_json(&raw_completion, &m),
            None => (raw_completion, 0),
        };
        let shaped = match wire {
            WireFormat::Anthropic => AnthropicBridge::translate_response(&final_openai, &requested_model, streaming),
            WireFormat::Responses => ResponsesBridge::translate_response_with_tools(
                &final_openai,
                &requested_model,
                streaming,
                response_tools.as_ref(),
            ),
            WireFormat::Completions => translate_legacy_completions_response(&final_openai, &requested_model, streaming),
            WireFormat::ChatCompletions => asked::answer(final_openai, streaming),
        };
        shaped.map(|(ct, b)| (ct, b, restored))
    };
    match answered {
        Ok((content_type, response_body, restored_count)) => {
            let p_cost = charge.and_then(|outcome| holds.settle_charge(outcome, true));
            let pearl_note = format!("Connected App ({}) completed via Pearl", admitted.name);
            holds.settle_pearl(&model, PearlOutcome::completed(None, None, parsed_usage.as_ref(), p_cost, &pearl_note));
            state.record_outcome(route, Some(&model), None, false);
            admitted.check(&state)?;
            // The provider finished even when delivery to the client is withheld.
            if let Some(reason) = refusal { return Err(trace.withheld(reason, parsed_usage.as_ref())); }
            let deg = if degraded_reason.is_some() { " [regex-only fallback]" } else { "" };
            let cache_note = format_cache_note(parsed_usage.as_ref());
            let summary = format!(
                "Answered via {} ({reworded} reworded, {masked_count} masked, {restored_count} restored){cache_note}{deg}.",
                route.provider_name(),
            );
            let activity_id = trace.log_answered(restored_count, summary, parsed_usage.as_ref());
            let mut resp = ok_response(content_type, response_body);
            if delegated {
                resp.extensions_mut().insert(AppSelection { activity_id, route, model });
            }
            if let Some(pct) = parsed_usage.as_ref().and_then(cloak_core::NormalizedTokenUsage::cache_hit_percent)
                && let Ok(hv) = HeaderValue::from_str(&pct.to_string())
            {
                resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-cloak-prompt-cache-hit-pct"), hv);
            }
            apply_cloak_response_headers(resp.headers_mut(), economy_decision.as_ref(), degraded_reason.is_some());
            Ok(resp)
        }
        Err(err) => {
            holds.finalize_unsettled(false, false, false);
            let pearl_note = format!("Connected App ({}) Pearl response error: {}", admitted.name, err.message);
            holds.settle_pearl(&model, PearlOutcome::failed(parsed_usage.as_ref(), false, &pearl_note));
            Err(trace.err(err))
        }
    }
}

struct SpendAuthCtx<'a> {
    state: &'a DoorState, headers: &'a HeaderMap, cfg: &'a CloakConfig, admitted: &'a AdmittedApp,
    trace: &'a ReqTrace, route: DoorRoute, model: &'a str, pricing: Option<Pricing>,
    boundless_base: bool, reworded: usize, mask_entities: bool,
}

async fn authorize_spend_ctx(
    ctx: SpendAuthCtx<'_>, holds: &mut RequestHolds, outbound_bytes: &mut Vec<u8>,
) -> Result<(u64, Option<boundless::Reviewed>), DoorFailure> {
    let perm_rem = ctx.admitted.app_id()
        .and_then(|id| ctx.state.context_backend.get().and_then(|b| b.active_inference_budget_remaining_micro_usd(id)));
    if perm_rem == Some(0) {
        return Err(holds.reject_before_send(ctx.trace, DoorFailure::forbidden(
            "permission_budget_exhausted", "This app's temporary permission inference budget has been exhausted.",
        ), None));
    }
    let task_margin_rem = match (holds.header_task_id.as_deref(), holds.tm_data_dir.as_deref()) {
        (Some(tid), Some(dir)) => cloak_core::check_task_margin_budget(dir, tid, 1).map(|c| (c.allowed, c.remaining_micro_usd, c.reason)),
        _ => None,
    };
    if let Some((false, _, reason)) = task_margin_rem {
        let msg = reason.unwrap_or_else(|| "Taskmarket worker margin cap reached; switch to Local AI ($0).".into());
        return Err(holds.reject_before_send(
            ctx.trace, DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", msg), None,
        ));
    }
    let tm_rem = task_margin_rem.as_ref().map(|(_, rem, _)| *rem);
    if ctx.boundless_base {
        let app_cap = spend_cap(&ctx.state.spend_snapshot(), &ctx.cfg.spend_policy, ctx.admitted);
        let cap = [app_cap, perm_rem, tm_rem].into_iter().flatten().min();
        let attempt = header_str(ctx.headers, "idempotency-key").filter(|k| !k.is_empty())
            .map(str::to_owned).unwrap_or_else(|| Uuid::new_v4().to_string());
        let review = ctx.state.review_boundless(outbound_bytes, ctx.model, attempt, Some(ctx.admitted), ctx.pricing, cap)
            .await.map_err(|e| holds.reject_before_send(ctx.trace, e, None))?;
        let amount = review.amount();
        holds.reserve_task_margin(amount, "Task budget exceeded.").map_err(|e| holds.reject_before_send(ctx.trace, e, None))?;
        holds.reserve_permission(amount).map_err(|e| holds.reject_before_send(ctx.trace, e, None))?;
        return Ok((50_000, Some(review)));
    }
    let (decision, held_micro_usd) = {
        let mut g = ctx.state.try_lock_inner()?;
        let (funding_kind, network, provider, asset) = billing_meta(ctx.route, g.config.venice_pays);
        let policy = g.config.spend_policy.clone();
        let base_cap = spend_cap(&g.spend_ledger.snapshot(Utc::now()), &policy, ctx.admitted);
        let cap = [base_cap, perm_rem, tm_rem].into_iter().flatten().min();
        let (capped, hold) = hold::plan(std::mem::take(outbound_bytes), ctx.pricing, cap);
        *outbound_bytes = capped;
        if perm_rem.is_some_and(|rem| hold > rem) {
            drop(g);
            return Err(holds.reject_before_send(ctx.trace, DoorFailure::forbidden(
                "permission_budget_exhausted", "This request exceeds the remaining temporary permission inference budget.",
            ), None));
        }
        if let Err(e) = holds.reserve_task_margin(hold, "Taskmarket worker margin cap exceeded.") {
            drop(g);
            return Err(holds.reject_before_send(ctx.trace, e, None));
        }
        let leaves_label = match (ctx.route.rewords() && ctx.reworded > 0, ctx.mask_entities) {
            (true, true) => "Rewritten & alias-shielded prompt", (true, false) => "Rewritten prompt only",
            (false, true) => "Original prompt (alias-shielded, not rewritten)", (false, false) => "Original prompt (not rewritten)",
        };
        let quote = SpendQuote {
            idempotency_key: Uuid::new_v4().to_string(), app_id: ctx.admitted.app_id(),
            service: if ctx.admitted.agent { ctx.admitted.name.clone() } else { format!("Connected App · {}", ctx.admitted.name) },
            provider: provider.into(), recipient: None,
            network, expected_chain_id: network.map(|n| n.chain_id()), funding_kind, asset: asset.into(),
            max_micro_usd: hold, leaves_this_device: leaves_label.into(),
        };
        let dec = g.spend_ledger.authorize(
            &quote, &policy, ctx.admitted.app_daily_limit, ctx.admitted.app_monthly_limit,
            ctx.admitted.app_per_call_limit, Utc::now(),
        );
        (dec, hold)
    };
    match decision {
        SpendDecision::Approved { reservation_id: id } => {
            holds.reservation_id = Some(id);
            holds.reserve_permission(held_micro_usd).map_err(|e| holds.reject_before_send(ctx.trace, e, None))?;
            Ok((held_micro_usd.max(1), None))
        }
        SpendDecision::IdempotentReplay { .. } => {
            holds.finalize_unsettled(true, false, false);
            Err(DoorFailure::conflict("duplicate_request", "This payment authorization was already settled."))
        }
        SpendDecision::Rejected(rej) => {
            let code = rej.door_error_code();
            let err = DoorFailure::from_u16(rej.door_http_status(), StatusCode::PAYMENT_REQUIRED, code, rej.to_string());
            Err(holds.reject_before_send(ctx.trace, err, Some(format!("SpendGuard rejected request ({code})."))))
        }
    }
}

struct StreamSetup {
    reply_tools: ReplyTools,
    state: DoorState, admitted: AdmittedApp, trace: ReqTrace, holds: RequestHolds,
    rx: mpsc::Receiver<StreamEvent>, revision: Option<watch::Receiver<Uuid>>, model: String,
    session_key: SessionKey, pricing: Option<Pricing>, economy_decision: Option<cloak_core::EconomyRouteDecision>, degraded: bool,
}

fn spawn_streaming_inner(setup: StreamSetup) -> Response {
    let StreamSetup {
        state, admitted, trace, mut holds, mut rx, revision, model, session_key, pricing, economy_decision, reply_tools, degraded,
    } = setup;
    let route = trace.route;
    let (tx, body_rx) = mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(32);
    let registration = admitted.revision.map(|rev| (admitted.id, rev));
    let st = state.clone();
    tokio::spawn(async move {
        let shutdown = wait_for_shutdown(st.shutdown.clone());
        tokio::pin!(shutdown);
        let (mut cancelled, mut settled, mut saw_output, mut uncharged_err, mut client_disconnected) = (false, false, false, false, false);
        let (mut p_host, mut p_req_id, mut p_usage): (Option<String>, Option<String>, Option<cloak_core::NormalizedTokenUsage>) =
            (None, None, None);
        while let Some(mut ev) = tokio::select! {
            biased;
            () = &mut shutdown => { client_disconnected = true; None }
            _ = tx.closed(), if matches!(route, DoorRoute::Local | DoorRoute::Near | DoorRoute::Venice) => {
                client_disconnected = true;
                None
            }
            event = rx.recv() => event,
        } {
            match &ev {
                // Keep partial arguments internal until the entire batch has finished.
                StreamEvent::Started { upstream_request_id, served_host, .. } => {
                    if !served_host.is_empty() { p_host = Some(served_host.clone()); }
                    if upstream_request_id.is_some() { p_req_id = upstream_request_id.clone(); }
                }
                StreamEvent::Cancelled { .. } => { cancelled = true; }
                StreamEvent::ToolCallDelta { .. } => { saw_output = true; continue; }
                StreamEvent::TextDelta { .. } | StreamEvent::ReasoningDelta { .. } => { saw_output = true; }
                StreamEvent::UsageUpdate { usage, .. } => { p_usage = Some(usage.clone()); }
                StreamEvent::Failed { code, .. } => {
                    if route != DoorRoute::BoundlessX402 && !saw_output && hold::is_uncharged_stream_error_code(code) {
                        uncharged_err = true;
                    }
                    let uncertain = is_accepted_paid_work_uncertain(code, holds.reservation_id.is_some());
                    st.record_outcome(route, Some(&model), Some(code), uncertain);
                    if leaves_tor_circuit_in_doubt(code) { st.rotate_identity(&session_key).await; }
                }
                _ => {}
            }
            if let StreamEvent::Completed { ref usage, cost, ref tool_calls, .. } = ev {
                if let Some(u) = usage { p_usage = Some(u.clone()); }
                let p_cost = if holds.reservation_id.is_some() {
                    let outcome = if let Some(vc) = cost && let Some(compute_micro_usd) = vc.total_compute_micro_usd() {
                        hold::ChargeOutcome::Reported {
                            compute_micro_usd, diem_micro_usd: vc.diem_micro_units(), usd_micro_usd: vc.usd_micro_units(),
                        }
                    } else {
                        let synth = serde_json::to_vec(&json!({
                            "usage": usage.as_ref().map(|u| json!({
                                "prompt_tokens": u.prompt_tokens, "completion_tokens": u.completion_tokens
                            }))
                        })).unwrap_or_default();
                        hold::charge_detailed(&synth, pricing, route)
                    };
                    holds.settle_charge(outcome, false)
                } else { None };
                let pearl_note = format!("Connected App ({}) streamed via Pearl", admitted.name);
                holds.settle_pearl(&model, PearlOutcome::completed(
                    p_host.as_deref(), p_req_id.as_deref(), p_usage.as_ref(), p_cost, &pearl_note,
                ));
                st.record_outcome(route, Some(&model), None, false);
                if let Some(reason) = reply_tools.refusal(tool_calls) {
                    ev = crate::provider_stream::failure_to_stream_event(&trace.withheld(reason, p_usage.as_ref()));
                } else {
                    let cache_note = format_cache_note(usage.as_ref());
                    let summary = format!("Streamed via {} ({} masked){cache_note}.", route.provider_name(), trace.shielded);
                    trace.log_answered(0, summary, usage.as_ref());
                }
                settled = true;
            }
            if let Some(frame) = crate::provider_stream::encode_gateway_frame(&model, &ev) {
                client_disconnected = tokio::select! {
                    biased;
                    () = &mut shutdown => true,
                    result = tx.send(Ok(bytes::Bytes::from(frame))) => result.is_err(),
                };
                if client_disconnected { break; }
            }
            if matches!(ev, StreamEvent::Completed { .. } | StreamEvent::Cancelled { .. } | StreamEvent::Failed { .. }) { break; }
        }
        if !settled {
            holds.finalize_unsettled(uncharged_err, true, true);
            let p_status = if client_disconnected { "client_stopped" } else if saw_output { "partial_stream" } else { "failed" };
            let pearl_note = format!("Connected App ({}) Pearl stream {p_status}", admitted.name);
            holds.settle_pearl(&model, PearlOutcome {
                host: p_host.as_deref(), req_id: p_req_id.as_deref(), usage: p_usage.as_ref(), cost: None,
                status: p_status, partial: saw_output && !client_disconnected, stopped: client_disconnected,
                pre_charge: uncharged_err, summary: &pearl_note,
            });
            // SM-02: Always record an ActivityEntryDto on non-completed streams (client stop / partial stream).
            let charge_note = if uncharged_err { "released" } else { "upstream charge ambiguous" };
            let (stage, err_code, summary) = if route == DoorRoute::Local && (cancelled || client_disconnected) {
                let msg = if client_disconnected { "The app stopped reading the local reply." } else { "The local reply was stopped." };
                ("cancelled", "client_stream_stopped", msg.into())
            } else if route == DoorRoute::Local && saw_output {
                ("error", "partial_stream", "The local reply ended early.".into())
            } else if client_disconnected {
                ("cancelled", "client_stream_stopped", format!("Client stream stopped on {} ({charge_note}).", route.provider_name()))
            } else if saw_output {
                ("error", "partial_stream", format!("Partial stream ended early on {} ({charge_note}).", route.provider_name()))
            } else {
                ("error", "stream_failed", format!("Stream failed on {}.", route.provider_name()))
            };
            let fail = DoorFailure::bad_gateway(err_code, summary.clone());
            trace.log_stage(stage, &fail, Vec::new(), summary, p_usage.as_ref());
        }
    });
    struct RxStream {
        frames: mpsc::Receiver<Result<bytes::Bytes, std::io::Error>>,
        revoked: Option<BoxFuture<'static, ()>>,
        registration: Option<(Uuid, Uuid)>,
        state: DoorState,
    }
    impl futures_core::Stream for RxStream {
        type Item = Result<bytes::Bytes, std::io::Error>;
        fn poll_next(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
            use std::task::{Poll, ready};
            // Keep the subscription pending even while the upstream is silent.
            if self.revoked.as_mut().is_some_and(|signal| signal.as_mut().poll(cx).is_ready()) {
                self.frames.close();
                return Poll::Ready(None);
            }
            let Some(frame) = ready!(self.frames.poll_recv(cx)) else { return Poll::Ready(None); };
            // An external edit may have no in-process sender. Check at release, after buffering.
            if let Some((id, epoch)) = self.registration && self.state.check_registration(id, epoch).is_err() {
                self.frames.close();
                return Poll::Ready(None);
            }
            Poll::Ready(Some(frame))
        }
    }
    let stream = RxStream {
        frames: body_rx,
        revoked: revision.map(|mut rx| -> BoxFuture<'static, ()> { Box::pin(async move { let _ = rx.changed().await; }) }),
        registration, state,
    };
    let mut resp = Response::new(Body::from_stream(stream));
    apply_no_store_headers(resp.headers_mut(), "text/event-stream; charset=utf-8");
    apply_cloak_response_headers(resp.headers_mut(), economy_decision.as_ref(), degraded);
    resp
}

struct PearlOutcome<'a> {
    host: Option<&'a str>, req_id: Option<&'a str>, usage: Option<&'a cloak_core::NormalizedTokenUsage>,
    cost: Option<u64>, status: &'a str, partial: bool, stopped: bool, pre_charge: bool, summary: &'a str,
}

impl<'a> PearlOutcome<'a> {
    fn completed(
        host: Option<&'a str>, req_id: Option<&'a str>, usage: Option<&'a cloak_core::NormalizedTokenUsage>,
        cost: Option<u64>, summary: &'a str,
    ) -> Self {
        Self { host, req_id, usage, cost, status: "completed", partial: false, stopped: false, pre_charge: false, summary }
    }
    fn failed(usage: Option<&'a cloak_core::NormalizedTokenUsage>, pre_charge: bool, summary: &'a str) -> Self {
        Self { host: None, req_id: None, usage, cost: None, status: "failed", partial: false, stopped: false, pre_charge, summary }
    }
}

impl DoorState {
    /// Native Chat and the built-in agent use the same live spending policy and ledger
    /// as Connected Apps. No app pass, request body or wallet key is stored in the hold.
    pub async fn reserve_native_inference(
        &self, route: DoorRoute, origin: &'static str, model: &str, body: &mut Vec<u8>, cap: Option<u64>,
    ) -> Result<(RequestHolds, u64), DoorFailure> {
        // No network lookup before admission. Use the same fallback as a missing catalog rate.
        let pricing = self.cached_models(route).and_then(|list| Pricing::for_request(&list, model, None));
        let mut caller = AdmittedApp::agent(Uuid::nil(), origin, route);
        caller.app_per_call_limit = cap;
        let cfg = self.config();
        let mut trace = ReqTrace::new(self, &caller, "/v1/chat/completions", Instant::now());
        trace.model = Some(model.into());
        let mut holds = RequestHolds::new(self, &caller, None, None, None);
        holds.native_pricing = pricing;
        let (amount, _) = authorize_spend_ctx(SpendAuthCtx {
            state: self, headers: &HeaderMap::new(), cfg: &cfg, admitted: &caller, trace: &trace, route, model,
            pricing, boundless_base: false, reworded: 0, mask_entities: cfg.firewall_snapshot.mask_entities,
        }, &mut holds, body).await?;
        Ok((holds, amount))
    }
}

pub struct RequestHolds {
    native_pricing: Option<Pricing>,
    state: DoorState, app_id: Option<Uuid>, app_name: String, header_task_id: Option<String>,
    tm_data_dir: Option<PathBuf>, reservation_id: Option<Uuid>, perm_hold: Option<(Arc<dyn ContextBackend>, Uuid)>,
    margin_hold: Option<(PathBuf, String, u64)>, pearl_dir: Option<PathBuf>,
    pearl_guard: Option<cloak_core::PearlReservationGuard>,
}

impl RequestHolds {
    pub fn release_before_dispatch(mut self) {
        self.finalize_unsettled(true, false, false);
    }

    pub fn finish_native_error(mut self, error: &DoorFailure) -> bool {
        // A provider response or a cancelled read alone cannot rule out a signed payment.
        let released = matches!(error.code, "sender_no_turn" | "sender_spawn_failed" | "sender_boot_failed");
        self.finalize_unsettled(released, true, !released);
        released
    }

    pub fn finish_native_reply(mut self, route: DoorRoute, body: &[u8]) -> Option<u64> {
        self.settle_charge(hold::charge_detailed(body, self.native_pricing, route), false)
    }

    fn new(
        state: &DoorState, admitted: &AdmittedApp, header_task_id: Option<String>,
        tm_data_dir: Option<PathBuf>, pearl_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            native_pricing: None,
            state: state.clone(), app_id: admitted.app_id(), app_name: admitted.name.clone(),
            header_task_id, tm_data_dir, reservation_id: None, perm_hold: None, margin_hold: None, pearl_dir, pearl_guard: None,
        }
    }
    fn reserve_task_margin(&mut self, amount: u64, fallback_msg: &str) -> Result<(), DoorFailure> {
        if let (Some(tid), Some(dir)) = (self.header_task_id.as_deref(), self.tm_data_dir.as_deref())
            && let Some(chk) = cloak_core::reserve_task_margin_budget(dir, tid, amount)
        {
            if !chk.allowed {
                let msg = chk.reason.unwrap_or_else(|| fallback_msg.into());
                return Err(DoorFailure::new(StatusCode::PAYMENT_REQUIRED, "task_margin_budget_exhausted", msg));
            }
            self.margin_hold = Some((dir.to_path_buf(), tid.to_string(), amount));
        }
        Ok(())
    }
    fn reserve_permission(&mut self, amount: u64) -> Result<(), DoorFailure> {
        if let (Some(app_id), Some(backend)) = (self.app_id, self.state.context_backend.get()) {
            match backend.reserve_inference_budget(app_id, amount) {
                Ok(Some(id)) => self.perm_hold = Some((Arc::clone(backend), id)),
                Ok(None) => {}
                Err(msg) => return Err(DoorFailure::forbidden("permission_budget_exhausted", msg)),
            }
        }
        Ok(())
    }
    fn reserve_pearl(&mut self, amount: u64, masked_count: usize) -> Result<(), DoorFailure> {
        if let Some(ref pdir) = self.pearl_dir {
            let mut g = cloak_core::PearlReservationGuard::reserve(pdir, amount).map_err(|e| {
                DoorFailure::from_u16(e.http_status(), StatusCode::PAYMENT_REQUIRED, e.code(), e.to_string())
            })?;
            g.set_privacy_masked_count(masked_count.min(u32::MAX as usize) as u32);
            self.pearl_guard = Some(g);
        }
        Ok(())
    }
    fn mark_pearl_sent(&mut self) { if let Some(ref mut g) = self.pearl_guard { g.mark_sent(); } }
    fn settle_boundless(&mut self, amount: u64) {
        if let Some((b, id)) = self.perm_hold.take() { b.settle_inference_budget_hold(id, amount); }
        if let Some((d, tid, held)) = self.margin_hold.take() {
            cloak_core::settle_task_margin_reservation(&d, &tid, held, amount, Some(&self.app_name));
        }
    }
    fn finalize_unsettled(&mut self, release: bool, failed: bool, unknown_source: bool) {
        if let Some(id) = self.reservation_id.take() {
            let mut g = self.state.lock_inner();
            if release { g.spend_ledger.release(id, failed); }
            else if unknown_source { g.spend_ledger.mark_ambiguous_with_source(id, SpendCostSource::Unknown); }
            else { g.spend_ledger.mark_ambiguous(id); }
        }
        if let Some((b, id)) = self.perm_hold.take() {
            if release { b.release_inference_budget_hold(id); } else { b.charge_ambiguous_inference_budget_hold(id); }
        }
        if let Some((d, tid, held)) = self.margin_hold.take() {
            cloak_core::settle_task_margin_reservation(&d, &tid, held, if release { 0 } else { held }, None);
        }
    }
    fn reject_before_send(&mut self, trace: &ReqTrace, err: DoorFailure, note: Option<String>) -> DoorFailure {
        self.finalize_unsettled(true, false, false);
        trace.block(err, note)
    }
    async fn handle_dispatch_err(
        &mut self, trace: &ReqTrace, model: &str, session_key: &SessionKey, err: DoorFailure, pearl_prefix: &str,
    ) -> DoorFailure {
        if err.code == APP_DISPATCH_REVOKED { return self.reject_before_send(trace, err, None); }
        let note = format!("{pearl_prefix} ({}): {}", err.code, err.message);
        self.settle_pearl(model, PearlOutcome::failed(None, hold::nothing_charged(&err), &note));
        let has_res = self.reservation_id.is_some();
        self.finalize_unsettled(hold::nothing_charged(&err), true, false);
        self.state.record_outcome(trace.route, Some(model), Some(err.code), is_accepted_paid_work_uncertain(err.code, has_res));
        let cancelled = trace.route == DoorRoute::Local && err.code == "app_request_cancelled";
        let (stage, summary) = if cancelled {
            ("cancelled", err.message.clone())
        } else { ("error", format!("Upstream error ({}).", err.code)) };
        if leaves_tor_circuit_in_doubt(err.code) { self.state.rotate_identity(session_key).await; }
        trace.fail(stage, err, Some(summary))
    }
    fn settle_charge(&mut self, outcome: hold::ChargeOutcome, record_fallback_app_spend: bool) -> Option<u64> {
        let res_id = self.reservation_id.take()?;
        let (settled, is_unknown) = {
            let mut g = self.state.lock_inner();
            match outcome {
                hold::ChargeOutcome::Reported { compute_micro_usd, diem_micro_usd, usd_micro_usd } => {
                    g.spend_ledger.settle_detailed(
                        res_id, compute_micro_usd, None, None, Some(SpendCostSource::Reported), diem_micro_usd, usd_micro_usd,
                    );
                    (compute_micro_usd, false)
                }
                hold::ChargeOutcome::Estimated { compute_micro_usd } => {
                    g.spend_ledger.settle_detailed(
                        res_id, compute_micro_usd, None, None, Some(SpendCostSource::Estimated), None, None,
                    );
                    (compute_micro_usd, false)
                }
                hold::ChargeOutcome::Unknown => {
                    g.spend_ledger.mark_ambiguous_with_source(res_id, SpendCostSource::Unknown);
                    (0, true)
                }
            }
        };
        if let Some((backend, id)) = self.perm_hold.take() {
            if is_unknown { backend.charge_ambiguous_inference_budget_hold(id); }
            else { backend.settle_inference_budget_hold(id, settled); }
        } else if record_fallback_app_spend && settled > 0
            && let (Some(app_id), Some(b)) = (self.app_id, self.state.context_backend.get())
        {
            b.record_inference_spend(app_id, settled);
        }
        if let Some((dir, tid, held)) = self.margin_hold.take() {
            let (spent, app) = if is_unknown { (held, None) } else { (settled, Some(self.app_name.as_str())) };
            cloak_core::settle_task_margin_reservation(&dir, &tid, held, spent, app);
        } else if settled > 0 && let (Some(tid), Some(dir)) = (self.header_task_id.as_deref(), self.tm_data_dir.as_deref()) {
            cloak_core::record_task_cloud_spend(dir, tid, settled, Some(&self.app_name));
        }
        (!is_unknown && settled > 0).then_some(settled)
    }
    fn settle_pearl(&mut self, model_id: &str, o: PearlOutcome<'_>) {
        let (Some(pdir), Some(mut active)) = (&self.pearl_dir, self.pearl_guard.take()) else { return; };
        if o.pre_charge { let _ = active.release_pre_charge(); return; }
        let st = cloak_core::load_pearl_state(pdir);
        let fallback_host = st.profile.resolved_base_url().ok()
            .and_then(|u| reqwest::Url::parse(&u).ok().and_then(|p| p.host_str().map(str::to_string)))
            .unwrap_or_else(|| "inference.pearlresearch.ai".into());
        let endpoint_host = o.host.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback_host.as_str());
        let receipt = cloak_core::PearlUsageReceipt::new_redacted(&st.profile, cloak_core::PearlReceiptInput {
            endpoint_host, model_id, upstream_request_id: o.req_id, usage: o.usage, estimated_micro_usd: o.cost,
            status: o.status, partial_stream: o.partial, client_stopped: o.stopped, raw_summary: o.summary, ..Default::default()
        });
        let _ = active.settle_with_receipt(receipt);
    }
}

impl Drop for RequestHolds {
    fn drop(&mut self) {
        if let Some(id) = self.reservation_id.take() && let Ok(mut g) = self.state.inner.lock() {
            g.spend_ledger.mark_ambiguous(id);
        }
        if let Some((backend, id)) = self.perm_hold.take() { backend.charge_ambiguous_inference_budget_hold(id); }
        if let Some((dir, tid, held)) = self.margin_hold.take() {
            cloak_core::settle_task_margin_reservation(&dir, &tid, held, 0, None);
        }
    }
}

fn translate_legacy_completions_response(completion: &[u8], requested_model: &str, streaming: bool) -> Result<(&'static str, Vec<u8>), DoorFailure> {
    let root: Value = serde_json::from_slice(completion).map_err(|_| DoorFailure::invalid_upstream())?;
    let first = root.get("choices").and_then(Value::as_array).and_then(|c| c.first());
    let text = first.and_then(|c| c.pointer("/message/content").or_else(|| c.get("text"))).and_then(Value::as_str).unwrap_or("");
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

fn format_cache_note(usage: Option<&cloak_core::NormalizedTokenUsage>) -> String {
    usage.and_then(|u| u.cached_prompt_tokens.filter(|&c| c > 0).map(|c| {
        u.cache_hit_percent().map_or_else(|| format!(" · {c} cached"), |p| format!(" · {c} cached ({p}%)"))
    })).unwrap_or_default()
}

fn apply_cloak_response_headers(h: &mut HeaderMap, economy_decision: Option<&cloak_core::EconomyRouteDecision>, degraded: bool) {
    if let Some(dec) = economy_decision {
        h.insert(axum::http::header::HeaderName::from_static("x-cloak-economy-decision"), HeaderValue::from_static(dec.decision.header_value()));
        if let Ok(hv) = HeaderValue::from_str(&dec.reason) {
            h.insert(axum::http::header::HeaderName::from_static("x-cloak-economy-reason"), hv);
        }
    }
    if degraded {
        h.insert(axum::http::header::HeaderName::from_static("x-cloak-privacy-mode"), HeaderValue::from_static("degraded-regex-only"));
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
    state: &DoorState, admitted: &AdmittedApp, model: &str, endpoint: &'static str, started: Instant, payloads: &[&[u8]],
) -> Option<DoorFailure> {
    let mut kinds: Vec<String> = payloads.iter().flat_map(|b| PrivacyShield::scan_request_json_for_secrets(b)).map(|f| f.kind).collect();
    kinds.sort();
    kinds.dedup();
    if kinds.is_empty() { return None; }
    let msg = PrivacyShield::secret_blocked_message(&kinds);
    Some(secret_refused(state, admitted, model.into(), endpoint, started, kinds, msg))
}

fn secret_refused(
    state: &DoorState, admitted: &AdmittedApp, model: String, endpoint: &'static str,
    started: Instant, kinds: Vec<String>, message: String,
) -> DoorFailure {
    let err = DoorFailure::secret_blocked(message);
    let summary = format!("Private Data Mask blocked: {}.", kinds.join(", "));
    let mut trace = ReqTrace::new(state, admitted, endpoint, started);
    trace.model = Some(model);
    trace.log_stage("blocked", &err, kinds, summary, None);
    err
}

#[cfg(test)]
#[path = "tests/server.rs"]
mod tests;
