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
use crate::error::DoorFailure;
use crate::failover::ProviderHealth;
use crate::hold::{self, Pricing};
use crate::local_server::{LocalLoopbackClient, LocalServerError, is_loopback_url};
use crate::rewrite::RewriteStop;

/// Hard maximum request body size (`8 MiB`), matching `HTTP.swift`.
pub const MAX_REQUEST_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum in-memory redacted activity receipts kept in the ring buffer.
pub const MAX_ACTIVITY_ENTRIES: usize = 200;
/// How long an outside provider's model list is reused (`Door.swift` `modelsCacheTTL`).
const MODELS_CACHE_TTL: Duration = Duration::from_secs(60);
/// Boundless's model when Chat has no pick saved (`Wallet.defaultModel` on the Mac).
const BOUNDLESS_DEFAULT_MODEL: &str = "deepseek/deepseek-v4-flash-0731";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Rewords one message's texts on this device, in one call to the rewording model, or answers
/// the refusal the app gets, with nothing sent (`Door.reword`, which the Mac's app hands its
/// door).
pub type Reworder =
    Arc<dyn Fn(Vec<String>) -> BoxFuture<'static, Result<Vec<String>, DoorFailure>> + Send + Sync>;

/// Clean async upstream seam supporting loopback local servers (`Ollama` / `LM Studio` /
/// `llama-server`), cloud adapters, and deterministic in-memory test doubles.
pub trait UpstreamAdapter: Send + Sync {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
    /// Sends `openai_body` on `route` as the Tor identity `identity`: the conversation's for
    /// Venice, Boundless and zkAPI, and "local" or "near", which no transport uses, for Local
    /// AI and NEAR (`Ready.identity`, `Door.swift:1726`).
    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>>;
}

/// Default upstream adapter routing `DoorRoute::Local` strictly to a validated loopback server.
/// Rejects non-loopback local server URLs fail-closed.
pub struct LoopbackUpstreamAdapter {
    local_server_url: Mutex<Option<String>>,
}

impl LoopbackUpstreamAdapter {
    pub fn new(local_server_url: Option<String>) -> Result<Self, LocalServerError> {
        if let Some(ref url) = local_server_url
            && !is_loopback_url(url)
        {
            return Err(LocalServerError::NonLoopbackRejected(url.clone()));
        }
        Ok(Self {
            local_server_url: Mutex::new(local_server_url),
        })
    }

    pub fn set_local_server_url(&self, url: Option<String>) -> Result<(), LocalServerError> {
        if let Some(ref u) = url
            && !is_loopback_url(u)
        {
            return Err(LocalServerError::NonLoopbackRejected(u.clone()));
        }
        if let Ok(mut guard) = self.local_server_url.lock() {
            *guard = url;
        }
        Ok(())
    }

    fn local_client(&self) -> Result<LocalLoopbackClient, DoorFailure> {
        let configured = self
            .local_server_url
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let Some(url) = configured else {
            return Err(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "local_unavailable",
                "No local loopback AI server is configured (configure Ollama, LM Studio, or llama-server on 127.0.0.1).",
            ));
        };
        LocalLoopbackClient::new(url).map_err(|err| match err {
            LocalServerError::NonLoopbackRejected(bad) => DoorFailure::new(
                StatusCode::FORBIDDEN,
                "non_loopback_rejected",
                format!("Refused non-loopback local server address '{bad}'."),
            ),
            other => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "local_unavailable",
                other.to_string(),
            ),
        })
    }
}

impl UpstreamAdapter for LoopbackUpstreamAdapter {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => {
                    let client = self.local_client()?;
                    client.fetch_models().await.map_err(|e| {
                        DoorFailure::new(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "local_unavailable",
                            e.to_string(),
                        )
                    })
                }
                other => Err(DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "route_unavailable",
                    format!(
                        "{} cloud adapter is not attached to this CloakDoor instance.",
                        other.provider_name()
                    ),
                )),
            }
        })
    }

    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        openai_body: Vec<u8>,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            match route {
                DoorRoute::Local => {
                    let client = self.local_client()?;
                    client.chat_completions(&openai_body).await.map_err(|e| {
                        DoorFailure::new(
                            StatusCode::BAD_GATEWAY,
                            "local_failed",
                            e.to_string(),
                        )
                    })
                }
                other => Err(DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "route_unavailable",
                    format!(
                        "{} cloud adapter is not attached to this CloakDoor instance.",
                        other.provider_name()
                    ),
                )),
            }
        })
    }
}

struct DoorInner {
    config: CloakConfig,
    apps: Vec<ConnectedAppRecord>,
    spend_ledger: SpendLedger,
    redaction_maps: HashMap<Uuid, RedactionMap>,
    activity: VecDeque<ActivityEntryDto>,
    models_cache: HashMap<DoorRoute, (Instant, Vec<u8>)>,
    provider_health: ProviderHealth,
    /// The box passes, by the agent's conversation, while the guest door is open.
    boxes: HashMap<Uuid, AgentBox>,
    /// What is remembered of each app's or agent conversation's last request to a provider
    /// that rewords; its lock keeps that app's requests in order (`Door.swift` `memories`).
    memories: HashMap<Uuid, Arc<tokio::sync::Mutex<Memory>>>,
}

/// One of the owner's agent conversations in the Sealed VM (`Door.swift` `boxes`): its box
/// pass, kept in memory only, and the route its requests are paid on.
struct AgentBox {
    pass: String,
    fingerprint: [u8; 32],
    route: DoorRoute,
}

/// Thread-safe shared state for `CloakDoor`.
#[derive(Clone)]
pub struct DoorState {
    inner: Arc<Mutex<DoorInner>>,
    upstream: Arc<dyn UpstreamAdapter>,
    reworder: Arc<OnceLock<Reworder>>,
    context_backend: Arc<OnceLock<Arc<dyn ContextBackend>>>,
    neural_pii: Arc<OnceLock<Arc<dyn NeuralSpanDetector>>>,
}

impl DoorState {
    pub fn new(
        config: CloakConfig,
        spend_ledger: SpendLedger,
        upstream: Arc<dyn UpstreamAdapter>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(DoorInner {
                config,
                apps: Vec::new(),
                spend_ledger,
                redaction_maps: HashMap::new(),
                activity: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES),
                models_cache: HashMap::new(),
                provider_health: ProviderHealth::default(),
                boxes: HashMap::new(),
                memories: HashMap::new(),
            })),
            upstream,
            reworder: Arc::default(),
            context_backend: Arc::default(),
            neural_pii: Arc::default(),
        }
    }

    /// Attaches the host-side Local Context API & Personal Permission Center backend once.
    pub fn set_context_backend(&self, backend: Arc<dyn ContextBackend>) {
        let _ = self.context_backend.set(backend);
    }

    /// Attaches the on-device neural PII detector (`NeuralPiiManager`) once.
    pub fn set_neural_pii(&self, detector: Arc<dyn NeuralSpanDetector>) {
        let _ = self.neural_pii.set(detector);
    }

    /// Gives the door the rewording model's rewrites, once; the first one given stands.
    /// Until then, a request to a provider that rewords is refused as when the rewording
    /// model has stopped, so nothing goes as written.
    pub fn set_reworder(&self, reworder: Reworder) {
        let _ = self.reworder.set(reworder);
    }

    pub fn config(&self) -> CloakConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn update_config(&self, f: impl FnOnce(&mut CloakConfig)) -> CloakConfig {
        let mut guard = self.inner.lock().unwrap();
        f(&mut guard.config);
        guard.config.clone()
    }

    pub fn spend_snapshot(&self) -> SpendSnapshot {
        self.inner.lock().unwrap().spend_ledger.snapshot(Utc::now())
    }

    pub fn all_spend_receipts(&self) -> Vec<SpendReceipt> {
        self.inner.lock().unwrap().spend_ledger.all_receipts()
    }

    /// Clears settled, failed and unclear receipts from the list; today's and this month's
    /// totals stay, so limits are not reset (`Door.swift` `clearSpendReceipts`).
    pub fn clear_spend_receipts(&self) {
        self.inner.lock().unwrap().spend_ledger.clear_history();
    }

    /// The copy of the unreadable spending ledger, while the ledger is quarantined.
    pub fn quarantined_spend_ledger(&self) -> Option<PathBuf> {
        let guard = self.inner.lock().unwrap();
        guard.spend_ledger.quarantined_file_path().map(Path::to_path_buf)
    }

    pub fn recover_corrupt_spend_ledger(&self, carry_forward_micro_usd: u64) -> Option<String> {
        let mut guard = self.inner.lock().unwrap();
        guard
            .spend_ledger
            .acknowledge_and_reset_corrupt_ledger(carry_forward_micro_usd, Utc::now())
            .map(|p| p.to_string_lossy().to_string())
    }

    /// Registers a new Connected App, persisting ONLY its SHA-256 hash and returning
    /// the one-time bearer key (`cloak-<64 hex>`) once.
    pub fn create_app(&self, name: impl Into<String>) -> CreatedAppResponse {
        let clean = name.into().trim().to_string();
        let display = if clean.is_empty() {
            "Connected App".to_string()
        } else {
            clean
        };
        let one_time_api_key = generate_app_api_key();
        let record = ConnectedAppRecord::new(display, &one_time_api_key);
        let dto = record.to_dto();
        self.inner.lock().unwrap().apps.push(record);
        CreatedAppResponse {
            app: dto,
            one_time_api_key,
        }
    }

    /// Registers an existing app record (e.g. loaded from owner-only storage).
    pub fn insert_app_record(&self, record: ConnectedAppRecord) {
        self.inner.lock().unwrap().apps.push(record);
    }

    pub fn list_apps(&self) -> Vec<ConnectedAppDto> {
        self.inner
            .lock()
            .unwrap()
            .apps
            .iter()
            .map(ConnectedAppRecord::to_dto)
            .collect()
    }

    /// Replaces one app's routing, pause and spending rules.
    pub fn set_app_policy(&self, app_id: Uuid, policy: ConnectedAppPolicy) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(app) = guard.apps.iter_mut().find(|a| a.id == app_id) {
            app.policy = policy;
        }
    }

    pub fn remove_app(&self, app_id: Uuid) -> bool {
        let mut guard = self.inner.lock().unwrap();
        let before = guard.apps.len();
        guard.apps.retain(|a| a.id != app_id);
        guard.redaction_maps.remove(&app_id);
        guard.memories.remove(&app_id);
        guard.apps.len() != before
    }

    pub fn list_recent_activity(&self) -> Vec<ActivityEntryDto> {
        self.inner
            .lock()
            .unwrap()
            .activity
            .iter()
            .cloned()
            .collect()
    }

    fn record_activity(&self, entry: ActivityEntryDto) {
        let mut guard = self.inner.lock().unwrap();
        guard.activity.push_front(entry);
        while guard.activity.len() > MAX_ACTIVITY_ENTRIES {
            guard.activity.pop_back();
        }
    }

    /// The cloud providers `preset` would send to now, in its order, of those
    /// `ready` takes (`SmartPrivateRouter.plan`).
    pub fn smart_private_plan(
        &self,
        preset: SmartPrivatePreset,
        ready: impl Fn(DoorRoute) -> bool,
    ) -> Vec<DoorRoute> {
        let guard = self.inner.lock().unwrap();
        guard.provider_health.plan(
            preset,
            guard.config.security_profile(),
            ready,
            Instant::now(),
        )
    }

    /// A sent request's outcome on `route`, which Smart Private Cloud
    /// failover reads (`onRailOutcome`).
    fn record_outcome(&self, route: DoorRoute, failure: Option<&str>) {
        self.inner
            .lock()
            .unwrap()
            .provider_health
            .record(route, failure, Instant::now());
    }

    fn app_policy(&self, app_id: Uuid) -> Option<ConnectedAppPolicy> {
        let guard = self.inner.lock().unwrap();
        guard
            .apps
            .iter()
            .find(|a| a.id == app_id)
            .map(|a| a.policy.clone())
    }

    fn app_local_only(&self, app_id: Uuid) -> bool {
        self.app_policy(app_id).is_some_and(|p| p.local_only)
    }

    /// The provider's model list; an outside provider's is reused for a minute
    /// (`Door.swift` `models(route:)`).
    async fn models(&self, route: DoorRoute) -> Result<Vec<u8>, DoorFailure> {
        let cached = self
            .inner
            .lock()
            .unwrap()
            .models_cache
            .get(&route)
            .filter(|(at, _)| at.elapsed() < MODELS_CACHE_TTL)
            .map(|(_, list)| list.clone());
        if let Some(list) = cached {
            return Ok(list);
        }
        let fresh = self.upstream.list_models(route).await?;
        if route.is_cloud() {
            self.inner
                .lock()
                .unwrap()
                .models_cache
                .insert(route, (Instant::now(), fresh.clone()));
        }
        Ok(fresh)
    }

    /// The first allowed candidate route whose model list loads
    /// (`Door.swift` `resolveRouteAndModels`).
    async fn resolve_route_and_models(&self, app: &AdmittedApp) -> Result<Resolved, DoorFailure> {
        let mut first_refusal: Option<String> = None;
        let mut first_failure: Option<DoorFailure> = None;
        for (index, &route) in app.candidates.iter().enumerate() {
            if route.is_cloud() && self.app_local_only(app.id) {
                continue;
            }
            let profile = self.inner.lock().unwrap().config.security_profile();
            if let Some(refusal) = profile.route_refusal(route) {
                first_refusal.get_or_insert(refusal);
                continue;
            }
            let loaded = match self.models(route).await {
                Ok(_) if route.is_cloud() && self.app_local_only(app.id) => {
                    Err(cloud_switched_off())
                }
                Ok(list) => ordered_ids(&list)
                    .map(|ordered| (list, ordered))
                    .ok_or_else(DoorFailure::invalid_upstream),
                Err(err) => Err(err),
            };
            match loaded {
                Ok((_, ordered)) if ordered.is_empty() && index + 1 < app.candidates.len() => {
                    first_failure.get_or_insert_with(|| {
                        DoorFailure::new(
                            StatusCode::SERVICE_UNAVAILABLE,
                            unavailable_code(route),
                            format!("{} lists no models right now.", route.provider_name()),
                        )
                    });
                }
                Ok((list, ordered)) => {
                    return Ok(Resolved {
                        route,
                        list,
                        ordered,
                    });
                }
                Err(err) => {
                    first_failure.get_or_insert(err);
                }
            }
        }
        Err(first_failure
            .or_else(|| first_refusal.map(DoorFailure::security_profile_blocked))
            .unwrap_or_else(|| {
                DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "route_unavailable",
                    "No configured route is available for this app.",
                )
            }))
    }

    /// A pause, or Local only switched on, after the request came in stops it
    /// before it is sent (`Door.swift` `routing`, `.ready`).
    fn refusal_before_send(&self, app_id: Uuid, route: DoorRoute) -> Option<DoorFailure> {
        let door_paused = self.inner.lock().unwrap().config.door_paused;
        let policy = self.app_policy(app_id);
        if door_paused {
            Some(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "connected_apps_paused",
                "Connected apps are paused in Cloak. Resume connected apps to send new requests.",
            ))
        } else if policy.as_ref().is_some_and(|p| p.is_paused) {
            Some(DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "app_paused",
                "This app is paused in Cloak. Resume it in Connected Apps to send new requests.",
            ))
        } else if route.is_cloud() && policy.is_some_and(|p| p.local_only) {
            Some(cloud_switched_off())
        } else {
            None
        }
    }

    /// The Tor identity and the messages of `asked` to send to a provider that rewords, for
    /// the app or agent conversation `id`, one of its requests at a time (`Door.swift`
    /// `rewriteInOrder`): what is remembered of its last request is kept only while it is
    /// still there.
    async fn reworded(&self, id: Uuid, asked: &Asked) -> Result<(String, Vec<Value>), DoorFailure> {
        let Some(reword) = self.reworder.get() else {
            return Err(RewriteStop::Stopped.into());
        };
        let memory = {
            let mut guard = self.inner.lock().unwrap();
            if guard.apps.iter().any(|app| app.id == id) || guard.boxes.contains_key(&id) {
                Arc::clone(guard.memories.entry(id).or_default())
            } else {
                Arc::default()
            }
        };
        memory.lock().await.rewrite(asked, reword).await
    }

    /// Puts the next request of the app or agent conversation `id` on a fresh Tor circuit
    /// (`Door.swift:1346`), once a request of its being reworded is done.
    async fn rotate_identity(&self, id: Uuid) {
        let memory = self.inner.lock().unwrap().memories.get(&id).cloned();
        if let Some(memory) = memory {
            memory.lock().await.rotate_identity();
        }
    }
}

