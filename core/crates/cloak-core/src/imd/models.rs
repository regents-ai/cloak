//! Shared IMD domain models, capability matrix, worker/delivery state machines,
//! unified page projection, and cross-tab lookup parser (PR 1–2A).

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile;

pub const IMD_PROTOCOL_VERSION: u64 = 1;
pub const IMD_API_BASE_URL: &str = "https://api.imd.fun";
pub const IMD_EXPLORER_BASE_URL: &str = "https://explorer.imd.fun";
pub const IMD_MIN_DAEMON_VERSION: (u64, u64, u64) = (0, 1, 51);
pub const MIN_VALID_UNIX_SECS: i64 = 1_577_836_800; // 2020-01-01T00:00:00Z
pub const MAX_RETRY_AFTER_SECS: u64 = 900;
pub const MAX_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LOOKUP_INPUT_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ImdRoute {
    Workers,
    Wallet(String),
    Worker(u64),
    Activity,
    Job(Uuid),
    Goal(Uuid),
}

impl ImdRoute {
    pub fn cache_key(&self) -> String {
        match self {
            Self::Workers => "workers".into(),
            Self::Wallet(a) => format!("wallet:{}", a.to_ascii_lowercase()),
            Self::Worker(id) => format!("worker:{id}"),
            Self::Activity => "activity".into(),
            Self::Job(id) => format!("job:{}", id.hyphenated()),
            Self::Goal(id) => format!("goal:{}", id.hyphenated()),
        }
    }

