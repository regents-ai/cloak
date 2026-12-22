//! Fail-closed IMD HTTP client with retained Unix/TCP Tor SOCKS5 bridge,
//! 4 MiB streaming cap, [1s, 900s] Retry-After clamping, per-subrequest
//! mid-flight policy & cancellation checks, and strict wire validation.

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::imd::models::{
    DeliveryTrack, IMD_API_BASE_URL, IMD_PROTOCOL_VERSION, ImdCapabilityMatrix, ImdFactRow,
    ImdListRow, ImdPageSection, ImdPageView, ImdProgress, ImdRoute, ImdTone,
    MAX_RESPONSE_BODY_BYTES, MAX_RETRY_AFTER_SECS, WorkerState, clean_single_line, fmt_bytes,
    fmt_u64, is_outdated_daemon, network_block_reason, normalize_enrollment_status,
    normalize_evm_address, normalize_status, parse_valid_epoch_ms, parse_valid_rfc3339,
};
use crate::integration_kit::{BoundedHttpError, IntegrationHttp};
use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};
use crate::taskmarket::{BriefSafetyReport, scan_submission_bytes_for_safety, sha256_hex_bytes};
use crate::taskmarket_tempo::TorSocksResolver;
use crate::work_http::{CancelGuard, InFlightRegistry};

#[derive(Debug, Error)]
pub enum ImdClientError {
    #[error("{0}")]
    Blocked(String),
    #[error("IMD advertises protocol {0}. Cloak reads protocol 1 only.")]
    UnsupportedProtocol(u64),
    #[error("IMD paused reads. Retry for a fresh snapshot.")]
    RateLimited { retry_after_secs: u64, retry_after_rfc3339: String },
    #[error("IMD couldn't find this public record.")]
    NotFound,
    #[error("IMD returned HTTP {0}. Try again later.")]
    Http(u16),
    #[error("IMD returned an incomplete or incompatible record.")]
    Incompatible(String),
    #[error("Can't reach IMD. Check the connection and retry.")]
    Unreachable(String),
    #[error("Read cancelled.")]
    Cancelled,
    #[error("Connection settings changed. Retry to refresh.")]
    PolicyChanged,
}

impl ImdClientError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Blocked(_) => "imd_blocked",
            Self::UnsupportedProtocol(_) => "imd_unsupported_protocol",
            Self::RateLimited { .. } => "imd_rate_limited",
            Self::NotFound => "imd_not_found",
            Self::Http(_) => "imd_http",
            Self::Incompatible(_) => "imd_incompatible",
            Self::Unreachable(_) => "imd_unreachable",
            Self::Cancelled => "imd_cancelled",
            Self::PolicyChanged => "imd_policy_changed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdRawResponse {
    pub status: u16,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait ImdHttpTransport: Send + Sync {
    fn get<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<ImdRawResponse, ImdClientError>>;
}

/// Retains `_resolver` for the transport lifetime so macOS/Linux `UnixTorBridge`
/// stays alive across all sequential sub-requests (Watchdog P0 Tor-bridge drop fix).
pub struct ReqwestImdTransport {
    _resolver: TorSocksResolver,
    client: reqwest::Client,
    base_url: String,
}

impl ReqwestImdTransport {
    pub fn new(via_tor: bool, tor_proxy: Option<String>) -> Result<Self, ImdClientError> {
        let resolver = TorSocksResolver::new(tor_proxy);
        let client = resolver.build_http_client(
            via_tor, Duration::from_secs(25), Some("Regents-Cloak-IMD/1"),
            "Tor proxy unavailable. Start Tor to read public IMD data.",
            ImdClientError::Blocked, ImdClientError::Unreachable,
        )?;
        Ok(Self { _resolver: resolver, client, base_url: IMD_API_BASE_URL.into() })
    }

    pub fn active_tor_proxy_url(&self) -> Option<String> { self._resolver.resolve_proxy_url("").ok() }
}