struct Resolved {
    route: DoorRoute,
    list: Vec<u8>,
    ordered: Vec<String>,
}

fn cloud_switched_off() -> DoorFailure {
    DoorFailure::new(
        StatusCode::FORBIDDEN,
        "private_cloud_off",
        "Private cloud was switched off for this app before sending. Try the request again.",
    )
}

fn unavailable_code(route: DoorRoute) -> &'static str {
    match route {
        DoorRoute::Local => "local_unavailable",
        DoorRoute::Near => "near_unavailable",
        DoorRoute::Venice => "venice_unavailable",
        DoorRoute::Tempo => "tempo_unavailable",
        DoorRoute::Surplus => "surplus_unavailable",
        DoorRoute::Zkapi => "zkapi_unavailable",
    }
}

/// The model ids in a `/v1/models` answer, in its order (`Door.swift` `orderedIDs`).
fn ordered_ids(list: &[u8]) -> Option<Vec<String>> {
    let value: Value = serde_json::from_slice(list).ok()?;
    let models = value.get("data")?.as_array()?;
    Some(
        models
            .iter()
            .filter_map(|m| m.get("id")?.as_str().map(str::to_string))
            .collect(),
    )
}

/// The primary route's refusal when the profile refuses every candidate route
/// (`Door.swift` `route`).
fn every_route_refused(cfg: &CloakConfig, candidates: &[DoorRoute]) -> Option<String> {
    let profile = cfg.security_profile();
    candidates
        .iter()
        .map(|&route| profile.route_refusal(route))
        .collect::<Option<Vec<_>>>()
        .and_then(|refusals| refusals.into_iter().next())
}

/// The model a route uses when the app forces none and the asked one is not listed:
/// the Local Models pick, or Chat's last pick for that provider
/// (the Mac's `localModels`, `nearModels`, `preferredVeniceModel`, `preferredModel`).
fn preferred_model(cfg: &CloakConfig, route: DoorRoute) -> Option<&str> {
    let picked = cfg.chat_models.get(&route).map(String::as_str);
    match route {
        DoorRoute::Local => Some(cfg.default_model.as_str()),
        DoorRoute::Tempo => Some(picked.unwrap_or(BOUNDLESS_DEFAULT_MODEL)),
        DoorRoute::Near | DoorRoute::Venice | DoorRoute::Surplus | DoorRoute::Zkapi => picked,
    }
}

/// The app's model override, then the asked model, then the provider's pick, each only
/// while the provider lists it (`Door.swift` `prepare`).
fn effective_model(
    route: DoorRoute,
    ordered: &[String],
    forced: Option<&str>,
    asked: &str,
    preferred: Option<&str>,
    anthropic: bool,
) -> Result<String, DoorFailure> {
    let listed = |model: &&str| ordered.iter().any(|id| id == model);
    if let Some(model) = forced.filter(listed).or(Some(asked).filter(listed)) {
        return Ok(model.to_string());
    }
    let pick = preferred
        .filter(listed)
        .or(ordered.first().map(String::as_str))
        .map(str::to_string);
    let none_listed = |code, message: &str| {
        DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, code, message.to_string())
    };
    match route {
        DoorRoute::Local => pick.ok_or_else(|| {
            none_listed(
                "local_unavailable",
                "No local model is ready on this PC. Download one in Local Models.",
            )
        }),
        DoorRoute::Near => pick.ok_or_else(|| {
            none_listed("near_unavailable", "NEAR AI Gateway lists no models right now.")
        }),
        DoorRoute::Venice => pick.ok_or_else(|| {
            none_listed("venice_unavailable", "Venice lists no private models right now.")
        }),
        DoorRoute::Surplus => pick.ok_or_else(|| {
            none_listed(
                "surplus_unavailable",
                "Surplus Intelligence lists no models right now.",
            )
        }),
        DoorRoute::Tempo | DoorRoute::Zkapi if anthropic => pick.ok_or_else(|| {
            DoorFailure::new(
                StatusCode::NOT_FOUND,
                "model_not_found",
                "The provider lists no models right now.",
            )
        }),
        DoorRoute::Tempo | DoorRoute::Zkapi => Err(DoorFailure::new(
            StatusCode::NOT_FOUND,
            "model_not_found",
            format!("The provider has no model {asked}."),
        )),
    }
}

/// The least of the spending limits left for `app`, when any applies: the
/// global per-request, daily and monthly limits while they are on, and the
/// app's own (`Door.swift` 1841–1874).
fn spend_cap(snapshot: &SpendSnapshot, policy: &SpendPolicy, app: &AdmittedApp) -> Option<u64> {
    let summary = snapshot.spend_summary_for(app.id);
    let corrupted = snapshot.corruption.is_some();
    let app_left = |left: u64| if corrupted { 0 } else { left };
    let global = policy.enabled.then(|| {
        [
            Some(policy.per_call_limit_micro_usd),
            Some(snapshot.remaining_today_micro_usd(policy.daily_limit_micro_usd)),
            policy
                .monthly_limit_micro_usd
                .map(|limit| snapshot.remaining_this_month_micro_usd(limit)),
        ]
    });
    global
        .into_iter()
        .flatten()
        .chain([
            app.app_per_call_limit,
            app.app_daily_limit
                .map(|limit| app_left(summary.remaining_today_micro_usd(limit))),
            app.app_monthly_limit
                .map(|limit| app_left(summary.remaining_this_month_micro_usd(limit))),
        ])
        .flatten()
        .min()
}

/// A Venice completion that names a model other than `model` (`Venice.swift:646`).
fn names_other_model(completion: &[u8], model: &str) -> bool {
    serde_json::from_slice::<Value>(completion).is_ok_and(|value| {
        value
            .get("model")
            .is_some_and(|named| !named.is_null() && named.as_str() != Some(model))
    })
}

/// Handle to a running localhost-only (`127.0.0.1`) `CloakDoor` server.
pub struct DoorServer {
    port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: tokio::task::JoinHandle<()>,
}

impl DoorServer {
    /// Binds strictly to `127.0.0.1:<port>` (never `0.0.0.0` or external interfaces).
    /// Pass `port = 0` for an ephemeral OS-assigned loopback port in tests.
    pub async fn bind(state: DoorState, port: u16) -> std::io::Result<Self> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = TcpListener::bind(addr).await?;
        let bound_port = listener.local_addr()?.port();
        let router = build_router(state);
        let (tx, rx) = oneshot::channel::<()>();

        let join_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(Self {
            port: bound_port,
            shutdown_tx: Some(tx),
            join_handle,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn openai_base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.join_handle.await;
    }
}

/// The door the owner's agent in the Sealed VM sends its model requests to, from the guest's
/// door port (`Door.swift` `accept(guest:)`): only box passes open it, each paid on its
/// conversation's route, with Privacy Shield and the spending limits as for apps. Open while
/// the Sealed VM runs.
pub struct GuestDoor {
    state: DoorState,
    line: GuestLine,
    closed: oneshot::Sender<()>,
}

impl GuestDoor {
    /// Opens it on the Tokio runtime this is called on.
    pub fn open(state: DoorState) -> Self {
        let (connections, incoming) = mpsc::unbounded_channel();
        let (closed, closing) = oneshot::channel::<()>();
        let app = router(state.clone(), Side::Guest);
        tokio::spawn(async move {
            let _ = axum::serve(GuestListener(incoming), app)
                .with_graceful_shutdown(async move {
                    let _ = closing.await;
                })
                .await;
        });
        Self {
            state,
            line: GuestLine {
                connections,
                runtime: tokio::runtime::Handle::current(),
                open: Arc::new(AtomicUsize::new(0)),
            },
            closed,
        }
    }

    /// The box pass of one of the owner's agent conversations, made the first time it is
    /// asked for (`Door.swift` `pass(for:paying:)`): the agent sends that conversation's
    /// requests with it, from the guest, and only this door takes it. Its requests are paid
    /// on `route`, which the conversation's first task fixed.
    pub fn pass(&self, conversation: Uuid, route: DoorRoute) -> String {
        let mut guard = self.state.inner.lock().unwrap();
        guard
            .boxes
            .entry(conversation)
            .or_insert_with(|| {
                let pass = generate_app_api_key();
                AgentBox {
                    fingerprint: hash_api_key(&pass),
                    pass,
                    route,
                }
            })
            .pass
            .clone()
    }

    /// The last user message of one of the owner's agent conversations as the door last
    /// reworded it (`Door.swift` `reworded(for:)`): its text, or its texts on lines of their
    /// own. `None` before the door has reworded one, and once the door closes; also while the
    /// door is rewording one of the conversation's requests, which this does not wait for.
    pub fn reworded(&self, conversation: Uuid) -> Option<String> {
        let guard = self.state.inner.lock().unwrap();
        if !guard.boxes.contains_key(&conversation) {
            return None;
        }
        let memory = guard.memories.get(&conversation)?.try_lock().ok()?;
        memory.reworded()
    }

    /// Where the guest's connections to this door are served.
    pub fn line(&self) -> GuestLine {
        self.line.clone()
    }

    /// Takes no new connection, and drops the box passes and what was remembered of their
    /// conversations (`Door.swift` `close`); requests under way finish.
    pub fn close(self) {
        let mut guard = self.state.inner.lock().unwrap();
        let inner = &mut *guard;
        for (conversation, _) in inner.boxes.drain() {
            inner.redaction_maps.remove(&conversation);
            inner.memories.remove(&conversation);
        }
        drop(guard);
        let _ = self.closed.send(());
    }
}

/// A request's spending hold while the request is under way. If the request ends with the
/// hold still open, as when its app hangs up while the provider has it, the hold stays
/// counted as possibly charged (`Door.swift:2131`); a hold already settled or released is
/// left as it is.
struct OpenHold {
    state: DoorState,
    id: Uuid,
}

impl Drop for OpenHold {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.inner.lock() {
            guard.spend_ledger.mark_ambiguous(self.id);
        }
    }
}

/// Serves the guest's connections to its [`GuestDoor`].
#[derive(Clone)]
pub struct GuestLine {
    connections: mpsc::UnboundedSender<DuplexStream>,
    runtime: tokio::runtime::Handle,
    /// The guest's connections being served now.
    open: Arc<AtomicUsize>,
}

impl GuestLine {
    /// The most connections the guest has at once. Each holds two threads on this PC, so a
    /// guest that keeps opening them is hung up on past this many.
    const MAX_CONNECTIONS: usize = 64;

    /// Serves one connection from the guest, whose two directions are `reader` and `writer`,
    /// on two threads of its own; `hang_up` ends the connection once the door is done with
    /// it, or at once when the guest already has [`Self::MAX_CONNECTIONS`] open.
    pub fn serve(
        &self,
        mut reader: impl Read + Send + 'static,
        mut writer: impl Write + Send + 'static,
        hang_up: impl FnOnce() + Send + 'static,
    ) {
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
        let runtime = self.runtime.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if runtime.block_on(to_door.write_all(&buf[..n])).is_err() {
                    break;
                }
            }
            let _ = runtime.block_on(to_door.shutdown());
        });
        let runtime = self.runtime.clone();
        let open = Arc::clone(&self.open);
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = runtime.block_on(from_door.read(&mut buf)) {
                if writer.write_all(&buf[..n]).and_then(|()| writer.flush()).is_err() {
                    break;
                }
            }
            open.fetch_sub(1, Ordering::SeqCst);
            hang_up();
        });
    }
}

/// The guest door's connections, as its line hands them over.
struct GuestListener(mpsc::UnboundedReceiver<DuplexStream>);

impl axum::serve::Listener for GuestListener {
    type Io = DuplexStream;
    type Addr = ();