    pub const fn record_kind_label(&self) -> &'static str {
        match self {
            Self::Workers => "workers",
            Self::Wallet(_) => "wallet",
            Self::Worker(_) => "seat",
            Self::Activity => "activity",
            Self::Job(_) => "job",
            Self::Goal(_) => "goal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdWatchEntry {
    pub kind: String,
    pub value: String,
    pub label: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdCapabilityMatrix {
    pub public_reads_allowed: bool,
    pub unknown_server_actions: Vec<String>,
    pub summary: String,
    pub blocked_reason: Option<String>,
}

pub fn network_block_reason(profile: SecurityProfile, offline: bool, via_tor: bool, tor_ready: bool) -> Option<&'static str> {
    if offline {
        Some("Offline Session is on. Public IMD reads are paused.")
    } else if profile != SecurityProfile::PrivateCloud {
        Some("Public IMD reads require All modes in Settings → General → Connections.")
    } else if via_tor && !tor_ready {
        Some("Start Tor to read public IMD data (no direct HTTPS fallback).")
    } else {
        None
    }
}

impl ImdCapabilityMatrix {
    pub fn evaluate(
        profile: SecurityProfile,
        offline: bool,
        via_tor: bool,
        tor_ready: bool,
        protocol_version: Option<u64>,
        advertised: &[(String, String)],
    ) -> Self {
        let blocked_reason = network_block_reason(profile, offline, via_tor, tor_ready).map(str::to_string);
        let proto_ok = protocol_version.is_none_or(|v| v == IMD_PROTOCOL_VERSION);
        const KNOWN: [(&str, &str); 3] = [("job.open", "job-1"), ("job.continue", "job-1"), ("goal.start", "goal-start-1")];
        let matched = KNOWN.iter().filter(|(name, exp)| {
            advertised.iter().filter(|(a, _)| a == name).map(|(_, v)| v.as_str()).collect::<Vec<_>>() == [*exp]
        }).count();
        let mut unknown: Vec<String> = advertised.iter()
            .filter(|(a, v)| !KNOWN.iter().any(|(k, kv)| k == a && kv == v))
            .map(|(a, v)| format!("{a}@{v}")).collect();
        unknown.sort();
        unknown.dedup();
        let summary = if advertised.is_empty() {
            "Action versions unavailable"
        } else if matched == KNOWN.len() {
            "Jobs v1 · Goals v1"
        } else {
            "Missing or changed job or goal version"
        };
        Self {
            public_reads_allowed: blocked_reason.is_none() && proto_ok,
            unknown_server_actions: unknown, summary: summary.into(), blocked_reason,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImdTone {
    Ready,
    Working,
    Attention,
    Blocked,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerState {
    Ready,
    Working,
    Draining,
    OwnerPaused,
    NetworkPaused,
    Offline,
    Outdated,
    Unavailable,
    Unknown,
}

impl WorkerState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Working => "Working",
            Self::Draining => "Finishing current work",
            Self::OwnerPaused => "Owner paused",
            Self::NetworkPaused => "Network paused",
            Self::Offline => "Offline",
            Self::Outdated => "Outdated",
            Self::Unavailable => "Unavailable",
            Self::Unknown => "Unknown",
        }
    }

    pub const fn tone(self) -> ImdTone {
        match self {
            Self::Ready => ImdTone::Ready,
            Self::Working => ImdTone::Working,
            Self::Unavailable => ImdTone::Blocked,
            _ => ImdTone::Attention,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryTrack {
    Failed { reason: String, reported_at: Option<String> },
    Reported { reported_at: String },
    Requested,
    NotRequested,
    Unknown,
}

impl DeliveryTrack {
    pub fn from_raw(requested: Option<bool>, delivered_at: Option<&str>, failure: Option<&str>) -> Self {
        let valid_time = delivered_at.and_then(parse_valid_rfc3339).map(|dt| dt.to_rfc3339());
        let reason = clean_single_line(failure, "");
        if !reason.is_empty() { return Self::Failed { reason, reported_at: valid_time }; }
        if let Some(at) = valid_time { return Self::Reported { reported_at: at }; }
        match requested {
            Some(true) => Self::Requested,
            Some(false) if delivered_at.map(str::trim).filter(|s| !s.is_empty()).is_none() => Self::NotRequested,
            _ => Self::Unknown,
        }
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Failed { .. } => "Delivery failed",
            Self::Reported { .. } => "Delivery reported",
            Self::Requested => "Delivery requested",
            Self::NotRequested => "No delivery requested",
            Self::Unknown => "Delivery unknown",
        }
    }

    pub const fn tone(&self) -> ImdTone {
        match self {
            Self::Reported { .. } => ImdTone::Ready,
            Self::Requested => ImdTone::Working,
            Self::Failed { .. } => ImdTone::Blocked,
            Self::NotRequested | Self::Unknown => ImdTone::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdProgress {
    pub unit: String,
    pub accepted: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdFactRow {
    pub label: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<ImdTone>,
    #[serde(default)]
    pub copyable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdListRow {
    pub title: String,
    pub detail: String,
    pub status: String,
    pub tone: ImdTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<ImdRoute>,
    #[serde(default)]
    pub full_title: bool,
    #[serde(default)]
    pub middle_truncate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_value: Option<String>,
}

impl ImdListRow {
    pub fn new(
        title: impl Into<String>,
        detail: impl Into<String>,
        status: impl Into<String>,
        tone: ImdTone,
        target: Option<ImdRoute>,
    ) -> Self {
        Self {
            title: title.into(), detail: detail.into(), status: status.into(), tone, target,
            full_title: false, middle_truncate: false, copy_label: None, copy_value: None,
        }
    }
    pub fn with_copy(mut self, label: &str, value: Option<String>) -> Self {
        self.copy_label = Some(label.into());
        self.copy_value = value;
        self
    }
    pub fn full(mut self) -> Self { self.full_title = true; self }
    pub fn middle(mut self) -> Self { self.middle_truncate = true; self }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdPageSection {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ImdProgress>,
    #[serde(default)]
    pub facts: Vec<ImdFactRow>,
    #[serde(default)]
    pub rows: Vec<ImdListRow>,
    #[serde(default)]
    pub collapsible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
}

impl ImdPageSection {
    pub fn with_rows(title: impl Into<String>, rows: Vec<ImdListRow>, empty: Option<&str>) -> Self {
        Self { title: title.into(), rows, empty_text: empty.map(str::to_string), ..Default::default() }
    }
    pub fn with_facts(title: impl Into<String>, facts: Vec<ImdFactRow>, footer: Option<&str>) -> Self {
        Self { title: title.into(), facts, footer: footer.map(str::to_string), ..Default::default() }
    }
}

/// Universal cross-platform projection emitted once by `cloak-core::imd`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdPageView {
    pub summary: String,
    pub draft_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_state: Option<WorkerState>,
    #[serde(default)]
    pub phase_mismatch: bool,
    pub sections: Vec<ImdPageSection>,
}

impl ImdPageView {
    /// Strict identifier-free Chat draft review (matches c813cfe5 & locked Decision #7).
    pub fn safe_chat_draft(&self, route: &ImdRoute, as_of: &str, stale: bool, previous: Option<&str>) -> String {
        let change = previous.map(|p| format!(" Previously, {p}.")).unwrap_or_default();
        let freshness = if stale { "stale" } else { "public" };
        format!(
            "Explain this {freshness} IMD {} snapshot from {as_of}.\n{}.{change}{}\n\
             Separate observed progress from unknowns. Suggest a read-only check. \
             Do not run tools or infer ownership, admission, local runtime access, payment or finality.",
            route.record_kind_label(), self.summary, self.draft_context
        )
    }
}

pub fn normalize_evm_address(raw: &str) -> Option<String> {
    let t = raw.trim();
    let hex_part = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    (hex_part.len() == 40 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("0x{}", hex_part.to_ascii_lowercase()))
}

/// Cross-tab safe lookup parser (SM-13 trailing `/` fix + R-1 cross-section routing).
pub fn parse_imd_lookup(input: &str) -> Option<ImdRoute> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_LOOKUP_INPUT_CHARS { return None; }
    if let Some(addr) = normalize_evm_address(trimmed) { return Some(ImdRoute::Wallet(addr)); }
    if let Some(rest) = trimmed.strip_prefix("https://explorer.imd.fun/") {
        if rest.contains(['?', '#']) { return None; }
        let (kind, id_str) = rest.strip_suffix('/').unwrap_or(rest).split_once('/')?;
        let id = (!id_str.contains('/')).then(|| Uuid::parse_str(id_str).ok()).flatten()?;
        return match kind { "jobs" => Some(ImdRoute::Job(id)), "goals" => Some(ImdRoute::Goal(id)), _ => None };
    }
    if let Ok(id) = Uuid::parse_str(trimmed) { return Some(ImdRoute::Job(id)); }
    let seat_str = trimmed.strip_prefix('#').unwrap_or(trimmed);
    (!seat_str.is_empty() && seat_str.bytes().all(|b| b.is_ascii_digit()))
        .then(|| seat_str.parse::<u64>().ok().map(ImdRoute::Worker)).flatten()
}

pub fn normalize_status(raw: &str) -> (String, ImdTone) {
    match raw.trim().to_ascii_lowercase().as_str() {
        "completed" | "accepted" | "confirmed" => (capitalize(raw.trim()), ImdTone::Ready),
        "executing" | "working" | "running" | "queued" | "pending" | "waiting" | "submitted" | "sent" => {
            (capitalize(raw.trim()), ImdTone::Working)
        }
        "blocked" | "failed" | "rejected" => (capitalize(raw.trim()), ImdTone::Blocked),
        "cancelled" | "canceled" => ("Cancelled".into(), ImdTone::Attention),
        _ => ("Unknown".into(), ImdTone::Attention),
    }
}

pub fn normalize_enrollment_status(raw: Option<&str>) -> String {
    let clean = clean_single_line(raw, "").replace('_', " ");
    if clean.is_empty() { "Unknown".into() } else { capitalize(&clean) }
}

pub fn is_outdated_daemon(version: Option<&str>) -> bool {
    let Some(v) = version.map(str::trim).filter(|s| !s.is_empty()) else { return false; };
    let core = v.strip_prefix('v').unwrap_or(v).split('-').next().unwrap_or("");
    let mut parts = core.split('.').filter_map(|p| p.parse::<u64>().ok());
    matches!((parts.next(), parts.next(), parts.next()), (Some(maj), Some(min), Some(pat)) if (maj, min, pat) < IMD_MIN_DAEMON_VERSION)
}

pub fn parse_valid_rfc3339(raw: &str) -> Option<DateTime<Utc>> {
    let dt = DateTime::parse_from_rfc3339(raw.trim()).ok()?.with_timezone(&Utc);
    (dt.timestamp() >= MIN_VALID_UNIX_SECS).then_some(dt)
}

pub fn parse_valid_epoch_ms(ms: i64) -> Option<DateTime<Utc>> {
    let dt = (ms > 0).then(|| Utc.timestamp_millis_opt(ms).single()).flatten()?;
    (dt.timestamp() >= MIN_VALID_UNIX_SECS).then_some(dt)
}

pub fn clean_single_line(raw: Option<&str>, fallback: &str) -> String {
    let stripped = PrivacyShield::strip_invisible_smuggling_chars(raw.unwrap_or(""));
    let safe: String = stripped.chars().filter(|c| !c.is_control() || c.is_whitespace()).collect();
    let joined: String = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        fallback.into()
    } else if joined.chars().count() > 280 {
        format!("{}…", joined.chars().take(279).collect::<String>())
    } else {
        joined
    }
}

pub fn fmt_u64(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) { out.push(','); }
        out.push(ch);
    }
    out
}

pub fn fmt_bytes(bytes: u64) -> String {
    let unit = if bytes == 1 { "byte" } else { "bytes" };
    if bytes >= 1_048_576 {
        format!("{:.1} MB ({} {unit})", bytes as f64 / 1_048_576.0, fmt_u64(bytes))
    } else if bytes >= 1_024 {
        format!("{:.1} KB ({} {unit})", bytes as f64 / 1_024.0, fmt_u64(bytes))
    } else {
        format!("{} {unit}", fmt_u64(bytes))
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str().to_ascii_lowercase()),
        None => "Unknown".into(),
    }
}