impl ImdHttpTransport for ReqwestImdTransport {
    fn get<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<ImdRawResponse, ImdClientError>> {
        Box::pin(async move {
            if !path.starts_with('/') || path.contains("://") || path.contains("..") {
                return Err(bad("invalid IMD path"));
            }
            let mut resp = self.client.get(format!("{}{path}", self.base_url)).send().await
                .map_err(|e| ImdClientError::Unreachable(e.to_string()))?;
            let status = resp.status().as_u16();
            let retry_after = resp.headers().get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()).map(str::to_string);
            let body = IntegrationHttp::read_bounded(&mut resp, MAX_RESPONSE_BODY_BYTES).await.map_err(|e| match e {
                BoundedHttpError::Oversized => bad("response exceeds 4 MiB cap"),
                BoundedHttpError::Transport => ImdClientError::Unreachable("failed reading IMD response body".into()),
            })?;
            Ok(ImdRawResponse { status, retry_after, body })
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdNetworkPolicy {
    pub profile: SecurityProfile,
    pub offline: bool,
    pub via_tor: bool,
    pub tor_ready: bool,
}

impl ImdNetworkPolicy {
    pub fn capabilities(&self, protocol: Option<u64>, advertised: &[(String, String)]) -> ImdCapabilityMatrix {
        ImdCapabilityMatrix::evaluate(self.profile, self.offline, self.via_tor, self.tor_ready, protocol, advertised)
    }

    pub fn check_allowed(&self) -> Result<(), ImdClientError> {
        match network_block_reason(self.profile, self.offline, self.via_tor, self.tor_ready) {
            Some(msg) => Err(ImdClientError::Blocked(msg.into())),
            None => Ok(()),
        }
    }
}

static IN_FLIGHT: LazyLock<InFlightRegistry> = LazyLock::new(InFlightRegistry::new);

pub fn cancel_imd_request(request_id: &str) { IN_FLIGHT.cancel(request_id); }

pub(crate) fn register_imd_request(
    request_id: Option<&str>,
) -> Result<(oneshot::Receiver<()>, CancelGuard<'static>), ImdClientError> {
    IN_FLIGHT.register(request_id, "canceled", "in_progress").map_err(|code| match code {
        "canceled" => ImdClientError::Cancelled,
        _ => ImdClientError::Blocked("Request already in progress.".into()),
    })
}

/// Clamps `Retry-After` (numeric seconds or RFC 7231 HTTP-date) to `[1, 900]` seconds (SM-5).
pub fn parse_clamped_retry_after(raw: Option<&str>, now: DateTime<Utc>) -> (u64, DateTime<Utc>) {
    let clamp_dt = |dt: DateTime<Utc>| dt.signed_duration_since(now).num_seconds().clamp(1, MAX_RETRY_AFTER_SECS as i64) as u64;
    let secs = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => 60,
        Some(s) => s.parse::<u64>().map(|n| n.clamp(1, MAX_RETRY_AFTER_SECS))
            .or_else(|_| DateTime::parse_from_rfc2822(s).map(|dt| clamp_dt(dt.with_timezone(&Utc))))
            .or_else(|_| NaiveDateTime::parse_from_str(s, "%a, %d %b %Y %H:%M:%S GMT").map(|ndt| clamp_dt(ndt.and_utc())))
            .unwrap_or(60),
    };
    (secs, now + chrono::Duration::seconds(secs as i64))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdFetchResult {
    pub protocol_version: u64,
    pub version_commit: Option<String>,
    pub capabilities: ImdCapabilityMatrix,
    pub page: ImdPageView,
    pub received_at: String,
    pub as_of: String,
}

fn bad(msg: &str) -> ImdClientError { ImdClientError::Incompatible(msg.into()) }
fn req_str<'a>(v: &'a Value, k: &str) -> Result<&'a str, ImdClientError> { v.get(k).and_then(Value::as_str).ok_or_else(|| bad(k)) }
fn opt_str<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) }
fn req_u64(v: &Value, k: &str) -> Result<u64, ImdClientError> { v.get(k).and_then(Value::as_u64).ok_or_else(|| bad(k)) }
fn opt_u64(v: &Value, k: &str) -> Option<u64> { v.get(k).and_then(Value::as_u64) }
fn req_bool(v: &Value, k: &str) -> Result<bool, ImdClientError> { v.get(k).and_then(Value::as_bool).ok_or_else(|| bad(k)) }
fn opt_bool(v: &Value, k: &str) -> Option<bool> { v.get(k).and_then(Value::as_bool) }
fn req_uuid(v: &Value, k: &str) -> Result<Uuid, ImdClientError> { Uuid::parse_str(req_str(v, k)?).map_err(|_| bad(k)) }
fn opt_job_route(v: &Value, k: &str) -> Option<ImdRoute> { opt_str(v, k).and_then(|s| Uuid::parse_str(s).ok()).map(ImdRoute::Job) }
fn opt_arr<'a>(v: &'a Value, k: &str) -> Option<&'a Vec<Value>> { v.get(k).and_then(Value::as_array) }
fn req_arr<'a>(v: &'a Value, k: &str, label: &str) -> Result<&'a Vec<Value>, ImdClientError> {
    opt_arr(v, k).ok_or_else(|| bad(label))
}
fn fmt_utc(dt: DateTime<Utc>) -> String { dt.format("%Y-%m-%d %H:%M:%S UTC").to_string() }
fn fmt_opt_time(v: &Value, k: &str, prefix: &str, fallback: &str) -> String {
    opt_str(v, k).and_then(parse_valid_rfc3339).map(|d| format!("{prefix}{}", fmt_utc(d))).unwrap_or_else(|| fallback.into())
}
fn count_word(n: u64, sing: &str, plur: &str) -> String { format!("{} {}", fmt_u64(n), if n == 1 { sing } else { plur }) }
fn fact(label: &str, value: impl Into<String>) -> ImdFactRow {
    ImdFactRow { label: label.into(), value: value.into(), tone: None, copyable: false }
}
fn copy_fact(label: &str, value: Option<&str>) -> ImdFactRow {
    ImdFactRow { label: label.into(), value: value.unwrap_or("Unavailable").into(), tone: None, copyable: value.is_some() }
}
fn pill_fact(label: &str, value: impl Into<String>, tone: ImdTone) -> ImdFactRow {
    ImdFactRow { label: label.into(), value: value.into(), tone: Some(tone), copyable: false }
}