    async fn accept(&mut self) -> (DuplexStream, ()) {
        match self.0.recv().await {
            Some(connection) => (connection, ()),
            // No line is left to hand one over; the door waits to be closed.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Where a request came from (`Door.swift` `Side`): an app on this PC, at the localhost
/// door, or the owner's agent in the Sealed VM, at the guest door. Each side's passes work
/// on that side only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Host,
    Guest,
}

/// Builds the Axum router for `CloakDoor`.
pub fn build_router(state: DoorState) -> Router {
    router(state, Side::Host)
}

fn router(state: DoorState, side: Side) -> Router {
    let routes = Router::new()
        .route(
            "/v1/models",
            get(move |State(state): State<DoorState>, headers: HeaderMap| {
                handle_models(state, headers, side)
            }),
        )
        .route(
            "/v1/chat/completions",
            post(move |State(state): State<DoorState>, headers: HeaderMap, body: Body| {
                process_completion_request(state, headers, body, false, side)
            }),
        )
        .route(
            "/v1/messages",
            post(move |State(state): State<DoorState>, headers: HeaderMap, body: Body| {
                process_completion_request(state, headers, body, true, side)
            }),
        )
        .route(
            "/v1/messages/count_tokens",
            post(move |State(state): State<DoorState>, headers: HeaderMap, body: Body| {
                handle_count_tokens(state, headers, body, side)
            }),
        );
    let routes = match side {
        Side::Host => routes
            .route("/healthz", get(handle_healthz))
            .route(
                "/v1/context/capabilities",
                get(handle_context_capabilities),
            )
            .route("/v1/context/profile", get(handle_context_profile))
            .route("/v1/context/memory", get(handle_context_memory))
            .route("/v1/context/projects", get(handle_context_projects))
            .route("/v1/context/search", post(handle_context_search))
            .route("/v1/context/drafts", post(handle_context_drafts))
            .route("/v1/context/financial", any(handle_context_financial))
            .route("/v1/context/publish", any(handle_context_publish))
            .route("/v1/context/mcp", post(handle_context_mcp)),
        // The Mac's guest door answers the model paths only.
        Side::Guest => routes,
    };
    routes.fallback(handle_not_found).with_state(state)
}

/// Tests live loopback connectivity against `http://127.0.0.1:<port>/healthz` (or `/v1/models`
/// when an API key is provided).
pub async fn verify_door_connection(port: u16, api_key: Option<&str>) -> DoorConnectionCheck {
    let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
    else {
        return DoorConnectionCheck {
            ok: false,
            status_code: 0,
            latency_ms: 0,
            summary: "Could not build loopback HTTP client.".to_string(),
        };
    };

    let req = match api_key {
        Some(key) if !key.is_empty() => {
            let u = format!("http://127.0.0.1:{port}/v1/models");
            client.get(&u).header("Authorization", format!("Bearer {key}"))
        }
        _ => {
            let u = format!("http://127.0.0.1:{port}/healthz");
            client.get(&u)
        }
    };
    let started = Instant::now();
    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let latency_ms = started.elapsed().as_millis().max(1) as u64;
            if status == 200 {
                DoorConnectionCheck {
                    ok: true,
                    status_code: status,
                    latency_ms,
                    summary: format!("Connected on 127.0.0.1:{port} ({latency_ms} ms)"),
                }
            } else {
                DoorConnectionCheck {
                    ok: false,
                    status_code: status,
                    latency_ms,
                    summary: format!("CloakDoor answered HTTP {status}."),
                }
            }
        }
        Err(err) => DoorConnectionCheck {
            ok: false,
            status_code: 0,
            latency_ms: started.elapsed().as_millis() as u64,
            summary: format!("Could not reach 127.0.0.1:{port}: {err}"),
        },
    }
}

// --- Handlers ---

fn check_browser_origin(headers: &HeaderMap) -> Result<(), DoorFailure> {
    if headers.contains_key(header::ORIGIN) {
        return Err(DoorFailure::browser_origin_denied());
    }
    if let Some(sec_fetch) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok())
        && sec_fetch.eq_ignore_ascii_case("cross-site")
    {
        return Err(DoorFailure::browser_origin_denied());
    }
    Ok(())
}

fn extract_bearer_or_api_key(headers: &HeaderMap) -> Result<String, DoorFailure> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(token) = auth.strip_prefix("Bearer ")
        && !token.is_empty()
    {
        return Ok(token.to_string());
    }
    if let Some(api_key) = headers.get("x-api-key").and_then(|v| v.to_str().ok())
        && !api_key.is_empty()
    {
        return Ok(api_key.to_string());
    }
    Err(DoorFailure::unauthorized())
}

fn check_json_content_type(headers: &HeaderMap) -> Result<(), DoorFailure> {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let media_type = ct.split(';').next().unwrap_or("").trim();
    if media_type.eq_ignore_ascii_case("application/json") {
        Ok(())
    } else {
        Err(DoorFailure::unsupported_media_type())
    }
}

struct AdmittedApp {
    /// The app, or the agent's conversation.
    id: Uuid,
    name: String,
    /// The owner's agent in the Sealed VM, with no app record: no pause stops it, and its
    /// requests are counted against no app.
    agent: bool,
    /// The app's own route or the default for all apps; Local while Local only is on.
    primary: DoorRoute,
    /// The primary route, then the app's allowed alternatives, then, while Smart
    /// Private Cloud failover is on, the other cloud providers the profile allows
    /// (`Door.swift` `candidateRoutes`).
    candidates: Vec<DoorRoute>,
    model_override: Option<String>,
    project_id: Option<Uuid>,
    app_daily_limit: Option<u64>,
    app_monthly_limit: Option<u64>,
    app_per_call_limit: Option<u64>,
}

impl AdmittedApp {
    /// The app its receipts and activity are counted against.
    fn app_id(&self) -> Option<Uuid> {
        (!self.agent).then_some(self.id)
    }
}

/// Refuses a request from a web page, then one without a pass of `side`'s: an app's pass at
/// the localhost door, counted to the app, or a box pass at the guest door
/// (`Door.swift` `admit`).
fn admit_request(
    state: &DoorState,
    headers: &HeaderMap,
    side: Side,
) -> Result<AdmittedApp, DoorFailure> {
    check_browser_origin(headers)?;
    let presented = extract_bearer_or_api_key(headers)?;

    let mut guard = state.inner.lock().unwrap();
    if side == Side::Guest {
        return admit_agent(&guard, &presented);
    }
    if guard.config.door_paused {
        return Err(DoorFailure::connected_apps_paused());
    }
    // Check all apps in constant time without short-circuiting.
    let mut matched_idx = None;
    for (idx, app) in guard.apps.iter().enumerate() {
        if app.matches_key(&presented) {
            matched_idx = Some(idx);
        }
    }
    let idx = matched_idx.ok_or_else(DoorFailure::unauthorized)?;
    if guard.apps[idx].policy.is_paused {
        let name = guard.apps[idx].name.clone();
        return Err(DoorFailure::app_paused(&name));
    }
    let default_route = guard.config.default_route;
    let app = &mut guard.apps[idx];
    app.requests = app.requests.saturating_add(1);
    app.last_used = Some(Utc::now());
    let (id, name, policy) = (app.id, app.name.clone(), app.policy.clone());
    let (primary, candidates) = if policy.local_only {
        (DoorRoute::Local, vec![DoorRoute::Local])
    } else {
        let primary = policy.route.unwrap_or(default_route);
        // Smart Private Cloud failover: the other cloud providers the profile
        // allows, in the picked preset's order, after the app's own routes
        // (`autoFailoverRoutes`).
        let failover = if guard.config.smart_auto_failover {
            let profile = guard.config.security_profile();
            guard.provider_health.failover(
                primary,
                guard.config.smart_private_preset,
                profile,
                Instant::now(),
            )
        } else {
            Vec::new()
        };
        let mut candidates = vec![primary];
        for route in policy.allowed_alternatives.iter().copied().chain(failover) {
            if !candidates.contains(&route) {
                candidates.push(route);
            }
        }
        (primary, candidates)
    };
    let effective_door_model = guard.config.effective_door_model(policy.project_id);
    Ok(AdmittedApp {
        id,
        name,
        agent: false,
        primary,
        candidates,
        // The app's own model, else the project/global door model (`Door.swift` `forced`).
        model_override: [policy.model_override.as_deref(), Some(effective_door_model.as_str())]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|m| !m.is_empty())
            .map(str::to_string),
        project_id: policy.project_id,
        app_daily_limit: policy.daily_limit_micro_usd,
        app_monthly_limit: policy.monthly_limit_micro_usd,
        app_per_call_limit: policy.per_request_limit_micro_usd,
    })
}

/// The agent conversation whose box pass `presented` is, every box checked in constant
/// time: paid on its box's route alone, with no project, model override or app limits, and
/// no pause stops it (`Door.swift` `admit`, `candidateRoutes`, `prepare`).
fn admit_agent(inner: &DoorInner, presented: &str) -> Result<AdmittedApp, DoorFailure> {
    let fingerprint = hash_api_key(presented);
    let mut found = None;
    for (&conversation, agent_box) in &inner.boxes {
        if constant_time_eq(&agent_box.fingerprint, &fingerprint) {
            found = Some((conversation, agent_box.route));
        }
    }
    let (id, route) = found.ok_or_else(DoorFailure::unauthorized)?;
    Ok(AdmittedApp {
        id,
        // The Mac's Agents window names its requests so.
        name: "Cloak agent".to_string(),
        agent: true,
        primary: route,
        candidates: vec![route],
        model_override: None,
        project_id: None,
        app_daily_limit: None,
        app_monthly_limit: None,
        app_per_call_limit: None,
    })
}

fn ok_response(content_type: &'static str, body: Vec<u8>) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn handle_healthz(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    if let Err(err) = check_browser_origin(&headers) {
        return err.into_http_response(false);
    }
    let cfg = state.config();
    let body = serde_json::to_vec(&json!({
        "ok": true,
        "service": "cloak-door",
        "paused": cfg.door_paused,
        "securityProfile": cfg.security_profile(),
        "defaultRoute": cfg.default_route,
    }))
    .unwrap_or_default();
    ok_response("application/json", body)
}

async fn handle_models(state: DoorState, headers: HeaderMap, side: Side) -> Response {
    let admitted = match admit_request(&state, &headers, side) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    if let Some(refusal) = every_route_refused(&state.config(), &admitted.candidates) {
        return DoorFailure::security_profile_blocked(refusal).into_http_response(false);
    }
    match state.resolve_route_and_models(&admitted).await {
        Ok(resolved) => ok_response("application/json", resolved.list),
        Err(err) => err.into_http_response(false),
    }
}

async fn handle_count_tokens(
    state: DoorState,
    headers: HeaderMap,
    body: Body,
    side: Side,
) -> Response {
    let admitted = match admit_request(&state, &headers, side) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(true),
    };
    if let Some(refusal) = every_route_refused(&state.config(), &admitted.candidates) {
        return DoorFailure::security_profile_blocked(refusal).into_http_response(true);
    }
    if let Err(err) = check_json_content_type(&headers) {
        return err.into_http_response(true);
    }
    let bytes = match to_bytes(body, MAX_REQUEST_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => return DoorFailure::request_too_large().into_http_response(true),
    };
    match AnthropicBridge::count_tokens(&bytes) {
        Ok(estimate) => {
            let payload = format!("{{\"input_tokens\":{estimate}}}").into_bytes();
            ok_response("application/json", payload)
        }
        Err(err) => err.into_http_response(true),
    }
}

async fn handle_not_found() -> Response {
    DoorFailure::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "Cloak answers /healthz, /v1/models, /v1/chat/completions, /v1/messages, /v1/messages/count_tokens, and /v1/context/* only.",
    )
    .into_http_response(false)
}

fn require_context_backend(state: &DoorState) -> Result<Arc<dyn ContextBackend>, DoorFailure> {
    state.context_backend.get().cloned().ok_or_else(|| {
        DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "context_api_unavailable",
            "Local Context API is not attached to this CloakDoor instance.",
        )
    })
}

async fn handle_context_capabilities(
    State(state): State<DoorState>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = admit_request(&state, &headers, Side::Host) {
        return err.into_http_response(false);
    }
    context_api::json_ok(context_api::capabilities_json())
}

async fn handle_context_profile(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    let backend = match require_context_backend(&state) {
        Ok(b) => b,
        Err(err) => return err.into_http_response(false),
    };
    match context_api::authorize_scope(
        &backend,
        app.id,
        &app.name,
        ContextPermissionScope::ReadAiProfile,
        "GET /v1/context/profile",
    )
    .await
    {
        Ok(cats) => {
            let filter = (!cats.is_empty()).then_some(cats.as_slice());
            let entries = backend.read_profile(filter);
            context_api::json_ok(json!({ "entries": entries }))
        }
        Err(err) => err.into_http_response(false),
    }
}

async fn handle_context_memory(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    let backend = match require_context_backend(&state) {
        Ok(b) => b,
        Err(err) => return err.into_http_response(false),
    };
    match context_api::authorize_scope(
        &backend,
        app.id,
        &app.name,
        ContextPermissionScope::ReadMemory,
        "GET /v1/context/memory",
    )
    .await
    {
        Ok(_) => context_api::json_ok(
            serde_json::to_value(backend.read_memory()).unwrap_or_else(|_| json!({})),
        ),
        Err(err) => err.into_http_response(false),
    }
}

async fn handle_context_projects(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    let backend = match require_context_backend(&state) {
        Ok(b) => b,
        Err(err) => return err.into_http_response(false),
    };
    match context_api::authorize_scope(
        &backend,
        app.id,
        &app.name,
        ContextPermissionScope::ReadProjects,
        "GET /v1/context/projects",
    )
    .await
    {
        Ok(_) => context_api::json_ok(json!({ "projects": backend.read_projects() })),
        Err(err) => err.into_http_response(false),
    }
}

async fn handle_context_search(
    State(state): State<DoorState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    let backend = match require_context_backend(&state) {
        Ok(b) => b,
        Err(err) => return err.into_http_response(false),
    };
    let Ok(bytes) = to_bytes(body, 256 * 1024).await else {
        return DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Search request body too large or unreadable.",
        )
        .into_http_response(false);
    };
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let query = parsed
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let limit = parsed
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(1, 20) as usize;
    match context_api::authorize_scope(
        &backend,
        app.id,
        &app.name,
        ContextPermissionScope::ReadLibraryFiles,
        &format!("POST /v1/context/search ({query})"),
    )
    .await
    {
        Ok(_) => context_api::json_ok(json!({ "hits": backend.search_library(&query, limit) })),
        Err(err) => err.into_http_response(false),
    }
}

async fn handle_context_drafts(
    State(state): State<DoorState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    let backend = match require_context_backend(&state) {
        Ok(b) => b,
        Err(err) => return err.into_http_response(false),
    };
    let Ok(bytes) = to_bytes(body, 512 * 1024).await else {
        return DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Draft request body too large or unreadable.",
        )
        .into_http_response(false);
    };
    let Ok(req) = serde_json::from_slice::<context_api::ContextDraftRequest>(&bytes) else {
        return DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Expected JSON with title and content.",
        )
        .into_http_response(false);
    };
    match context_api::authorize_scope_grant(
        &backend,
        app.id,
        &app.name,
        ContextPermissionScope::WriteDrafts,
        &format!("POST /v1/context/drafts ({})", req.title.trim()),
    )
    .await
    {
        Ok(grant) => match context_api::validate_and_write_draft(
            &backend,
            app.id,
            &app.name,
            &req,
            grant.allowed_output_folder.as_deref(),
        ) {
            Ok(result) => context_api::json_ok(
                serde_json::to_value(result).unwrap_or_else(|_| json!({})),
            ),
            Err(err) => err.into_http_response(false),
        },
        Err(err) => err.into_http_response(false),
    }
}