pub async fn fetch_imd_route<F: Fn() -> ImdNetworkPolicy + Send + Sync>(
    transport: &dyn ImdHttpTransport,
    route: &ImdRoute,
    initial_policy: &ImdNetworkPolicy,
    live_policy: F,
    started_at: DateTime<Utc>,
) -> Result<ImdFetchResult, ImdClientError> {
    let start = Instant::now();
    let now = || started_at + start.elapsed();
    initial_policy.check_allowed()?;
    let check = || -> Result<(), ImdClientError> {
        let cur = live_policy();
        if cur != *initial_policy { return Err(ImdClientError::PolicyChanged); }
        cur.check_allowed()
    };

    let ver_v = get_json(transport, "/version", &check, now).await?;
    let protocol_version = req_u64(&ver_v, "protocolVersion")?;
    let version_commit = opt_str(&ver_v, "commit").map(str::to_string);
    if protocol_version != IMD_PROTOCOL_VERSION {
        return Err(ImdClientError::UnsupportedProtocol(protocol_version));
    }
    let advertised: Vec<(String, String)> = get_opt_json(transport, "/requests/capabilities", &check, now)
        .await?
        .and_then(|v| opt_arr(&v, "actions").cloned())
        .into_iter().flatten()
        .filter_map(|a| Some((opt_str(&a, "action")?.into(), opt_str(&a, "version")?.into())))
        .collect();
    let capabilities = initial_policy.capabilities(Some(protocol_version), &advertised);

    let page = match route {
        ImdRoute::Workers => build_workers(&get_json(transport, "/swarm", &check, now).await?)?,
        ImdRoute::Wallet(addr) => {
            let norm = normalize_evm_address(addr).ok_or_else(|| bad("wallet address"))?;
            build_wallet(&norm, &get_json(transport, &format!("/pair/wallet/{norm}"), &check, now).await?)?
        }
        ImdRoute::Worker(id) => {
            let seat = get_json(transport, &format!("/seats/{id}?work=8&reviews=0&collaborators=0"), &check, now).await?;
            let standing = get_opt_json(transport, &format!("/seats/{id}/standing"), &check, now).await?;
            build_worker(*id, &seat, standing.as_ref())?
        }
        ImdRoute::Activity => build_activity(&get_json(transport, "/jobs?limit=20", &check, now).await?)?,
        ImdRoute::Job(id) => {
            let base = format!("/jobs/{}", id.hyphenated());
            let job = get_json(transport, &base, &check, now).await?;
            let result = get_opt_json(transport, &format!("{base}/result"), &check, now).await?;
            let records = get_opt_json(transport, &format!("{base}/records"), &check, now).await?;
            build_job(*id, &job, result.as_ref(), records.as_ref())?
        }
        ImdRoute::Goal(id) => {
            let base = format!("/goals/{}", id.hyphenated());
            let goal = get_json(transport, &base, &check, now).await?;
            let items = get_opt_json(transport, &format!("{base}/items"), &check, now).await?;
            build_goal(*id, &goal, items.as_ref())?
        }
    };

    let received = now();
    let received_at = received.to_rfc3339();
    let as_of = page.observed_at.as_deref().and_then(parse_valid_rfc3339)
        .map(|obs| obs.min(received).to_rfc3339()).unwrap_or_else(|| received_at.clone());
    Ok(ImdFetchResult { protocol_version, version_commit, capabilities, page, received_at, as_of })
}

async fn get_json<F: Fn() -> Result<(), ImdClientError>>(
    transport: &dyn ImdHttpTransport,
    path: &str,
    check_policy: &F,
    now: impl Fn() -> DateTime<Utc>,
) -> Result<Value, ImdClientError> {
    check_policy()?;
    let raw = transport.get(path).await?;
    check_policy()?;
    if raw.body.len() > MAX_RESPONSE_BODY_BYTES { return Err(bad("response exceeds 4 MiB cap")); }
    match raw.status {
        200 => serde_json::from_slice(&raw.body).map_err(|e| bad(&format!("decode {path}: {e}"))),
        404 => Err(ImdClientError::NotFound),
        429 | 503 if raw.status == 429 || raw.retry_after.is_some() => {
            let (secs, until) = parse_clamped_retry_after(raw.retry_after.as_deref(), now());
            Err(ImdClientError::RateLimited { retry_after_secs: secs, retry_after_rfc3339: until.to_rfc3339() })
        }
        code => Err(ImdClientError::Http(code)),
    }
}

async fn get_opt_json<F: Fn() -> Result<(), ImdClientError>>(
    transport: &dyn ImdHttpTransport,
    path: &str,
    check_policy: &F,
    now: impl Fn() -> DateTime<Utc>,
) -> Result<Option<Value>, ImdClientError> {
    match get_json(transport, path, check_policy, now).await {
        Ok(val) => Ok(Some(val)),
        Err(err @ (ImdClientError::Cancelled | ImdClientError::PolicyChanged | ImdClientError::RateLimited { .. })) => Err(err),
        Err(_) => Ok(None),
    }
}