async fn handle_context_financial(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    if let Ok(backend) = require_context_backend(&state) {
        let _ = backend.check_permission(
            app.id,
            &app.name,
            ContextPermissionScope::ReadFinancialInfo,
        );
    }
    DoorFailure::new(
        StatusCode::FORBIDDEN,
        "permission_forbidden",
        "Reading financial or wallet info via Local Context API is permanently blocked.",
    )
    .into_http_response(false)
}

async fn handle_context_publish(State(state): State<DoorState>, headers: HeaderMap) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    if let Ok(backend) = require_context_backend(&state) {
        let _ = backend.check_permission(
            app.id,
            &app.name,
            ContextPermissionScope::ExternalPublication,
        );
    }
    DoorFailure::new(
        StatusCode::FORBIDDEN,
        "permission_forbidden",
        "External publication via Local Context API is permanently blocked.",
    )
    .into_http_response(false)
}

async fn handle_context_mcp(
    State(state): State<DoorState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let app = match admit_request(&state, &headers, Side::Host) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(false),
    };
    let backend = match require_context_backend(&state) {
        Ok(b) => b,
        Err(err) => return err.into_http_response(false),
    };
    let Ok(bytes) = to_bytes(body, 512 * 1024).await else {
        return DoorFailure::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "MCP request body too large or unreadable.",
        )
        .into_http_response(false);
    };
    context_api::handle_mcp_jsonrpc(&backend, app.id, &app.name, &bytes).await
}

async fn process_completion_request(
    state: DoorState,
    headers: HeaderMap,
    body: Body,
    anthropic: bool,
    side: Side,
) -> Response {
    let started = Instant::now();
    let endpoint = if anthropic {
        "/v1/messages"
    } else {
        "/v1/chat/completions"
    };

    let admitted = match admit_request(&state, &headers, side) {
        Ok(a) => a,
        Err(err) => return err.into_http_response(anthropic),
    };
    if let Err(err) = check_json_content_type(&headers) {
        return err.into_http_response(anthropic);
    }
    let raw_bytes = match to_bytes(body, MAX_REQUEST_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            let err = DoorFailure::request_too_large();
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id: admitted.app_id(),
                app_name: admitted.name,
                route: admitted.primary,
                model: None,
                endpoint: endpoint.to_string(),
                stage: "blocked".to_string(),
                status_code: err.status.as_u16(),
                shielded_count: 0,
                restored_count: 0,
                blocked_secret_kinds: Vec::new(),
                error_code: Some(err.code.to_string()),
                summary: "Rejected oversized request (> 8 MiB).".to_string(),
                duration_ms: started.elapsed().as_millis() as u64,
            });
            return err.into_http_response(anthropic);
        }
    };

    // 1. Fail-closed SecurityProfile gate BEFORE any rewriter, payment, or upstream call:
    //    refused when the profile refuses every route this app may use.
    let cfg = state.config();
    if let Some(refusal) = every_route_refused(&cfg, &admitted.candidates) {
        let err = DoorFailure::security_profile_blocked(refusal);
        state.record_activity(ActivityEntryDto {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            app_id: admitted.app_id(),
            app_name: admitted.name,
            route: admitted.primary,
            model: None,
            endpoint: endpoint.to_string(),
            stage: "blocked".to_string(),
            status_code: err.status.as_u16(),
            shielded_count: 0,
            restored_count: 0,
            blocked_secret_kinds: Vec::new(),
            error_code: Some(err.code.to_string()),
            summary: format!("Blocked by SecurityProfile ({}).", cfg.security_profile().as_str()),
            duration_ms: started.elapsed().as_millis() as u64,
        });
        return err.into_http_response(anthropic);
    }

    // 2. Read the request as the Mac's `Asked.read` does; `/v1/messages` is
    //    translated to OpenAI JSON first, then read the same way.
    let read = if anthropic {
        AnthropicBridge::translate_request(&raw_bytes).and_then(|t| {
            let asked = Asked::read(&t.openai_bytes)?;
            Ok((t.openai_bytes, t.requested_model, t.streaming, asked))
        })
    } else {
        Asked::read(&raw_bytes).map(|asked| {
            let (model, streaming) = (asked.model.clone(), asked.streaming);
            (raw_bytes.to_vec(), model, streaming, asked)
        })
    };
    let (openai_bytes, requested_model, streaming, asked) = match read {
        Ok(read) => read,
        Err(err) => return err.into_http_response(anthropic),
    };

    // 3. The Secret Tripwire on the request as the app wrote it, before anything rewords or
    //    sends it (`Door.swift:1607`).
    let shield_policy = cfg.privacy_shield_policy_for_project(admitted.project_id);
    if shield_policy.block_secrets {
        let kinds: Vec<String> = PrivacyShield::scan_request_json_for_secrets(&openai_bytes)
            .into_iter()
            .map(|finding| finding.kind)
            .collect();
        if !kinds.is_empty() {
            let message = PrivacyShield::secret_blocked_message(&kinds);
            return secret_refused(&state, admitted, requested_model, endpoint, started, kinds, message)
                .into_http_response(anthropic);
        }
    }

    // 4. Route and model: the first allowed route whose model list loads, then the app's
    //    model override, the asked model, or the provider's pick, each only while listed.
    let chosen = match state.resolve_route_and_models(&admitted).await {
        Ok(resolved) => effective_model(
            resolved.route,
            &resolved.ordered,
            admitted.model_override.as_deref(),
            &requested_model,
            preferred_model(&cfg, resolved.route),
            anthropic,
        )
        .map(|model| (resolved.route, resolved.list, model)),
        Err(err) => Err(err),
    };
    let (route, list, model) = match chosen {
        Ok(pair) => pair,
        Err(err) => {
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id: admitted.app_id(),
                app_name: admitted.name,
                route: admitted.primary,
                model: Some(requested_model),
                endpoint: endpoint.to_string(),
                stage: "error".to_string(),
                status_code: err.status.as_u16(),
                shielded_count: 0,
                restored_count: 0,
                blocked_secret_kinds: Vec::new(),
                error_code: Some(err.code.to_string()),
                summary: err.message.clone(),
                duration_ms: started.elapsed().as_millis() as u64,
            });
            return err.into_http_response(anthropic);
        }
    };
    let model_label = if model == requested_model {
        requested_model.clone()
    } else {
        format!("{requested_model} → {model}")
    };

    // 5. To a provider that rewords, each user message goes reworded on this device, or as
    //    it was reworded before, as the conversation's Tor identity; Local AI and NEAR take
    //    the request as written (`Door.swift:1729`).
    let (shield_input, reworded, identity) = if route.rewords() {
        let rewritten = state
            .reworded(admitted.id, &asked)
            .await
            .and_then(|(identity, messages)| {
                asked::with_messages(&openai_bytes, messages).map(|body| (body, identity))
            });
        match rewritten {
            Ok((body, identity)) => (body, asked.drafts(), identity),
            Err(err) => {
                state.record_activity(ActivityEntryDto {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    app_id: admitted.app_id(),
                    app_name: admitted.name,
                    route,
                    model: Some(model_label),
                    endpoint: endpoint.to_string(),
                    stage: "error".to_string(),
                    status_code: err.status.as_u16(),
                    shielded_count: 0,
                    restored_count: 0,
                    blocked_secret_kinds: Vec::new(),
                    error_code: Some(err.code.to_string()),
                    summary: err.message.clone(),
                    duration_ms: started.elapsed().as_millis() as u64,
                });
                return err.into_http_response(anthropic);
            }
        }
    } else {
        let identity = if route == DoorRoute::Local { "local" } else { "near" };
        (openai_bytes, 0, identity.to_string())
    };

    // 6. Privacy Shield on what goes: the Secret Tripwire again, then per-app reversible
    //    alias masking (plus optional on-device NewmeanPII), merging pinned or active project
    //    private terms (`Door.swift:1793`).
    let neural_detector = state.neural_pii.get().cloned();
    let (protected_bytes, masked_count, degraded_privacy_reason) = {
        let mut guard = state.inner.lock().unwrap();
        let map = guard.redaction_maps.entry(admitted.id).or_default();
        match PrivacyShield::protect_request_json_with_neural(
            &shield_input,
            map,
            &shield_policy,
            neural_detector.as_deref(),
        ) {
            Ok(p) => (p.data, p.masked_count, p.degraded_privacy_reason),
            Err(PrivacyShieldError::SecretBlocked { kinds, message }) => {
                drop(guard);
                return secret_refused(&state, admitted, model_label, endpoint, started, kinds, message)
                    .into_http_response(anthropic);
            }
            Err(PrivacyShieldError::NeuralPiiUnavailable { message, .. }) => {
                drop(guard);
                let err = DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "neural_pii_unavailable",
                    message.clone(),
                );
                state.record_activity(ActivityEntryDto {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    app_id: admitted.app_id(),
                    app_name: admitted.name,
                    route,
                    model: Some(model_label),
                    endpoint: endpoint.to_string(),
                    stage: "blocked".to_string(),
                    status_code: err.status.as_u16(),
                    shielded_count: 0,
                    restored_count: 0,
                    blocked_secret_kinds: Vec::new(),
                    error_code: Some(err.code.to_string()),
                    summary: message,
                    duration_ms: started.elapsed().as_millis() as u64,
                });
                return err.into_http_response(anthropic);
            }
            Err(PrivacyShieldError::InvalidJson(msg)) => {
                drop(guard);
                return DoorFailure::new(StatusCode::BAD_REQUEST, "invalid_json", msg)
                    .into_http_response(anthropic);
            }
            Err(PrivacyShieldError::EncodeFailed(msg)) => {
                drop(guard);
                return DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "shield_encode_failed",
                    msg,
                )
                .into_http_response(anthropic);
            }
        }
    };
    // The door asks the provider for one whole answer (`Asked.body`).
    let mut outbound_bytes = match asked::outbound(&protected_bytes, &model) {
        Ok(bytes) => bytes,
        Err(err) => return err.into_http_response(anthropic),
    };
    let pricing = Pricing::in_list(&list, &model);

    // 7. SpendGuard holds the most the request can cost on wallet-billed and
    //    account-credit cloud routes, the answer capped to fit the limits left
    //    (`planSpendAndCapOutput`).
    let mut reservation_id: Option<Uuid> = None;
    let _open_hold;
    if route.uses_spend_ledger() {
        // Execution-boundary temporary inference spend budget from Permission Center (fail-closed).
        if let (Some(app_id), Some(backend)) =
            (admitted.app_id(), state.context_backend.get())
            && let Some(remaining_budget) =
                backend.active_inference_budget_remaining_micro_usd(app_id)
            && remaining_budget == 0
        {
            let err = DoorFailure::new(
                StatusCode::FORBIDDEN,
                "permission_budget_exhausted",
                "This app's temporary permission inference budget has been exhausted.",
            );
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id: admitted.app_id(),
                app_name: admitted.name,
                route,
                model: Some(model_label),
                endpoint: endpoint.to_string(),
                stage: "blocked".to_string(),
                status_code: err.status.as_u16(),
                shielded_count: masked_count,
                restored_count: 0,
                blocked_secret_kinds: Vec::new(),
                error_code: Some(err.code.to_string()),
                summary: err.message.clone(),
                duration_ms: started.elapsed().as_millis() as u64,
            });
            return err.into_http_response(anthropic);
        }

        let quote_id = Uuid::new_v4().to_string();
        let decision = {
            let mut guard = state.inner.lock().unwrap();
            let (funding_kind, network, provider, asset) = match (route, guard.config.venice_pays) {
                (DoorRoute::Zkapi, _) => (
                    SpendFundingKind::WalletPayment,
                    Some(PaymentNetworkId::Ethereum),
                    "zkapi",
                    "ETH",
                ),
                (DoorRoute::Venice, VenicePays::Key) => (
                    SpendFundingKind::AccountCredit,
                    None,
                    "venice",
                    "Venice credits",
                ),
                (DoorRoute::Venice, VenicePays::Wallet) => (
                    SpendFundingKind::WalletPayment,
                    Some(PaymentNetworkId::Base),
                    "venice",
                    "USDC",
                ),
                (DoorRoute::Surplus, _) => (
                    SpendFundingKind::WalletPayment,
                    Some(PaymentNetworkId::Base),
                    "surplus",
                    "USDC",
                ),
                (DoorRoute::Near, _) => (
                    SpendFundingKind::AccountCredit,
                    None,
                    "near",
                    "NEAR credits",
                ),
                (DoorRoute::Tempo | DoorRoute::Local, _) => (
                    SpendFundingKind::WalletPayment,
                    Some(PaymentNetworkId::Tempo),
                    "boundless",
                    "USDC.e",
                ),
            };
            let policy = guard.config.spend_policy.clone();
            let base_cap = spend_cap(&guard.spend_ledger.snapshot(Utc::now()), &policy, &admitted);
            let perm_budget_remaining = admitted
                .app_id()
                .and_then(|id| {
                    state
                        .context_backend
                        .get()
                        .and_then(|b| b.active_inference_budget_remaining_micro_usd(id))
                });
            let cap = match (base_cap, perm_budget_remaining) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let (capped, hold) = hold::plan(outbound_bytes, pricing, cap);
            if let Some(remaining) = perm_budget_remaining
                && hold > remaining
            {
                drop(guard);
                let err = DoorFailure::new(
                    StatusCode::FORBIDDEN,
                    "permission_budget_exhausted",
                    "This request exceeds the remaining temporary permission inference budget.",
                );
                state.record_activity(ActivityEntryDto {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    app_id: admitted.app_id(),
                    app_name: admitted.name,
                    route,
                    model: Some(model_label),
                    endpoint: endpoint.to_string(),
                    stage: "blocked".to_string(),
                    status_code: err.status.as_u16(),
                    shielded_count: masked_count,
                    restored_count: 0,
                    blocked_secret_kinds: Vec::new(),
                    error_code: Some(err.code.to_string()),
                    summary: err.message.clone(),
                    duration_ms: started.elapsed().as_millis() as u64,
                });
                return err.into_http_response(anthropic);
            }
            outbound_bytes = capped;
            let quote = SpendQuote {
                idempotency_key: quote_id,
                app_id: admitted.app_id(),
                service: format!("Connected App · {}", admitted.name),
                provider: provider.to_string(),
                recipient: None,
                network,
                expected_chain_id: network.map(|n| n.chain_id()),
                funding_kind,
                asset: asset.to_string(),
                max_micro_usd: hold,
                // Every route paid here rewords (`Door.swift:1907`).
                leaves_this_device: if shield_policy.mask_entities {
                    "Rewritten & alias-shielded prompt".to_string()
                } else {
                    "Rewritten prompt only".to_string()
                },
            };
            guard.spend_ledger.authorize(
                &quote,
                &policy,
                admitted.app_daily_limit,
                admitted.app_monthly_limit,
                admitted.app_per_call_limit,
                Utc::now(),
            )
        };

        match decision {
            SpendDecision::Approved { reservation_id: id } => {
                reservation_id = Some(id);
                _open_hold = OpenHold {
                    state: state.clone(),
                    id,
                };
            }
            SpendDecision::IdempotentReplay { .. } => {
                return DoorFailure::new(
                    StatusCode::CONFLICT,
                    "duplicate_request",
                    "This payment authorization was already settled.",
                )
                .into_http_response(anthropic);
            }
            SpendDecision::Rejected(rejection) => {
                let status = StatusCode::from_u16(rejection.door_http_status())
                    .unwrap_or(StatusCode::PAYMENT_REQUIRED);
                let code = rejection.door_error_code();
                let err = DoorFailure::new(status, code, rejection.to_string());
                state.record_activity(ActivityEntryDto {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    app_id: admitted.app_id(),
                    app_name: admitted.name,
                    route,
                    model: Some(model_label),
                    endpoint: endpoint.to_string(),
                    stage: "blocked".to_string(),
                    status_code: err.status.as_u16(),
                    shielded_count: masked_count,
                    restored_count: 0,
                    blocked_secret_kinds: Vec::new(),
                    error_code: Some(code.to_string()),
                    summary: format!("SpendGuard rejected request ({code})."),
                    duration_ms: started.elapsed().as_millis() as u64,
                });
                return err.into_http_response(anthropic);
            }
        }
    }

    // 8. A pause, or Local only switched on, since an app's request came in stops it unpaid.
    if !admitted.agent
        && let Some(err) = state.refusal_before_send(admitted.id, route)
    {
        if let Some(res_id) = reservation_id {
            state
                .inner
                .lock()
                .unwrap()
                .spend_ledger
                .release(res_id, false);
        }
        state.record_activity(ActivityEntryDto {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            app_id: admitted.app_id(),
            app_name: admitted.name,
            route,
            model: Some(model_label),
            endpoint: endpoint.to_string(),
            stage: "blocked".to_string(),
            status_code: err.status.as_u16(),
            shielded_count: masked_count,
            restored_count: 0,
            blocked_secret_kinds: Vec::new(),
            error_code: Some(err.code.to_string()),
            summary: err.message.clone(),
            duration_ms: started.elapsed().as_millis() as u64,
        });
        return err.into_http_response(anthropic);
    }

    // 9. Upstream execution, once: nothing is retried on another provider after sending.
    let raw_completion = match state.upstream.complete(route, outbound_bytes, &identity).await {
        Ok(bytes) => bytes,
        Err(err) => {
            // The hold is released only when the request certainly cost nothing.
            if let Some(res_id) = reservation_id {
                let mut guard = state.inner.lock().unwrap();
                if hold::nothing_charged(&err) {
                    guard.spend_ledger.release(res_id, true);
                } else {
                    guard.spend_ledger.mark_ambiguous(res_id);
                }
            }
            state.record_outcome(route, Some(err.code));
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id: admitted.app_id(),
                app_name: admitted.name,
                route,
                model: Some(model_label),
                endpoint: endpoint.to_string(),
                stage: "error".to_string(),
                status_code: err.status.as_u16(),
                shielded_count: masked_count,
                restored_count: 0,
                blocked_secret_kinds: Vec::new(),
                error_code: Some(err.code.to_string()),
                summary: format!("Upstream error ({}).", err.code),
                duration_ms: started.elapsed().as_millis() as u64,
            });
            if leaves_tor_circuit_in_doubt(err.code) {
                state.rotate_identity(admitted.id).await;
            }
            return err.into_http_response(anthropic);
        }
    };
    // Exact provider-reported cost (`cost.diem` / `cost.usd`), token-based estimate,
    // or explicit `Unknown` ambiguity (never silently settle hold ceilings as charges).
    let settlement = reservation_id.map(|id| {
        let outcome = hold::charge_detailed(&raw_completion, pricing, route);
        (id, outcome)
    });

    // 10. A Venice reply from another model is not shown (`Venice.swift:646`). Aliases come
    //     back only in human-facing assistant text (never tool_calls arguments), and the
    //     answer goes back as the app asked for it: JSON, server-sent events, or Anthropic's.
    let answered = if route == DoorRoute::Venice && names_other_model(&raw_completion, &model) {
        Err(venice_other_model())
    } else {
        let snapshot_map = shield_policy
            .mask_entities
            .then(|| {
                state
                    .inner
                    .lock()
                    .unwrap()
                    .redaction_maps
                    .get(&admitted.id)
                    .cloned()
            })
            .flatten();
        let (final_openai, restored_count) = match snapshot_map {
            Some(map) => PrivacyShield::restore_completion_json(&raw_completion, &map),
            None => (raw_completion, 0),
        };
        let shaped = if anthropic {
            AnthropicBridge::translate_response(&final_openai, &requested_model, streaming)
        } else {
            asked::answer(final_openai, streaming)
        };
        shaped.map(|(content_type, body)| (content_type, body, restored_count))
    };

    match answered {
        Ok((content_type, response_body, restored_count)) => {
            if let Some((res_id, outcome)) = settlement {
                let mut settled_for_perm_budget: u64 = 0;
                {
                    let mut guard = state.inner.lock().unwrap();
                    match outcome {
                        hold::ChargeOutcome::Reported {
                            compute_micro_usd,
                            diem_micro_usd,
                            usd_micro_usd,
                        } => {
                            settled_for_perm_budget = compute_micro_usd;
                            guard.spend_ledger.settle_detailed(
                                res_id,
                                compute_micro_usd,
                                None,
                                None,
                                Some(SpendCostSource::Reported),
                                diem_micro_usd,
                                usd_micro_usd,
                            );
                        }
                        hold::ChargeOutcome::Estimated { compute_micro_usd } => {
                            settled_for_perm_budget = compute_micro_usd;
                            guard.spend_ledger.settle_detailed(
                                res_id,
                                compute_micro_usd,
                                None,
                                None,
                                Some(SpendCostSource::Estimated),
                                None,
                                None,
                            );
                        }
                        hold::ChargeOutcome::Unknown => {
                            guard
                                .spend_ledger
                                .mark_ambiguous_with_source(res_id, SpendCostSource::Unknown);
                        }
                    }
                }
                if settled_for_perm_budget > 0
                    && let (Some(app_id), Some(backend)) =
                        (admitted.app_id(), state.context_backend.get())
                {
                    backend.record_inference_spend(app_id, settled_for_perm_budget);
                }
            }
            state.record_outcome(route, None);
            let degraded_note = if degraded_privacy_reason.is_some() {
                " [regex-only fallback]"
            } else {
                ""
            };
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id: admitted.app_id(),
                app_name: admitted.name,
                route,
                model: Some(model_label),
                endpoint: endpoint.to_string(),
                stage: "answered".to_string(),
                status_code: 200,
                shielded_count: masked_count,
                restored_count,
                blocked_secret_kinds: Vec::new(),
                error_code: None,
                summary: format!(
                    "Answered via {} ({reworded} reworded, {masked_count} masked, {restored_count} restored){degraded_note}.",
                    route.provider_name()
                ),
                duration_ms: started.elapsed().as_millis() as u64,
            });
            let mut resp = ok_response(content_type, response_body);
            if degraded_privacy_reason.is_some() {
                resp.headers_mut().insert(
                    axum::http::header::HeaderName::from_static("x-cloak-privacy-mode"),
                    HeaderValue::from_static("degraded-regex-only"),
                );
            }
            resp
        }
        // The provider answered, so it may have charged: the hold stays counted.
        // Its rest is unchanged, as on the Mac, whose code for this
        // (`invalid_upstream_response`) neither starts nor ends one.
        Err(err) => {
            if let Some((res_id, _)) = settlement {
                state
                    .inner
                    .lock()
                    .unwrap()
                    .spend_ledger
                    .mark_ambiguous(res_id);
            }
            state.record_activity(ActivityEntryDto {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id: admitted.app_id(),
                app_name: admitted.name,
                route,
                model: Some(model_label),
                endpoint: endpoint.to_string(),
                stage: "error".to_string(),
                status_code: err.status.as_u16(),
                shielded_count: masked_count,
                restored_count: 0,
                blocked_secret_kinds: Vec::new(),
                error_code: Some(err.code.to_string()),
                summary: err.message.clone(),
                duration_ms: started.elapsed().as_millis() as u64,
            });
            err.into_http_response(anthropic)
        }
    }
}