fn build_workers(v: &Value) -> Result<ImdPageView, ImdClientError> {
    let at = v.get("at").and_then(Value::as_i64).ok_or_else(|| bad("swarm.at"))?;
    let observed = parse_valid_epoch_ms(at).ok_or_else(|| bad("invalid swarm.at"))?;
    let health = v.get("health").ok_or_else(|| bad("swarm.health"))?;
    if !req_bool(health, "reachable")? {
        return Err(ImdClientError::Unreachable("swarm unreachable".into()));
    }
    let seats_obj = v.get("seats").and_then(Value::as_object).ok_or_else(|| bad("swarm.seats"))?;
    let mut seats = Vec::with_capacity(seats_obj.len());
    for (k, sv) in seats_obj {
        let id = req_u64(sv, "tokenId")?;
        if k != &id.to_string() { return Err(bad("mismatched swarm seat key")); }
        seats.push((
            req_bool(sv, "working")?, opt_str(sv, "last").unwrap_or("").to_string(),
            id, req_u64(sv, "accepted")?, req_u64(sv, "pending")?,
        ));
    }
    seats.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
    let summary = format!(
        "Swarm · {} online · {} working",
        fmt_u64(req_u64(health, "agentsOnline")?), fmt_u64(req_u64(health, "workingNow")?),
    );
    let rows = seats.into_iter().map(|(w, _, id, acc, pend)| {
        ImdListRow::new(
            format!("Seat #{id}"), format!("{} accepted · {} pending", fmt_u64(acc), fmt_u64(pend)),
            if w { "Working" } else { "No active job" }, if w { ImdTone::Working } else { ImdTone::Off },
            Some(ImdRoute::Worker(id)),
        )
    }).collect();
    Ok(ImdPageView {
        summary: summary.clone(), observed_at: Some(observed.to_rfc3339()),
        sections: vec![ImdPageSection::with_rows(summary, rows, Some("IMD listed no seats."))],
        ..Default::default()
    })
}

fn build_wallet(address: &str, v: &Value) -> Result<ImdPageView, ImdClientError> {
    let (mut seen, mut rows, mut online, mut offline, mut unpaired) = (HashSet::new(), Vec::new(), 0u64, 0u64, 0u64);
    for t in req_arr(v, "tokens", "wallet.tokens")? {
        let id = req_str(t, "tokenId")?.parse::<u64>().map_err(|_| bad("wallet.tokenId"))?;
        if !seen.insert(id) { continue; }
        let (st, tone) = match t.pointer("/device/online").and_then(Value::as_bool) {
            Some(true) => { online += 1; ("Online", ImdTone::Working) }
            Some(false) => { offline += 1; ("Offline", ImdTone::Attention) }
            None => { unpaired += 1; ("No device", ImdTone::Off) }
        };
        rows.push(ImdListRow::new(format!("Seat #{id}"), "Public record · 0 local RAM", st, tone, Some(ImdRoute::Worker(id))));
    }
    let mut sec = ImdPageSection::with_rows("Watched wallet", rows, Some("IMD lists no seats for this address."));
    sec.facts = vec![copy_fact("Address", Some(address))];
    Ok(ImdPageView {
        summary: format!(
            "Public wallet · {} · {} online · {} offline · {} without a device",
            count_word(sec.rows.len() as u64, "seat", "seats"), fmt_u64(online), fmt_u64(offline), fmt_u64(unpaired),
        ),
        sections: vec![sec],
        ..Default::default()
    })
}

struct WorkerSignals {
    connected: Option<bool>,
    stale: Option<bool>,
    eff: u64,
    owner_paused: bool,
    net_paused: bool,
    pause_unknown: bool,
    outdated: bool,
    ineligible: bool,
    accepting: Option<bool>,
}

fn classify_worker(s: WorkerSignals) -> (WorkerState, &'static str) {
    let state = match (s.connected, s.stale) {
        (None, _) | (_, None) => WorkerState::Unknown,
        (_, Some(true)) | (Some(false), _) => WorkerState::Offline,
        (Some(true), Some(false)) if s.eff > 0 && (s.owner_paused || s.net_paused) => WorkerState::Draining,
        (Some(true), Some(false)) if s.eff > 0 => WorkerState::Working,
        (Some(true), Some(false)) if s.owner_paused => WorkerState::OwnerPaused,
        (Some(true), Some(false)) if s.net_paused => WorkerState::NetworkPaused,
        (Some(true), Some(false)) if s.outdated => WorkerState::Outdated,
        (Some(true), Some(false)) if s.ineligible => WorkerState::Unavailable,
        (Some(true), Some(false)) if s.accepting == Some(true) => WorkerState::Ready,
        (Some(true), Some(false)) if s.accepting == Some(false) => WorkerState::OwnerPaused,
        _ => WorkerState::Unknown,
    };
    let intake = if s.owner_paused {
        "Owner paused"
    } else if s.net_paused {
        "Network paused"
    } else if s.pause_unknown {
        "Pause unknown"
    } else if s.connected == Some(true) && s.stale == Some(false) {
        match s.accepting { Some(true) => "Accepting work", Some(false) => "Declining work", None => "Intake unknown" }
    } else {
        "Intake unknown"
    };
    (state, intake)
}