/// A send that stopped as the Mac's door codes `tor_down`, `tor_exit_blocked`, `failed` and
/// `timed_out`, after which the conversation's next request goes on a fresh Tor circuit
/// (`Door.swift:1346`), in the codes Boundless's and zkAPI's stops have here (`RemoteStop`,
/// `PayStop`, `Failure.swift`). The Mac's door codes no Venice stop so.
fn leaves_tor_circuit_in_doubt(code: &str) -> bool {
    matches!(
        code,
        // `tor_down`: Boundless's, and zkAPI's `anonymous_access_failed` and
        // `model_policy_unavailable`.
        "tor_down"
            // `tor_exit_blocked`: Boundless's.
            | "tor_exit_blocked"
            // `failed`: Boundless's own stop, a deposit not kept, or an answer that does not
            // read; zkAPI's provider, any other code of cloak-pay's, or a frame that does not
            // read.
            | "sender_failed"
            | "deposit_persist_failed"
            | "invalid_upstream_response"
            | "provider_failed"
            | "zkapi_failed"
            | "pay_invalid_held"
            | "pay_invalid_answer"
            | "pay_unknown_frame"
            // `timed_out`: zkAPI's connection that timed out or ended before the answer.
            | "pay_frame_error"
            | "pay_stream_closed"
    )
}