fn build_worker(seat_id: u64, seat: &Value, standing: Option<&Value>) -> Result<ImdPageView, ImdClientError> {
    let expected = seat_id.to_string();
    if req_str(seat, "tokenId")? != expected { return Err(bad("mismatched seat.tokenId")); }
    let (mut sections, mut facts, mut observed_at) = (Vec::new(), Vec::new(), None);
    let (mut summary, mut worker_state, mut elig_str) = ("Worker status unknown".to_string(), WorkerState::Unknown, "unknown");

    if let Some(sv) = standing {
        if req_str(sv, "tokenId")? != expected
            || sv.get("enrollment").and_then(|e| opt_str(e, "tokenId")).is_some_and(|x| x != expected)
        {
            return Err(bad("mismatched standing.tokenId"));
        }
        let obs = opt_str(sv, "at").and_then(parse_valid_rfc3339);
        observed_at = obs.map(|d| d.to_rfc3339());
        let st_obj = sv.get("standing").ok_or_else(|| bad("standing"))?;
        let running: Vec<ImdListRow> = opt_arr(st_obj, "running").into_iter().flatten().filter_map(|a| {
            Some(ImdListRow::new(
                clean_single_line(opt_str(a, "objective"), "Assignment"),
                "Running assignment", "Running", ImdTone::Working, Some(ImdRoute::Job(req_uuid(a, "jobId").ok()?)),
            ))
        }).collect();
        let eff = opt_u64(st_obj, "working").unwrap_or(0).max(running.len() as u64);
        if !running.is_empty() {
            sections.push(ImdPageSection::with_rows(format!("Assignments ({})", fmt_u64(running.len() as u64)), running, None));
        }
        let owner_paused = opt_str(st_obj, "pausedByOwnerAt").and_then(parse_valid_rfc3339).is_some();
        let (net_paused, pause_unknown) = match opt_str(st_obj, "pausedUntil") {
            None => (false, false),
            Some(u) => match (parse_valid_rfc3339(u), obs) { (Some(exp), Some(o)) => (exp > o, false), _ => (false, true) },
        };
        let pres = sv.get("presence");
        let connected = pres.and_then(|p| opt_bool(p, "connected"));
        let stale = pres.and_then(|p| opt_bool(p, "stale"));
        let accepting = pres.and_then(|p| opt_bool(p, "acceptingWork"));
        let daemon = pres.and_then(|p| opt_str(p, "daemonVersion"));
        let enr_raw = sv.get("enrollment").and_then(|e| opt_str(e, "status"));
        let qualifies = sv.pointer("/contract/qualifies").and_then(Value::as_bool);
        elig_str = match qualifies { Some(true) => "eligible", Some(false) => "ineligible", None => "unknown" };
        let ineligible = enr_raw.is_some_and(|s| !s.eq_ignore_ascii_case("active")) || qualifies == Some(false);
        let (ws, intake) = classify_worker(WorkerSignals {
            connected, stale, eff, owner_paused, net_paused, pause_unknown,
            outdated: is_outdated_daemon(daemon), ineligible, accepting,
        });
        worker_state = ws;
        let extra = if intake == ws.label() || intake == "Intake unknown" { String::new() } else { format!(" · {intake}") };
        summary = format!("{} · {} running{extra}", ws.label(), fmt_u64(eff));
        let (pres_label, pres_tone) = match (connected, stale) {
            (_, Some(true)) => ("Stale heartbeat", ImdTone::Attention),
            (Some(true), Some(false)) => ("Online", ImdTone::Working),
            (Some(false), Some(false)) => ("Offline", ImdTone::Attention),
            _ => ("Unknown", ImdTone::Attention),
        };
        let runtimes: Vec<String> = pres.and_then(|p| opt_arr(p, "runtimes")).into_iter().flatten().filter_map(|r| {
            let id = clean_single_line(opt_str(r, "id"), "");
            if id.is_empty() { return None; }
            let m = r.get("premiumModel").and_then(|pm| opt_str(pm, "model"))
                .map(|x| clean_single_line(Some(x), "")).filter(|s| !s.is_empty());
            Some(m.map_or(id.clone(), |model| format!("{id} · {model}")))
        }).collect();
        facts.extend([
            pill_fact("State", ws.label(), ws.tone()),
            pill_fact("Presence", pres_label, pres_tone),
            fact("Intake", intake),
        ]);
        if let Some(hb) = pres.and_then(|p| opt_str(p, "lastHeartbeatAt")).and_then(parse_valid_rfc3339) {
            facts.push(fact("Last heartbeat", fmt_utc(hb)));
        }
        facts.extend([
            fact("Worker version", clean_single_line(daemon, "Unknown")),
            fact("Reported runtimes", if runtimes.is_empty() { "None reported".into() } else { runtimes.join(", ") }),
            fact("Enrollment", normalize_enrollment_status(enr_raw)),
            fact(
                "Reported contract eligibility",
                match qualifies { Some(true) => "Eligible", Some(false) => "Ineligible", None => "Unknown" },
            ),
        ]);
    } else {
        facts.push(fact("Status", "Unavailable — refresh to check this worker's presence and assignments."));
    }

    facts.push(copy_fact("Agent ID", opt_str(seat, "agentId")));
    facts.push(fact("Outcomes", format!(
        "{} accepted · {} pending · {} failed · {} rejected",
        fmt_u64(req_u64(seat, "accepted")?), fmt_u64(req_u64(seat, "pending")?),
        fmt_u64(req_u64(seat, "failed")?), fmt_u64(req_u64(seat, "rejected")?),
    )));
    sections.push(ImdPageSection::with_facts(
        "Worker", facts,
        Some("IMD reports these details. Cloak hasn't checked runtime sign-in, ownership, or local access."),
    ));
    let work_rows: Vec<ImdListRow> = req_arr(seat, "work", "seat.work")?.iter().map(|w| {
        let (st, tone) = normalize_status(opt_str(w, "status").unwrap_or(""));
        ImdListRow::new(
            clean_single_line(opt_str(w, "objective"), "Submission"),
            fmt_opt_time(w, "submittedAt", "Submitted ", "Submission time unknown"),
            st, tone, opt_job_route(w, "jobId"),
        )
    }).collect();
    sections.push(ImdPageSection::with_rows(
        format!("Recent work ({})", fmt_u64(work_rows.len() as u64)), work_rows, Some("No submissions listed."),
    ));
    Ok(ImdPageView {
        summary,
        draft_context: format!(" Reported contract eligibility is {elig_str}. Runtime sign-in is unknown."),
        observed_at, worker_state: Some(worker_state), sections,
        ..Default::default()
    })
}

fn build_activity(v: &Value) -> Result<ImdPageView, ImdClientError> {
    let (mut seen, mut blocked, mut rows) = (HashSet::new(), 0u64, Vec::new());
    for j in req_arr(v, "jobs", "jobs")? {
        let id = req_uuid(j, "id")?;
        if !seen.insert(id) { continue; }
        let (st, tone) = normalize_status(req_str(j, "state")?);
        if st == "Blocked" { blocked += 1; }
        rows.push(ImdListRow::new(
            clean_single_line(opt_str(j, "objective"), "Untitled job"),
            format!("{} · {}", clean_single_line(opt_str(j, "template"), "Job"), fmt_opt_time(j, "updatedAt", "", "Time unknown")),
            st, tone, Some(ImdRoute::Job(id)),
        ));
    }
    let total = rows.len() as u64;
    Ok(ImdPageView {
        summary: format!("{} recent · {} blocked", count_word(total, "job", "jobs"), fmt_u64(blocked)),
        sections: vec![ImdPageSection::with_rows(
            format!("Recent jobs ({})", fmt_u64(total)), rows, Some("IMD listed no recent jobs."),
        )],
        ..Default::default()
    })
}

fn build_job(
    expected_id: Uuid,
    job: &Value,
    result_raw: Option<&Value>,
    records_raw: Option<&Value>,
) -> Result<ImdPageView, ImdClientError> {
    if req_uuid(job, "id")? != expected_id { return Err(bad("mismatched job.id")); }
    let nodes = req_arr(job, "nodes", "job.nodes")?;
    let raw_state = req_str(job, "state")?;
    let (state, _) = normalize_status(raw_state);
    let (mut accepted, mut verdicts, mut structural) = (0u64, 0u64, 0u64);
    let mut step_rows = Vec::with_capacity(nodes.len());
    for n in nodes {
        let ns = req_str(n, "state")?;
        if ns.eq_ignore_ascii_case("accepted") { accepted += 1; }
        let (st, tone) = normalize_status(ns);
        let check = match n.get("verdict").filter(|x| !x.is_null()) {
            Some(vv) => {
                verdicts += 1;
                let vs = normalize_status(opt_str(vv, "status").unwrap_or("")).0;
                let eval = clean_single_line(opt_str(vv, "evaluation"), "Scope unknown");
                if eval.eq_ignore_ascii_case("structural") { structural += 1; }
                format!("Verdict {vs} · {eval}")
            }
            None => "No verdict".into(),
        };
        let seat = n.get("seat").and_then(|s| opt_str(s, "tokenId")).and_then(|t| t.parse::<u64>().ok()).map(ImdRoute::Worker);
        step_rows.push(ImdListRow::new(clean_single_line(opt_str(n, "key"), "Unnamed step"), check, st, tone, seat).full());
    }

    let (mut phase_mismatch, mut res_facts, mut file_rows) = (false, Vec::new(), Vec::new());
    let (output_sum, del_sum, file_count_str): (&str, String, String) = match result_raw {
        None => {
            res_facts.push(fact("Result", "Result and delivery unavailable."));
            ("Result unknown", "Delivery unknown".into(), "unknown".into())
        }
        Some(rv) => {
            if req_uuid(rv, "jobId")? != expected_id { return Err(bad("mismatched result.jobId")); }
            let r_state = req_str(rv, "state")?;
            if !r_state.eq_ignore_ascii_case(raw_state) {
                phase_mismatch = true;
                let rs = normalize_status(r_state).0;
                res_facts.push(fact(
                    "Phase sync",
                    format!("Result snapshot is from an earlier phase ({rs} vs {state}) — refresh to sync."),
                ));
                ("Result from earlier phase", "Delivery pending refresh".into(), "unknown".into())
            } else {
                let complete = req_bool(rv, "complete")?;
                let del = rv.get("delivery").map_or(DeliveryTrack::Unknown, |d| {
                    DeliveryTrack::from_raw(
                        opt_bool(d, "requested"),
                        d.get("deliveredAt").and_then(Value::as_str),
                        d.get("failure").and_then(Value::as_str),
                    )
                });
                res_facts.extend([
                    pill_fact(
                        "Result",
                        if complete { "Complete" } else { "Incomplete" },
                        if complete { ImdTone::Ready } else { ImdTone::Attention },
                    ),
                    pill_fact("Delivery", del.label(), del.tone()),
                ]);
                if let DeliveryTrack::Failed { reason, .. } = &del { res_facts.push(fact("Delivery failure", reason.clone())); }
                let reported_at = match &del {
                    DeliveryTrack::Failed { reported_at, .. } => reported_at.as_deref(),
                    DeliveryTrack::Reported { reported_at } => Some(reported_at.as_str()),
                    _ => None,
                };
                if let Some(at) = reported_at.and_then(parse_valid_rfc3339) {
                    res_facts.push(fact("Reported delivery time", fmt_utc(at)));
                }
                let files = opt_arr(rv, "files");
                for f in files.into_iter().flatten() {
                    let hash = opt_str(f, "hash").map(str::to_string);
                    file_rows.push(
                        ImdListRow::new(
                            clean_single_line(opt_str(f, "name"), "Unnamed file"),
                            fmt_bytes(opt_u64(f, "bytes").unwrap_or(0)),
                            if hash.is_some() { "Hashed" } else { "No hash" },
                            if hash.is_some() { ImdTone::Off } else { ImdTone::Attention },
                            None,
                        ).middle().with_copy("File hash", hash),
                    );
                }
                (
                    if complete { "Result complete" } else { "Result incomplete" },
                    del.label().into(),
                    fmt_u64(files.map_or(0, Vec::len) as u64),
                )
            }
        }
    };

    let mut rec_rows = Vec::new();
    let chain_sum = match records_raw.and_then(|r| opt_arr(r, "records")) {
        None => "Reported chain records unknown".into(),
        Some(recs) if recs.is_empty() => "No individual chain records listed".into(),
        Some(recs) => {
            let mut uniq = Vec::new();
            for r in recs {
                let (st, tone) = normalize_status(opt_str(r, "status").unwrap_or(""));
                uniq.push(st.to_ascii_lowercase());
                rec_rows.push(
                    ImdListRow::new(
                        format!("Chain {}", opt_u64(r, "chainId").unwrap_or(0)),
                        "IMD-reported chain record",
                        st, tone, None,
                    )
                        .with_copy("Transaction hash", opt_str(r, "txHash").map(str::to_string)),
                );
            }
            uniq.sort();
            uniq.dedup();
            format!("Reported chain records {}", uniq.join(", "))
        }
    };

    let step_total = step_rows.len() as u64;
    let progress_str = if step_total == 0 {
        "No steps listed".into()
    } else {
        format!("{}/{} accepted", fmt_u64(accepted), count_word(step_total, "step", "steps"))
    };
    let checks_dim = if verdicts == 0 {
        "No IMD-reported verdicts listed".into()
    } else {
        format!("IMD-reported: {}, {} structural", count_word(verdicts, "verdict", "verdicts"), fmt_u64(structural))
    };
    let mut exec_facts = vec![
        copy_fact("Job ID", Some(&expected_id.hyphenated().to_string())),
        fact("Updated", fmt_opt_time(job, "updatedAt", "", "Time unknown")),
    ];
    let blocked_reason = clean_single_line(opt_str(job, "blockedReason"), "");
    if !blocked_reason.is_empty() { exec_facts.push(fact("Blocked reason", blocked_reason)); }
    let mut sections = vec![
        ImdPageSection::with_facts("Six-dimension overview", vec![
            fact("1. Payment", "Not verified on public read (no linked payer order)"),
            fact("2. Admission", "Not verified on public read (observed execution only)"),
            fact("3. Execution", format!("{state} ({progress_str})")),
            fact("4. Delivery", del_sum.clone()),
            fact("5. Checks", checks_dim),
            fact("6. Chain record", chain_sum.clone()),
        ], None),
        ImdPageSection {
            title: "Execution".into(),
            headline: Some(clean_single_line(opt_str(job, "objective"), "Untitled job")),
            progress: (step_total > 0).then(|| ImdProgress { unit: "steps".into(), accepted, total: step_total }),
            facts: exec_facts, rows: step_rows, empty_text: Some("No steps listed.".into()), ..Default::default()
        },
        ImdPageSection::with_facts("Results", res_facts, None),
    ];
    if !file_rows.is_empty() {
        let mut fsec = ImdPageSection::with_rows(format!("Files ({})", fmt_u64(file_rows.len() as u64)), file_rows, None);
        fsec.collapsible = true;
        sections.push(fsec);
    }
    let mut rsec = ImdPageSection::with_rows("Reported chain records", rec_rows, Some(&chain_sum));
    rsec.footer = Some("IMD reports these checks and records. Payment, admission and finality aren't verified here.".into());
    sections.push(rsec);
    Ok(ImdPageView {
        summary: format!("{state} · {progress_str} · {output_sum} · {del_sum} · {chain_sum}"),
        draft_context: format!(
            " IMD lists {}, {} structural. File count is {file_count_str}.",
            count_word(verdicts, "verdict", "verdicts"), fmt_u64(structural),
        ),
        phase_mismatch, sections, ..Default::default()
    })
}