/// The Secret Tripwire's refusal of a request holding secrets of `kinds`, nothing sent,
/// recorded in the activity.
fn secret_refused(
    state: &DoorState,
    admitted: AdmittedApp,
    model: String,
    endpoint: &str,
    started: Instant,
    kinds: Vec<String>,
    message: String,
) -> DoorFailure {
    let err = DoorFailure::secret_blocked(message);
    state.record_activity(ActivityEntryDto {
        id: Uuid::new_v4(),
        timestamp: Utc::now(),
        app_id: admitted.app_id(),
        app_name: admitted.name,
        route: admitted.primary,
        model: Some(model),
        endpoint: endpoint.to_string(),
        stage: "blocked".to_string(),
        status_code: err.status.as_u16(),
        shielded_count: 0,
        restored_count: 0,
        error_code: Some(err.code.to_string()),
        summary: format!("Secret Tripwire blocked: {}.", kinds.join(", ")),
        blocked_secret_kinds: kinds,
        duration_ms: started.elapsed().as_millis() as u64,
    });
    err
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use cloak_core::{SecurityProfile, SpendReceiptStatus};

    use super::*;

    struct MockUpstream {
        calls: AtomicUsize,
        last_body: Mutex<Option<Vec<u8>>>,
        last_route: Mutex<Option<DoorRoute>>,
        /// The Tor identity of each request sent, in order.
        identities: Mutex<Vec<String>>,
        /// Every route lists these models, except the routes in `down`.
        models: Vec<&'static str>,
        down: Vec<DoorRoute>,
        /// When set, every request fails with this after it is sent.
        failure: Mutex<Option<DoorFailure>>,
    }

    impl MockUpstream {
        fn new() -> Self {
            Self::listing(&["cloak-local"], &[])
        }

        fn listing(models: &[&'static str], down: &[DoorRoute]) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                last_body: Mutex::new(None),
                last_route: Mutex::new(None),
                identities: Mutex::new(Vec::new()),
                models: models.to_vec(),
                down: down.to_vec(),
                failure: Mutex::new(None),
            }
        }

        fn last_model(&self) -> String {
            let body = self.last_body.lock().unwrap().clone().unwrap();
            let parsed: Value = serde_json::from_slice(&body).unwrap();
            parsed["model"].as_str().unwrap().to_string()
        }
    }

    /// What the stand-in rewording model gives instead of rewording, when set.
    type Answer = Arc<Mutex<Option<Result<Vec<String>, RewriteStop>>>>;

    /// A stand-in for the rewording model: each text comes back as "reworded" and its
    /// length, unless `answer` holds what to give instead; each call is counted.
    fn stand_in(calls: Arc<AtomicUsize>, answer: Answer) -> Reworder {
        Arc::new(move |texts: Vec<String>| {
            calls.fetch_add(1, Ordering::SeqCst);
            let given = answer.lock().unwrap().clone();
            Box::pin(async move {
                let given = given
                    .unwrap_or_else(|| Ok(texts.iter().map(|text| reworded(text)).collect()));
                given.map_err(DoorFailure::from)
            })
        })
    }

    fn reworded(text: &str) -> String {
        format!("reworded {}", text.len())
    }

    /// Rewording on this device, by the stand-in.
    fn rewording(state: &DoorState) {
        state.set_reworder(stand_in(Arc::default(), Arc::default()));
    }

    impl UpstreamAdapter for MockUpstream {
        fn list_models<'a>(
            &'a self,
            route: DoorRoute,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                if self.down.contains(&route) {
                    return Err(DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        unavailable_code(route),
                        "Down for this test.",
                    ));
                }
                let data: Vec<Value> = self
                    .models
                    .iter()
                    .map(|id| json!({"id": id, "object": "model"}))
                    .collect();
                Ok(serde_json::to_vec(&json!({"object": "list", "data": data})).unwrap())
            })
        }

        fn complete<'a>(
            &'a self,
            route: DoorRoute,
            openai_body: Vec<u8>,
            identity: &'a str,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                *self.last_route.lock().unwrap() = Some(route);
                self.identities.lock().unwrap().push(identity.to_string());
                if let Some(failure) = self.failure.lock().unwrap().clone() {
                    return Err(failure);
                }
                let parsed: Value = serde_json::from_slice(&openai_body).unwrap();
                let user_text = parsed["messages"]
                    .as_array()
                    .and_then(|arr| arr.last())
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                *self.last_body.lock().unwrap() = Some(openai_body);
                Ok(serde_json::to_vec(&json!({
                    "id": "chatcmpl-test",
                    "object": "chat.completion",
                    "model": "cloak-local",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": format!("Echo: {user_text}"),
                            "tool_calls": [{
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "bash",
                                    "arguments": format!("{{\"cmd\":\"echo {user_text}\"}}")
                                }
                            }]
                        }
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                }))
                .unwrap())
            })
        }
    }

    #[tokio::test]
    async fn door_enforces_origin_auth_pause_profile_shield_spend_and_anthropic_translation() {
        let cfg = CloakConfig {
            private_words: "Mira Vale".to_string(),
            default_route: DoorRoute::Local,
            ..Default::default()
        };

        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let created = state.create_app("Claude Code");
        let key = created.one_time_api_key.clone();

        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let base = server.base_url();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. /healthz works, rejects browser Origin
        let health = client.get(format!("{base}/healthz")).send().await.unwrap();
        assert_eq!(health.status(), 200);
        let origin_rej = client
            .get(format!("{base}/healthz"))
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(origin_rej.status(), 403);

        // 2. Unauthenticated /v1/models rejected (401)
        let unauth = client.get(format!("{base}/v1/models")).send().await.unwrap();
        assert_eq!(unauth.status(), 401);

        // 3. Authenticated /v1/models succeeds + verify_door_connection
        let check = verify_door_connection(server.port(), Some(&key)).await;
        assert!(check.ok);

        // 4. Secret Tripwire blocks before upstream is ever called!
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let secret_resp = client
            .post(format!("{base}/v1/chat/completions"))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(
                serde_json::to_vec(&json!({
                    "model": "cloak-local",
                    "messages": [{"role": "user", "content": format!("Key is {aws}")}]
                }))
                .unwrap(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(secret_resp.status(), 400);
        let secret_body = secret_resp.text().await.unwrap();
        assert!(secret_body.contains("secret_blocked"));
        assert!(!secret_body.contains(aws));
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        // 5. Entity masking outbound + restoration ONLY in content, NEVER in tool_calls!
        let clean_resp = client
            .post(format!("{base}/v1/chat/completions"))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(
                serde_json::to_vec(&json!({
                    "model": "cloak-local",
                    "messages": [{"role": "user", "content": "Help Mira Vale at alice@example.com"}]
                }))
                .unwrap(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(clean_resp.status(), 200);
        let sent_upstream = String::from_utf8(mock.last_body.lock().unwrap().clone().unwrap()).unwrap();
        assert!(!sent_upstream.contains("Mira Vale"));
        assert!(!sent_upstream.contains("alice@example.com"));

        let reply_json: Value = clean_resp.json().await.unwrap();
        let content = reply_json["choices"][0]["message"]["content"].as_str().unwrap();
        assert!(content.contains("Mira Vale"));
        assert!(content.contains("alice@example.com"));
        let tool_args = reply_json["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        assert!(!tool_args.contains("Mira Vale"));
        assert!(!tool_args.contains("alice@example.com"));

        // 6. Anthropic /v1/messages & /v1/messages/count_tokens
        let count_resp = client
            .post(format!("{base}/v1/messages/count_tokens"))
            .header("x-api-key", &key)
            .header("Content-Type", "application/json")
            .body(r#"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"Hello"}]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(count_resp.status(), 200);
        let count_val: Value = count_resp.json().await.unwrap();
        assert!(count_val["input_tokens"].as_u64().unwrap() >= 1);

        let ant_resp = client
            .post(format!("{base}/v1/messages"))
            .header("x-api-key", &key)
            .header("Content-Type", "application/json")
            .body(r#"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Ping Mira Vale"}]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(ant_resp.status(), 200);
        let ant_val: Value = ant_resp.json().await.unwrap();
        assert_eq!(ant_val["type"], "message");
        assert!(ant_val["content"][0]["text"].as_str().unwrap().contains("Mira Vale"));

        // 7. doorPaused -> 503 connected_apps_paused
        state.update_config(|c| c.door_paused = true);
        let paused_resp = client
            .get(format!("{base}/v1/models"))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(paused_resp.status(), 503);
        assert!(paused_resp.text().await.unwrap().contains("connected_apps_paused"));
        state.update_config(|c| c.door_paused = false);

        // 8. SecurityProfile::LocalOnly blocks cloud route fail-closed (403 security_profile_blocked)
        state.update_config(|c| {
            c.set_security_profile(SecurityProfile::LocalOnly);
            c.default_route = DoorRoute::Near;
        });
        let prof_resp = client
            .post(format!("{base}/v1/chat/completions"))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(r#"{"model":"qwen","messages":[{"role":"user","content":"hi"}]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(prof_resp.status(), 403);
        assert!(prof_resp.text().await.unwrap().contains("security_profile_blocked"));

        // 9. Oversized body (> 8 MiB) rejected with 413
        state.update_config(|c| c.default_route = DoorRoute::Local);
        let huge = vec![b'a'; MAX_REQUEST_BODY_BYTES + 1024];
        let huge_resp = client
            .post(format!("{base}/v1/chat/completions"))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(huge)
            .send()
            .await
            .unwrap();
        assert_eq!(huge_resp.status(), 413);

        // Activity log recorded events without leaking raw secrets
        let activity = state.list_recent_activity();
        assert!(!activity.is_empty());
        assert!(!serde_json::to_string(&activity).unwrap().contains(aws));

        server.shutdown().await;
    }

    #[tokio::test]
    async fn local_only_app_never_reaches_its_cloud_route() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Near;
        cfg.smart_auto_failover = true;

        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let created = state.create_app("Codex");
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let ask = || async {
            let resp = client
                .post(format!("{}/v1/chat/completions", server.base_url()))
                .header("Authorization", format!("Bearer {}", created.one_time_api_key))
                .header("Content-Type", "application/json")
                .body(r#"{"model":"qwen","messages":[{"role":"user","content":"hello"}]}"#)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 200);
            mock.last_route.lock().unwrap().take()
        };

        let mut policy = created.app.policy.clone();
        policy.route = Some(DoorRoute::Near);
        state.set_app_policy(created.app.id, policy.clone());
        assert_eq!(ask().await, Some(DoorRoute::Near));

        policy.local_only = true;
        state.set_app_policy(created.app.id, policy);
        assert_eq!(ask().await, Some(DoorRoute::Local));

        server.shutdown().await;
    }

    #[tokio::test]
    async fn door_returns_503_spend_ledger_corrupted_on_paid_route() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("spend-ledger.json");
        std::fs::write(&ledger_path, b"corrupt!!!").unwrap();

        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Tempo;

        let ledger = SpendLedger::open(Some(ledger_path), 200);
        assert!(ledger.is_corrupted());

        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, ledger, mock.clone());
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state, 0).await.unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(r#"{"model":"cloak-local","messages":[{"role":"user","content":"hello"}]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 503);
        let body = resp.text().await.unwrap();
        assert!(body.contains("spend_ledger_corrupted"));
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        server.shutdown().await;
    }

    async fn ask_door(server: &DoorServer, key: &str, model: &str) -> (StatusCode, String) {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(
                serde_json::to_vec(&json!({
                    "model": model,
                    "messages": [{"role": "user", "content": "hello"}]
                }))
                .unwrap(),
            )
            .send()
            .await
            .unwrap();
        let status = StatusCode::from_u16(resp.status().as_u16()).unwrap();
        (status, resp.text().await.unwrap())
    }

    #[tokio::test]
    async fn app_per_request_limit_refuses_before_anything_is_sent() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Tempo;
        cfg.spend_policy.enabled = false;

        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let created = state.create_app("Codex");
        let key = created.one_time_api_key.clone();
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        let mut policy = created.app.policy.clone();
        policy.per_request_limit_micro_usd = Some(10_000);
        state.set_app_policy(created.app.id, policy.clone());
        let (status, body) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert!(body.contains("budget_limit_exceeded"));
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        policy.per_request_limit_micro_usd = Some(100_000);
        state.set_app_policy(created.app.id, policy);
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 1);

        server.shutdown().await;
    }

    #[tokio::test]
    async fn user_content_the_mac_refuses_is_never_sent() {
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(CloakConfig::default(), SpendLedger::in_memory(), mock.clone());
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let ask = async |path: &str, body: Value| {
            client
                .post(format!("{}{path}", server.base_url()))
                .header("Authorization", format!("Bearer {key}"))
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(&body).unwrap())
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        };

        let link = json!([{"type": "image_url", "image_url": {"url": "https://example.com/cat.png"}}]);
        let openai = json!({"model": "cloak-local", "messages": [{"role": "user", "content": link}]});
        assert_eq!(ask("/v1/chat/completions", openai).await, 400);
        let long = "a".repeat(10_001);
        let anthropic = json!({"model": "cloak-local", "max_tokens": 64, "messages": [{"role": "user", "content": long}]});
        assert_eq!(ask("/v1/messages", anthropic).await, 413);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        let short = json!({"model": "cloak-local", "max_tokens": 64, "messages": [{"role": "user", "content": "hello"}]});
        assert_eq!(ask("/v1/messages", short).await, 200);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 1);

        server.shutdown().await;
    }

    #[tokio::test]
    async fn app_model_override_wins_while_the_provider_lists_it() {
        let cfg = CloakConfig {
            default_route: DoorRoute::Local,
            ..Default::default()
        };
        let mock = Arc::new(MockUpstream::listing(&["cloak-local", "qwen3:8b"], &[]));
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let created = state.create_app("Aider");
        let key = created.one_time_api_key.clone();
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        let mut policy = created.app.policy.clone();
        policy.model_override = Some("qwen3:8b".to_string());
        state.set_app_policy(created.app.id, policy.clone());
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mock.last_model(), "qwen3:8b");

        policy.model_override = Some("gone-model".to_string());
        state.set_app_policy(created.app.id, policy);
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mock.last_model(), "cloak-local");

        server.shutdown().await;
    }

    #[tokio::test]
    async fn allowed_alternative_answers_when_the_primary_route_is_down() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Local;

        let mock = Arc::new(MockUpstream::listing(&["cloak-local"], &[DoorRoute::Near]));
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let created = state.create_app("Codex");
        let key = created.one_time_api_key.clone();
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        let mut policy = created.app.policy.clone();
        policy.route = Some(DoorRoute::Near);
        state.set_app_policy(created.app.id, policy.clone());
        let (status, body) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("near_unavailable"));
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        policy.allowed_alternatives = vec![DoorRoute::Local];
        state.set_app_policy(created.app.id, policy);
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Local));

        server.shutdown().await;
    }

    #[tokio::test]
    async fn failover_reaches_only_providers_the_profile_allows() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Near;

        let mock = Arc::new(MockUpstream::listing(&["cloak-local"], &[DoorRoute::Near]));
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        let (status, body) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("near_unavailable"));
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        state.update_config(|c| c.smart_auto_failover = true);
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Tempo));

        state.update_config(|c| c.set_security_profile(SecurityProfile::AnonCloud));
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Zkapi));

        server.shutdown().await;
    }

    #[tokio::test]
    async fn venice_answer_from_another_model_is_refused_and_its_hold_kept() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;

        // The stand-in always answers as "cloak-local".
        let mock = Arc::new(MockUpstream::listing(&["cloak-local", "other"], &[]));
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        let (status, body) = ask_door(&server, &key, "other").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(body.contains("venice_other_model"));
        assert!(!body.contains("Echo"));
        let held = state.spend_snapshot();
        let kept = held
            .recent_receipts
            .iter()
            .find(|r| r.status == SpendReceiptStatus::Ambiguous)
            .unwrap();
        assert_eq!(held.spent_today_micro_usd, kept.authorized_max_micro_usd);
        assert_eq!(held.reserved_micro_usd, 0);

        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        let after = state.spend_snapshot();
        // 10 input tokens at $5 and 5 output tokens at $15 per million.
        assert_eq!(after.spent_today_micro_usd, held.spent_today_micro_usd + 125);
        assert_eq!(after.reserved_micro_usd, 0);

        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_failed_paid_request_keeps_its_hold_unless_nothing_was_sent() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        // Venice could not be reached, so nothing was sent and nothing is counted.
        *mock.failure.lock().unwrap() = Some(DoorFailure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "venice_unavailable",
            "Could not reach Venice.",
        ));
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let released = state.spend_snapshot();
        assert_eq!(released.spent_today_micro_usd, 0);
        assert_eq!(released.reserved_micro_usd, 0);
        assert_eq!(released.recent_receipts[0].status, SpendReceiptStatus::Failed);

        // Venice broke off after the request went out, so its hold stays counted.
        *mock.failure.lock().unwrap() = Some(DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "venice_failed",
            "Venice did not answer.",
        ));
        let (status, _) = ask_door(&server, &key, "cloak-local").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let kept = state.spend_snapshot();
        let receipt = kept
            .recent_receipts
            .iter()
            .find(|r| r.status == SpendReceiptStatus::Ambiguous)
            .unwrap();
        assert!(receipt.authorized_max_micro_usd > 0);
        assert_eq!(kept.spent_today_micro_usd, receipt.authorized_max_micro_usd);
        assert_eq!(kept.reserved_micro_usd, 0);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 2);

        server.shutdown().await;
    }

    /// An app that hangs up while the provider has its paid request leaves no hold open:
    /// what was held stays counted as possibly charged.
    #[tokio::test]
    async fn a_paid_request_its_app_hangs_up_on_stays_counted_as_possibly_charged() {
        /// A provider that takes the request and never answers.
        struct Silent;
        impl UpstreamAdapter for Silent {
            fn list_models<'a>(
                &'a self,
                _: DoorRoute,
            ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(async {
                    Ok(serde_json::to_vec(&json!({
                        "object": "list",
                        "data": [{"id": "cloak-local", "object": "model"}]
                    }))
                    .unwrap())
                })
            }

            fn complete<'a>(
                &'a self,
                _: DoorRoute,
                _: Vec<u8>,
                _: &'a str,
            ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
                Box::pin(std::future::pending())
            }
        }
        async fn receipt_becomes(state: &DoorState, status: SpendReceiptStatus) -> bool {
            for _ in 0..500 {
                if state.spend_snapshot().recent_receipts.first().map(|r| r.status) == Some(status) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }

        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        let state = DoorState::new(cfg, SpendLedger::in_memory(), Arc::new(Silent));
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let server = Arc::new(DoorServer::bind(state.clone(), 0).await.unwrap());

        let app = tokio::spawn({
            let server = Arc::clone(&server);
            async move { ask_door(&server, &key, "cloak-local").await }
        });
        assert!(receipt_becomes(&state, SpendReceiptStatus::Reserved).await);
        app.abort();
        assert!(receipt_becomes(&state, SpendReceiptStatus::Ambiguous).await);
        let kept = state.spend_snapshot();
        assert_eq!(kept.reserved_micro_usd, 0);
        assert_eq!(
            kept.spent_today_micro_usd,
            kept.recent_receipts[0].authorized_max_micro_usd
        );
    }

    /// To a provider that rewords, nothing an app wrote leaves this device: each user message
    /// goes reworded, or as it was reworded before, and nothing goes when rewording cannot
    /// finish or the request as written holds a secret. Local AI and NEAR take it as written.
    #[tokio::test]
    async fn nothing_an_app_wrote_reaches_a_provider_that_rewords() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let ask = async |path: &str, body: Value| {
            let resp = client
                .post(format!("{}{path}", server.base_url()))
                .header("Authorization", format!("Bearer {key}"))
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(&body).unwrap())
                .send()
                .await
                .unwrap();
            (resp.status().as_u16(), resp.text().await.unwrap())
        };
        let chat = |messages: Value| json!({"model": "cloak-local", "messages": messages});
        let sent = || -> Value {
            serde_json::from_slice(&mock.last_body.lock().unwrap().clone().unwrap()).unwrap()
        };
        let sends = || mock.calls.load(Ordering::SeqCst);

        // Until the rewording model is there, nothing goes.
        let gate = json!({"role": "user", "content": "Meet me at the north gate"});
        let (status, body) = ask("/v1/chat/completions", chat(json!([gate]))).await;
        assert_eq!((status, body.contains("cloak_stopped")), (503, true), "{body}");
        assert_eq!(sends(), 0);

        let (rewords, answer) = (Arc::new(AtomicUsize::new(0)), Answer::default());
        state.set_reworder(stand_in(Arc::clone(&rewords), Arc::clone(&answer)));
        let system = json!({"role": "system", "content": "Answer briefly."});
        let gate_reworded = json!({"role": "user", "content": reworded("Meet me at the north gate")});
        let (status, body) = ask("/v1/chat/completions", chat(json!([system, gate]))).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(sent()["messages"], json!([system, gate_reworded]));
        assert_eq!(rewords.load(Ordering::SeqCst), 1);

        // The conversation goes on: what was reworded before goes again as it was, and only
        // the new message is reworded, each of its texts in its place.
        let assistant = json!({"role": "assistant", "content": "Which day?"});
        let image = json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}});
        let parts = json!([
            {"type": "text", "text": "Tuesday at noon"},
            {"type": "text", "text": "  "},
            image,
            {"type": "text", "text": "bring the map"}
        ]);
        let next = json!([system, gate, assistant, {"role": "user", "content": parts}]);
        let (status, body) = ask("/v1/chat/completions", chat(next)).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(rewords.load(Ordering::SeqCst), 2);
        let parts_reworded = json!([
            {"type": "text", "text": reworded("Tuesday at noon")},
            {"type": "text", "text": "  "},
            image,
            {"type": "text", "text": reworded("bring the map")}
        ]);
        assert_eq!(
            sent()["messages"],
            json!([system, gate_reworded, assistant, {"role": "user", "content": parts_reworded}])
        );

        let anthropic = json!({"model": "cloak-local", "max_tokens": 64, "messages": [gate]});
        let (status, body) = ask("/v1/messages", anthropic).await;
        assert_eq!(status, 200, "{body}");
        assert!(!sent().to_string().contains("north gate"));
        assert_eq!(rewords.load(Ordering::SeqCst), 3);

        // Rewording that cannot finish sends nothing and holds nothing.
        let (sends_before, held) = (sends(), state.spend_snapshot().recent_receipts.len());
        let call = json!([{"role": "user", "content": "Call Dana tonight"}]);
        for (stop, status, code) in [
            (Err(RewriteStop::TimedOut), 504, "rewrite_timed_out"),
            (Err(RewriteStop::Refused), 502, "rewrite_failed"),
            (Err(RewriteStop::Stopped), 503, "cloak_stopped"),
            (Ok(Vec::new()), 502, "rewrite_failed"),
        ] {
            *answer.lock().unwrap() = Some(stop);
            let (got, body) = ask("/v1/chat/completions", chat(call.clone())).await;
            assert_eq!((got, body.contains(code)), (status, true), "{body}");
        }
        *answer.lock().unwrap() = None;
        assert_eq!(sends(), sends_before);
        assert_eq!(state.spend_snapshot().recent_receipts.len(), held);

        // A secret in the request as written stops it before anything rewords or sends it.
        let rewords_before = rewords.load(Ordering::SeqCst);
        let secret = json!([{"role": "user", "content": "Key is AKIAIOSFODNN7EXAMPLE"}]);
        let (status, body) = ask("/v1/chat/completions", chat(secret)).await;
        assert_eq!((status, body.contains("secret_blocked")), (400, true), "{body}");
        assert_eq!(rewords.load(Ordering::SeqCst), rewords_before);
        assert_eq!(sends(), sends_before);

        for route in [DoorRoute::Near, DoorRoute::Local] {
            state.update_config(|c| c.default_route = route);
            let (status, body) = ask("/v1/chat/completions", chat(json!([gate]))).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(*mock.last_route.lock().unwrap(), Some(route));
            assert_eq!(sent()["messages"], json!([gate]));
        }
        assert_eq!(rewords.load(Ordering::SeqCst), rewords_before);

        server.shutdown().await;
    }

    /// An app's or an agent task's requests to a provider that rewords go as one Tor identity
    /// while its conversation goes on (`Memory.identity(for:)`); a new conversation, another
    /// app or another task gets a new one, and so does the next request after a send that
    /// stopped on its Tor circuit (`Door.swift:1346`).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_conversation_keeps_its_tor_identity_until_it_starts_over_or_its_circuit_fails() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Tempo;
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let key = state.create_app("Codex").one_time_api_key;
        let other = state.create_app("Aider").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let last_sent = || mock.identities.lock().unwrap().last().cloned().unwrap();
        let ask = async |key: &str, messages: Value| {
            let body = json!({"model": "cloak-local", "messages": messages});
            let status = client
                .post(format!("{}/v1/chat/completions", server.base_url()))
                .header("Authorization", format!("Bearer {key}"))
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(&body).unwrap())
                .send()
                .await
                .unwrap()
                .status()
                .as_u16();
            (status, last_sent())
        };
        let gate = json!({"role": "user", "content": "Meet me at the north gate"});
        let day = json!({"role": "assistant", "content": "Which day?"});
        let tuesday = json!({"role": "user", "content": "Tuesday"});
        let call = json!({"role": "user", "content": "Call Dana tonight"});

        let (status, first) = ask(&key, json!([gate])).await;
        assert_eq!((status, first.len()), (200, 64));
        assert_eq!(ask(&key, json!([gate, day, tuesday])).await, (200, first.clone()));
        let (_, restarted) = ask(&key, json!([call])).await;
        assert_ne!(restarted, first);
        let (_, others) = ask(&other, json!([gate])).await;
        assert!(others != first && others != restarted);

        // A stop that says nothing of the circuit keeps the identity; a Tor stop drops it, and
        // the conversation goes on as a new one.
        let going_on = json!([call, day, tuesday]);
        for (status, code, sent) in [
            (StatusCode::PAYMENT_REQUIRED, "insufficient_funds", &restarted),
            (StatusCode::SERVICE_UNAVAILABLE, "tor_down", &restarted),
        ] {
            *mock.failure.lock().unwrap() = Some(DoorFailure::new(status, code, "Stopped."));
            assert_eq!(ask(&key, going_on.clone()).await, (status.as_u16(), sent.clone()));
        }
        *mock.failure.lock().unwrap() = None;
        let (status, fresh) = ask(&key, going_on.clone()).await;
        assert_eq!((status, fresh.len()), (200, 64));
        assert_ne!(fresh, restarted);
        assert_eq!(ask(&key, going_on).await, (200, fresh));

        let apps = mock.identities.lock().unwrap().clone();
        let door = GuestDoor::open(state.clone());
        let task = door.pass(Uuid::new_v4(), DoorRoute::Tempo);
        let other_task = door.pass(Uuid::new_v4(), DoorRoute::Tempo);
        assert_eq!(ask_guest_door(&door, &task).await.0, StatusCode::OK);
        let tasks = last_sent();
        assert!(!apps.contains(&tasks));
        assert_eq!(ask_guest_door(&door, &task).await.0, StatusCode::OK);
        assert_eq!(last_sent(), tasks);
        assert_eq!(ask_guest_door(&door, &other_task).await.0, StatusCode::OK);
        let other_tasks = last_sent();
        assert!(other_tasks != tasks && !apps.contains(&other_tasks));

        door.close();
        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_streamed_request_is_sent_whole_and_answered_as_one_event() {
        let cfg = CloakConfig {
            private_words: "Mira Vale".to_string(),
            default_route: DoorRoute::Local,
            ..Default::default()
        };
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let post = |path: &str, body: Value| {
            client
                .post(format!("{}{path}", server.base_url()))
                .header("Authorization", format!("Bearer {key}"))
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(&body).unwrap())
                .send()
        };
        let sent = || -> Value {
            serde_json::from_slice(&mock.last_body.lock().unwrap().clone().unwrap()).unwrap()
        };

        let resp = post(
            "/v1/chat/completions",
            json!({
                "model": "cloak-local",
                "stream": true,
                "stream_options": {"include_usage": true},
                "messages": [{"role": "user", "content": "Ping Mira Vale"}]
            }),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/event-stream");
        assert_eq!(sent()["stream"], false);
        assert!(sent().get("stream_options").is_none());
        assert!(!sent().to_string().contains("Mira Vale"));
        let events = resp.text().await.unwrap();
        let chunk = events
            .strip_prefix("data: ")
            .and_then(|rest| rest.strip_suffix("\n\ndata: [DONE]\n\n"))
            .unwrap();
        let chunk: Value = serde_json::from_str(chunk).unwrap();
        assert_eq!(chunk["object"], "chat.completion.chunk");
        let delta = &chunk["choices"][0]["delta"];
        assert!(delta["content"].as_str().unwrap().contains("Mira Vale"));
        assert_eq!(delta["tool_calls"][0]["index"], 0);

        let resp = post(
            "/v1/messages",
            json!({
                "model": "claude-sonnet-4-6",
                "max_tokens": 64,
                "stream": true,
                "messages": [{"role": "user", "content": "Ping Mira Vale"}]
            }),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/event-stream");
        assert_eq!(sent()["stream"], false);
        assert!(resp.text().await.unwrap().contains("Mira Vale"));

        let calls = mock.calls.load(Ordering::SeqCst);
        let resp = post(
            "/v1/chat/completions",
            json!({"messages": [{"role": "user", "content": "hello"}]}),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), 400);
        assert_eq!(mock.calls.load(Ordering::SeqCst), calls);

        server.shutdown().await;
    }

    #[tokio::test]
    async fn paused_app_is_refused_while_other_apps_keep_working() {
        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(
            CloakConfig::default(),
            SpendLedger::in_memory(),
            mock.clone(),
        );
        let paused = state.create_app("Codex");
        let other = state.create_app("Aider");
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();

        let mut policy = paused.app.policy.clone();
        policy.is_paused = true;
        state.set_app_policy(paused.app.id, policy.clone());
        let (status, body) = ask_door(&server, &paused.one_time_api_key, "cloak-local").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("app_paused"));
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        let (status, _) = ask_door(&server, &other.one_time_api_key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 1);

        policy.is_paused = false;
        state.set_app_policy(paused.app.id, policy);
        let (status, _) = ask_door(&server, &paused.one_time_api_key, "cloak-local").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 2);

        server.shutdown().await;
    }

    /// One model request from the guest, on a connection served by the guest door's line as
    /// the door port's are.
    async fn ask_guest_door(door: &GuestDoor, pass: &str) -> (StatusCode, String) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut guest = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (host, _) = listener.accept().unwrap();
        let (reader, writer) = (host.try_clone().unwrap(), host.try_clone().unwrap());
        door.line().serve(reader, writer, move || {
            let _ = host.shutdown(std::net::Shutdown::Both);
        });
        let body = serde_json::to_vec(&json!({
            "model": "cloak-local",
            "messages": [{"role": "user", "content": "hello"}]
        }))
        .unwrap();
        let head = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: cloak\r\nAuthorization: Bearer {pass}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        tokio::task::spawn_blocking(move || {
            guest.write_all(head.as_bytes()).unwrap();
            guest.write_all(&body).unwrap();
            let mut answer = String::new();
            guest.read_to_string(&mut answer).unwrap();
            let status: u16 = answer.split(' ').nth(1).unwrap().parse().unwrap();
            let body = answer.split("\r\n\r\n").nth(1).unwrap_or_default();
            (StatusCode::from_u16(status).unwrap(), body.to_string())
        })
        .await
        .unwrap()
    }

    /// The guest door takes box passes only and the localhost door never takes one; an
    /// agent's request goes reworded, paid on its conversation's route, within the spending
    /// limits and counted against no app, and the door gives its task back as reworded, never
    /// as written; once the guest door closes, its passes open nothing and it gives nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_guest_door_takes_only_box_passes_and_pays_by_their_route_within_the_limits() {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.default_route = DoorRoute::Venice;
        cfg.spend_policy.per_call_limit_micro_usd = 10_000;

        let mock = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
        rewording(&state);
        let app_key = state.create_app("Codex").one_time_api_key;
        let door = GuestDoor::open(state.clone());
        let conversation = Uuid::new_v4();
        let pass = door.pass(conversation, DoorRoute::Tempo);
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        assert_eq!(door.reworded(conversation), None);

        assert_eq!(ask_guest_door(&door, &app_key).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask_door(&server, &pass, "cloak-local").await.0, StatusCode::UNAUTHORIZED);

        let (status, body) = ask_guest_door(&door, &pass).await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);

        state.update_config(|cfg| cfg.spend_policy.per_call_limit_micro_usd = 100_000);
        let (status, body) = ask_guest_door(&door, &pass).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Tempo));
        let sent = String::from_utf8(mock.last_body.lock().unwrap().clone().unwrap()).unwrap();
        assert!(sent.contains(&reworded("hello")) && !sent.contains("hello"), "{sent}");
        assert_eq!(state.spend_snapshot().recent_receipts[0].app_id, None);
        assert_eq!(door.reworded(conversation), Some(reworded("hello")));

        // Built-in Agent on Venice (DIEM / account credit) routes through GuestDoor with its own box pass.
        state.update_config(|cfg| {
            cfg.venice_pays = VenicePays::Key;
            cfg.spend_policy.allowed_networks.clear();
        });
        let venice_conv = Uuid::new_v4();
        let venice_pass = door.pass(venice_conv, DoorRoute::Venice);
        let (status, body) = ask_guest_door(&door, &venice_pass).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Venice));
        let venice_receipt = state
            .all_spend_receipts()
            .into_iter()
            .find(|r| r.provider == "venice")
            .expect("venice agent receipt recorded");
        assert_eq!(venice_receipt.effective_funding_kind(), SpendFundingKind::AccountCredit);
        assert_eq!(venice_receipt.network, None);

        door.close();
        let reopened = GuestDoor::open(state.clone());
        assert_eq!(ask_guest_door(&reopened, &pass).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(reopened.reworded(conversation), None);

        reopened.close();
        server.shutdown().await;
    }

    /// A guest that keeps opening connections is hung up on past the limit, so it cannot
    /// use up this PC's threads; a connection it closes makes room for another.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_guest_door_hangs_up_on_connections_past_its_limit() {
        /// A connection that sends nothing until its guest end is dropped.
        struct Held(std::sync::mpsc::Receiver<()>);
        impl Read for Held {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                Ok(0)
            }
        }
        fn connect(line: &GuestLine) -> (std::sync::mpsc::Sender<()>, Arc<AtomicBool>) {
            let (guest_end, held) = std::sync::mpsc::channel();
            let hung_up = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&hung_up);
            line.serve(Held(held), std::io::sink(), move || flag.store(true, Ordering::SeqCst));
            (guest_end, hung_up)
        }

        let state = DoorState::new(
            CloakConfig::default(),
            SpendLedger::in_memory(),
            Arc::new(MockUpstream::new()),
        );
        let door = GuestDoor::open(state);
        let line = door.line();

        let mut held: Vec<_> = (0..GuestLine::MAX_CONNECTIONS).map(|_| connect(&line)).collect();
        assert!(held.iter().all(|(_, hung_up)| !hung_up.load(Ordering::SeqCst)));
        let (_over, hung_up) = connect(&line);
        assert!(hung_up.load(Ordering::SeqCst));

        let (guest_end, closed) = held.pop().unwrap();
        drop(guest_end);
        for _ in 0..500 {
            if closed.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(closed.load(Ordering::SeqCst));
        let (_next, hung_up) = connect(&line);
        assert!(!hung_up.load(Ordering::SeqCst));

        drop(held);
        door.close();
    }

    #[tokio::test]
    async fn door_forwards_to_live_loopback_server_and_rejects_sec_fetch_cross_site() {
        // Spawn a real loopback OpenAI-compatible mock local server (simulating Ollama/LM Studio).
        let local_app = Router::new()
            .route(
                "/v1/models",
                get(|| async {
                    axum::Json(json!({
                        "object": "list",
                        "data": [{"id": "qwen3-local", "object": "model"}]
                    }))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|body: bytes::Bytes| async move {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    let msg = parsed["messages"][0]["content"].as_str().unwrap_or("");
                    // Assert Privacy Shield already masked email before hitting local upstream.
                    assert!(!msg.contains("dev@private.org"));
                    axum::Json(json!({
                        "id": "chatcmpl-local-1",
                        "object": "chat.completion",
                        "model": "qwen3-local",
                        "choices": [{
                            "index": 0,
                            "finish_reason": "stop",
                            "message": {
                                "role": "assistant",
                                "content": format!("Local reply for {msg}")
                            }
                        }]
                    }))
                }),
            );
        let local_listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .unwrap();
        let local_port = local_listener.local_addr().unwrap().port();
        let local_handle = tokio::spawn(async move {
            let _ = axum::serve(local_listener, local_app).await;
        });

        // Non-loopback URL must fail closed immediately.
        assert!(LoopbackUpstreamAdapter::new(Some("http://10.0.0.5:11434".to_string())).is_err());

        let upstream = Arc::new(
            LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{local_port}"))).unwrap(),
        );
        let cfg = CloakConfig {
            default_route: DoorRoute::Local,
            ..Default::default()
        };
        let state = DoorState::new(cfg, SpendLedger::in_memory(), upstream);
        let key = state.create_app("Aider").one_time_api_key;
        let server = DoorServer::bind(state, 0).await.unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Sec-Fetch-Site: cross-site rejected with 403
        let sec_fetch = client
            .get(format!("{}/v1/models", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(sec_fetch.status(), 403);

        // Live loopback /v1/models forwarding
        let models_resp = client
            .get(format!("{}/v1/models", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(models_resp.status(), 200);
        assert!(models_resp.text().await.unwrap().contains("qwen3-local"));

        // Live loopback /v1/chat/completions forwarding with alias restoration
        let chat_resp = client
            .post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(r#"{"model":"qwen3-local","messages":[{"role":"user","content":"Email dev@private.org"}]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(chat_resp.status(), 200);
        let chat_json: Value = chat_resp.json().await.unwrap();
        assert_eq!(
            chat_json["choices"][0]["message"]["content"].as_str().unwrap(),
            "Local reply for Email dev@private.org"
        );

        server.shutdown().await;
        local_handle.abort();
    }

    #[tokio::test]
    async fn host_context_api_and_mcp_enforce_permissions_and_hard_blocks() {
        use crate::context_api::{
            ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
        };
        use cloak_core::{
            AiProfileCategory, AiProfileEntry, AiProfileEntryStatus, ContextPermissionScope,
            PermissionCheckOutcome, PermissionDuration, PermissionGrant, ProjectProfile,
        };

        struct MockContextBackend {
            allow_prompt: AtomicBool,
            profile_entries: Vec<AiProfileEntry>,
        }

        impl ContextBackend for MockContextBackend {
            fn check_permission(
                &self,
                app_id: Uuid,
                _app_name: &str,
                scope: ContextPermissionScope,
            ) -> PermissionCheckOutcome {
                if scope.is_hard_blocked() {
                    return PermissionCheckOutcome::HardBlocked {
                        reason: format!("{} is permanently blocked.", scope.title()),
                    };
                }
                if scope == ContextPermissionScope::ReadProjects {
                    return PermissionCheckOutcome::Allowed {
                        grant: PermissionGrant {
                            id: Uuid::new_v4(),
                            app_id,
                            app_name: "Codex".to_string(),
                            scope,
                            duration: PermissionDuration::OneHour,
                            granted_at: Utc::now(),
                            expires_at: None,
                            remaining_uses: None,
                            allowed_profile_categories: Vec::new(),
                            allowed_output_folder: None,
                            inference_budget_micro_usd: None,
                            inference_spent_micro_usd: 0,
                        },
                    };
                }
                PermissionCheckOutcome::NeedsPrompt
            }

            fn prompt_user<'a>(
                &'a self,
                _app_id: Uuid,
                _app_name: &'a str,
                _scope: ContextPermissionScope,
                _detail: &'a str,
            ) -> BoxFuture<'a, ContextPermissionDecision> {
                let allowed = self.allow_prompt.load(Ordering::SeqCst);
                Box::pin(async move {
                    ContextPermissionDecision {
                        allowed,
                        duration: allowed.then_some(PermissionDuration::Once),
                        allowed_profile_categories: vec![AiProfileCategory::HowIWork],
                    }
                })
            }

            fn record_grant_and_consume(
                &self,
                _app_id: Uuid,
                _app_name: &str,
                _scope: ContextPermissionScope,
                decision: &ContextPermissionDecision,
            ) -> Result<Vec<AiProfileCategory>, String> {
                Ok(decision.allowed_profile_categories.clone())
            }

            fn record_denial(
                &self,
                _app_id: Uuid,
                _app_name: &str,
                _scope: ContextPermissionScope,
                _detail: &str,
            ) {
            }

            fn read_profile(
                &self,
                allowed_categories: Option<&[AiProfileCategory]>,
            ) -> Vec<AiProfileEntry> {
                self.profile_entries
                    .iter()
                    .filter(|e| {
                        allowed_categories.is_none_or(|cats| cats.contains(&e.category))
                    })
                    .cloned()
                    .collect()
            }

            fn read_memory(&self) -> ContextMemorySnapshot {
                ContextMemorySnapshot {
                    user_md: "User likes Rust.".to_string(),
                    memory_md: "Cloak 0.7.0 parity.".to_string(),
                }
            }

            fn read_projects(&self) -> Vec<ProjectProfile> {
                Vec::new()
            }

            fn search_library(&self, query: &str, _limit: usize) -> Vec<ContextSearchHit> {
                vec![ContextSearchHit {
                    path: "notes/spec.md".to_string(),
                    title: "Spec".to_string(),
                    snippet: format!("Matched {query}"),
                }]
            }
        }

        let now = Utc::now();
        let backend = Arc::new(MockContextBackend {
            allow_prompt: AtomicBool::new(false),
            profile_entries: vec![
                AiProfileEntry {
                    id: Uuid::new_v4(),
                    category: AiProfileCategory::HowIWork,
                    text: "Write concise Rust.".to_string(),
                    status: AiProfileEntryStatus::Approved,
                    source: "manual".to_string(),
                    created_at: now,
                    updated_at: now,
                },
                AiProfileEntry {
                    id: Uuid::new_v4(),
                    category: AiProfileCategory::AboutMe,
                    text: "Private bio.".to_string(),
                    status: AiProfileEntryStatus::Approved,
                    source: "manual".to_string(),
                    created_at: now,
                    updated_at: now,
                },
            ],
        });

        let state = DoorState::new(
            CloakConfig::default(),
            SpendLedger::in_memory(),
            Arc::new(MockUpstream::new()),
        );
        state.set_context_backend(backend.clone());
        let key = state.create_app("Codex").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Capabilities endpoint works with valid bearer key
        let caps = client
            .get(format!("{}/v1/context/capabilities", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(caps.status(), 200);
        let caps_body = caps.text().await.unwrap();
        assert!(caps_body.contains("cloak_get_profile"));
        assert!(caps_body.contains("read_financial_info"));

        // 2. Hard-blocked endpoints ALWAYS return 403 permission_forbidden
        for path in ["/v1/context/financial", "/v1/context/publish"] {
            let resp = client
                .get(format!("{}{path}", server.base_url()))
                .header("Authorization", format!("Bearer {key}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 403);
            let txt = resp.text().await.unwrap();
            assert!(txt.contains("permission_forbidden"), "{txt}");
        }

        // 3. Unapproved prompt fails closed (403 permission_denied)
        let denied = client
            .get(format!("{}/v1/context/profile", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), 403);
        assert!(denied.text().await.unwrap().contains("permission_denied"));

        // 4. Approved prompt returns ONLY the allowed category (`HowIWork`, not `AboutMe`)
        backend.allow_prompt.store(true, Ordering::SeqCst);
        let allowed = client
            .get(format!("{}/v1/context/profile", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(allowed.status(), 200);
        let profile_txt = allowed.text().await.unwrap();
        assert!(profile_txt.contains("Write concise Rust."));
        assert!(!profile_txt.contains("Private bio."));

        // 5. MCP Streamable HTTP endpoint (`tools/list` + `tools/call`)
        let mcp_list = client
            .post(format!("{}/v1/context/mcp", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(mcp_list.status(), 200);
        assert!(mcp_list.text().await.unwrap().contains("cloak_search_library"));

        let mcp_call = client
            .post(format!("{}/v1/context/mcp", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cloak_search_library","arguments":{"query":"surplus"}}}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(mcp_call.status(), 200);
        let mcp_body = mcp_call.text().await.unwrap();
        assert!(mcp_body.contains("Matched surplus"), "{mcp_body}");

        // 6. MCP advertises cloak_write_draft and rejects secret-bearing drafts with secret_detected
        let caps_with_drafts = client
            .get(format!("{}/v1/context/capabilities", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(caps_with_drafts.contains("cloak_write_draft"));
        assert!(caps_with_drafts.contains("write_drafts"));

        let synthetic_key = format!("{}_{}_{}", "sk", "live", "51AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
        let secret_draft = client
            .post(format!("{}/v1/context/drafts", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .json(&serde_json::json!({
                "title": "Leak test",
                "content": format!("Never persist {synthetic_key}")
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(secret_draft.status(), 400);
        assert!(secret_draft.text().await.unwrap().contains("secret_detected"));

        server.shutdown().await;
    }

    #[tokio::test]
    async fn door_enforces_neural_pii_block_and_degraded_header() {
        let dir = tempfile::tempdir().unwrap();
        let neural_mgr = Arc::new(cloak_core::NeuralPiiManager::new(
            dir.path().join("newmean-pii"),
        ));
        let mut cfg = CloakConfig {
            neural_pii: true,
            default_route: DoorRoute::Local,
            ..Default::default()
        };
        cfg.firewall_snapshot.neural_pii_failure_policy_is_block = true;

        let upstream = Arc::new(MockUpstream::new());
        let state = DoorState::new(cfg, SpendLedger::in_memory(), upstream.clone());
        state.set_neural_pii(neural_mgr);
        let key = state.create_app("Cursor").one_time_api_key;
        let server = DoorServer::bind(state.clone(), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let body = serde_json::json!({
            "model": "cloak-local",
            "messages": [{"role": "user", "content": "Contact Elena at elena@example.com"}]
        })
        .to_string();

        // 1. Block policy refuses with 503 neural_pii_unavailable and sends nothing upstream.
        let blocked = client
            .post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), 503);
        let blocked_txt = blocked.text().await.unwrap();
        assert!(blocked_txt.contains("neural_pii_unavailable"), "{blocked_txt}");
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 0);

        // 2. Switching policy to degraded regex-only sends with X-Cloak-Privacy-Mode header.
        state.update_config(|c| {
            c.firewall_snapshot.neural_pii_failure_policy_is_block = false;
        });
        let degraded = client
            .post(format!("{}/v1/chat/completions", server.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(degraded.status(), 200);
        assert_eq!(
            degraded
                .headers()
                .get("x-cloak-privacy-mode")
                .and_then(|v| v.to_str().ok()),
            Some("degraded-regex-only")
        );
        let sent_bytes = upstream.last_body.lock().unwrap().clone().unwrap();
        let sent = String::from_utf8(sent_bytes).unwrap();
        assert!(sent.contains("[EMAIL_1]"));
        assert!(!sent.contains("elena@example.com"));

        server.shutdown().await;
    }
}