fn build_goal(expected_id: Uuid, goal: &Value, items_resp: Option<&Value>) -> Result<ImdPageView, ImdClientError> {
    if req_uuid(goal, "jobId")? != expected_id { return Err(bad("mismatched goal.jobId")); }
    let items_obj = goal.get("items").ok_or_else(|| bad("goal.items"))?;
    let (total, accepted, running, failed, waiting) = (
        req_u64(items_obj, "total")?, req_u64(items_obj, "accepted")?, req_u64(items_obj, "running")?,
        req_u64(items_obj, "failed")?, req_u64(items_obj, "waiting")?,
    );
    if [accepted, running, failed, waiting].into_iter().any(|x| x > total) {
        return Err(bad("goal item count exceeds total"));
    }
    let (state, tone) = normalize_status(req_str(goal, "state")?);
    let raw_items = items_resp.and_then(|v| v.as_array().or_else(|| opt_arr(v, "items")));
    let item_rows: Vec<ImdListRow> = raw_items.into_iter().flatten().enumerate().map(|(i, it)| {
        let (st, st_tone) = normalize_status(opt_str(it, "state").unwrap_or(""));
        ImdListRow::new(
            clean_single_line(opt_str(it, "title").or_else(|| opt_str(it, "objective")), "Goal item"),
            clean_single_line(opt_str(it, "id"), &format!("item-{}", i + 1)),
            st, st_tone, opt_job_route(it, "jobId"),
        )
    }).collect();
    let progress_str = if total == 0 {
        "No items listed".into()
    } else {
        format!("{}/{} accepted", fmt_u64(accepted), count_word(total, "item", "items"))
    };
    let mut sections = vec![ImdPageSection {
        title: "Goal".into(),
        headline: Some(clean_single_line(opt_str(goal, "objective"), "Untitled goal")),
        progress: (total > 0).then(|| ImdProgress { unit: "items".into(), accepted, total }),
        rows: vec![ImdListRow::new(
            "Job and results",
            expected_id.hyphenated().to_string(),
            state.clone(), tone, Some(ImdRoute::Job(expected_id)),
        )],
        ..Default::default()
    }];
    if !item_rows.is_empty() {
        sections.push(ImdPageSection::with_rows(format!("Goal items ({})", fmt_u64(item_rows.len() as u64)), item_rows, None));
    }
    Ok(ImdPageView {
        summary: format!(
            "{state} · {progress_str} · {} running · {} failed · {} waiting",
            fmt_u64(running), fmt_u64(failed), fmt_u64(waiting),
        ),
        sections, ..Default::default()
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdQuarantinedPreview {
    pub quarantined_path: PathBuf,
    pub sha256_hex: String,
    pub hash_matched: Option<bool>,
    pub size_bytes: u64,
    pub safety: BriefSafetyReport,
    pub preview_text: Option<String>,
    pub untrusted_notice: String,
}

pub fn quarantine_deliverable_bytes(
    data_dir: &Path,
    job_id: Uuid,
    file_name: &str,
    bytes: &[u8],
    expected_sha256: Option<&str>,
) -> Result<ImdQuarantinedPreview, String> {
    if bytes.len() > MAX_RESPONSE_BODY_BYTES { return Err("deliverable exceeds 4 MiB preview cap".into()); }
    let sanitized: String = file_name.rsplit(['/', '\\']).next().unwrap_or("")
        .chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .take(96).collect();
    // Strip leading dots so `.env`, `..hidden`, or `...` never create hidden dotfiles.
    let trimmed = sanitized.trim_start_matches('.');
    let leaf = if trimmed.is_empty() || trimmed.trim_matches('.').is_empty() { "artifact.bin" } else { trimmed };
    let dir = data_dir.join("imd").join("quarantine").join(job_id.hyphenated().to_string());
    make_owner_only_dir(&dir).map_err(|e| format!("quarantine dir: {e}"))?;
    let path = dir.join(leaf);
    write_owner_only_atomically(&path, bytes).map_err(|e| format!("write quarantine: {e}"))?;
    let sha256_hex = sha256_hex_bytes(bytes);
    let hash_matched = expected_sha256.map(str::trim).filter(|s| !s.is_empty())
        .map(|exp| exp.trim_start_matches("0x").eq_ignore_ascii_case(&sha256_hex));
    let safety = scan_submission_bytes_for_safety(bytes);
    let preview_text = if safety.reasons.iter().any(|r| r.contains("executable binary")) {
        None
    } else {
        std::str::from_utf8(bytes).ok().map(|s| {
            PrivacyShield::strip_invisible_smuggling_chars(s).chars()
                .filter(|&c| !c.is_control() || matches!(c, '\n' | '\r' | '\t')).take(4_000).collect()
        })
    };
    Ok(ImdQuarantinedPreview {
        quarantined_path: path, sha256_hex, hash_matched, size_bytes: bytes.len() as u64, safety, preview_text,
        untrusted_notice: "Untrusted IMD deliverable quarantined by Cloak. Review before copying or applying.".into(),
    })
}
