//! Boundless (`Tempo MPP`, `Base x402`, `API key`) 1-hour custom-cap session manager,
//! scoped `AgentPass` lifecycle for Nanocode (`cloak-agent`), and receipt projection.
//!
//! Invariants:
//! - Reads (`boundless_snapshot`) are strictly side-effect free.
//! - Sessions live strictly in memory (never survive relaunch) and auto-revoke on lock,
//!   pause, offline mode, profile downgrade, Tor change, SpendPolicy edit, or 1-hour expiry.
//! - Custom USD parsing uses checked `u64` integer decimal arithmetic (never float casts).
//! - Owner presence verification never holds `ServiceInner`'s mutex and revalidates
//!   `(service_generation, policy_epoch, spend_policy_fingerprint)` before committing.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::boundless::PROTOCOL_MAX_MICRO_USD;
use cloak_core::security_profile::DoorRoute;
use cloak_core::spend_guard::{SpendPolicy, SpendSnapshot, format_micro_usd};
use cloak_core::vault::WalletKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::domains::door_gateway::load_readonly_cloak_config as load_readonly_config;
use crate::domains::types::{
    ConnectedAppSpendLimits, LifecycleEvent, ServiceError, ServiceEventKind,
};
use crate::domains::workspace_agent::runtime::{
    load_provider_api_key_readonly, load_provider_wallet_readonly,
};
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update, wire_to_profile};

pub const BOUNDLESS_SESSION_DURATION_SECS: u64 = 3600;
pub const BOUNDLESS_MIN_QUOTE_MICRO_USD: u64 = 1_000;
const MAX_BOUNDLESS_RECEIPTS: usize = 50;

pub const BOUNDLESS_BASE_PRESET_CAPS: &[u64] = &[
    250_000,    // $0.25
    1_000_000,  // $1.00
    5_000_000,  // $5.00
    10_000_000, // $10.00
    25_000_000, // $25.00
];

pub const BOUNDLESS_TEMPO_PRESET_CAPS: &[u64] = &[
    1_000_000,  // $1.00
    5_000_000,  // $5.00
    10_000_000, // $10.00
    25_000_000, // $25.00
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoundlessRailKind {
    #[default]
    Tempo,
    BaseX402,
    ApiKey,
}

impl BoundlessRailKind {
    pub const ALL: &'static [Self] = &[Self::Tempo, Self::BaseX402, Self::ApiKey];

    pub const fn from_route_id(route_id: &str) -> Option<Self> {
        match route_id.as_bytes() {
            b"tempo" | b"boundless" => Some(Self::Tempo),
            b"boundless_x402" | b"boundlessX402" => Some(Self::BaseX402),
            b"boundless_key" | b"boundlessKey" => Some(Self::ApiKey),
            _ => None,
        }
    }

    pub const fn route_id(self) -> &'static str {
        match self {
            Self::Tempo => "tempo",
            Self::BaseX402 => "boundless_x402",
            Self::ApiKey => "boundless_key",
        }
    }

    pub const fn door_route(self) -> DoorRoute {
        match self {
            Self::Tempo => DoorRoute::Tempo,
            Self::BaseX402 => DoorRoute::BoundlessX402,
            Self::ApiKey => DoorRoute::BoundlessKey,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tempo => "Tempo MPP (USDC.e)",
            Self::BaseX402 => "Base x402 (USDC)",
            Self::ApiKey => "Boundless API key",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Tempo => "Tempo MPP",
            Self::BaseX402 => "Base x402",
            Self::ApiKey => "API key",
        }
    }

    pub const fn presets_micro_usd(self) -> &'static [u64] {
        match self {
            Self::Tempo => BOUNDLESS_TEMPO_PRESET_CAPS,
            Self::BaseX402 => BOUNDLESS_BASE_PRESET_CAPS,
            Self::ApiKey => &[],
        }
    }

    pub const fn requires_wallet_payment(self) -> bool {
        matches!(self, Self::Tempo | Self::BaseX402)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoundlessSessionScopeKind {
    #[default]
    AllBoundless,
    NanocodeAgent {
        thread_id: Option<String>,
        project_grant_id: Option<String>,
    },
    ConnectedApp {
        app_id: Option<String>,
    },
}

impl BoundlessSessionScopeKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::AllBoundless => "Chat & Nanocode",
            Self::NanocodeAgent { .. } => "Nanocode Agent",
            Self::ConnectedApp { .. } => "Connected App",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundlessSessionSnapshot {
    pub session_id: Uuid,
    pub rail: BoundlessRailKind,
    pub scope: BoundlessSessionScopeKind,
    pub model: String,
    pub transport: String,
    pub payer: Option<String>,
    pub per_call_cap_micro_usd: u64,
    pub budget_micro_usd: Option<u64>,
    pub used_micro_usd: u64,
    pub remaining_micro_usd: Option<u64>,
    pub remaining_secs: u64,
    pub expires_at_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundlessReceiptEntry {
    pub id: Uuid,
    pub timestamp_unix: i64,
    pub rail: BoundlessRailKind,
    pub caller: String,
    pub model: String,
    pub gross_micro_usd: u64,
    pub refund_micro_usd: u64,
    pub net_micro_usd: u64,
    pub payment_tx: Option<String>,
    pub refund_tx: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundlessServiceSnapshot {
    pub active_session: Option<BoundlessSessionSnapshot>,
    pub per_call_cap_micro_usd: u64,
    pub max_session_budget_micro_usd: Option<u64>,
    pub spend_guard_enabled: bool,
    pub tempo_wallet_ready: bool,
    pub base_wallet_ready: bool,
    pub api_key_ready: bool,
    pub payer_address: Option<String>,
    pub token_tor: bool,
    pub tor_available: bool,
    pub active_pass_count: usize,
    pub recent_receipts: Vec<BoundlessReceiptEntry>,
}

#[derive(Debug, Clone)]
pub(crate) struct BoundlessTaskSession {
    pub session_id: Uuid,
    pub rail: BoundlessRailKind,
    pub scope: BoundlessSessionScopeKind,
    pub model: String,
    pub transport: String,
    pub payer: Option<String>,
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub spend_policy_fingerprint: String,
    pub per_call_cap_micro_usd: u64,
    pub budget_micro_usd: Option<u64>,
    pub used_micro_usd: u64,
    pub expires_at: Instant,
    pub expires_at_unix: i64,
}

impl BoundlessTaskSession {
    pub(crate) fn remaining_micro_usd(&self) -> Option<u64> {
        self.budget_micro_usd
            .map(|total| total.saturating_sub(self.used_micro_usd))
    }

    pub(crate) fn is_live(
        &self,
        now: Instant,
        policy_epoch: u64,
        service_generation: u64,
        spend_fp: &str,
        apps_paused: bool,
    ) -> bool {
        !apps_paused
            && now < self.expires_at
            && self.policy_epoch == policy_epoch
            && self.service_generation == service_generation
            && self.spend_policy_fingerprint == spend_fp
            && match (self.rail, self.remaining_micro_usd()) {
                (BoundlessRailKind::BaseX402, Some(rem)) => rem >= BOUNDLESS_MIN_QUOTE_MICRO_USD,
                (BoundlessRailKind::Tempo, Some(rem)) => rem > 0,
                _ => true,
            }
    }

    pub(crate) fn snapshot(&self, now: Instant) -> BoundlessSessionSnapshot {
        let remaining_secs = self.expires_at.saturating_duration_since(now).as_secs();
        BoundlessSessionSnapshot {
            session_id: self.session_id,
            rail: self.rail,
            scope: self.scope.clone(),
            model: self.model.clone(),
            transport: self.transport.clone(),
            payer: self.payer.clone(),
            per_call_cap_micro_usd: self.per_call_cap_micro_usd,
            budget_micro_usd: self.budget_micro_usd,
            used_micro_usd: self.used_micro_usd,
            remaining_micro_usd: self.remaining_micro_usd(),
            remaining_secs,
            expires_at_unix: self.expires_at_unix,
        }
    }

    pub(crate) fn matches_request(
        &self,
        rail: BoundlessRailKind,
        model: &str,
        transport: &str,
        payer: Option<&str>,
    ) -> bool {
        let model_matches = self.model.is_empty() || self.model == model;
        let payer_matches = match (&self.payer, payer) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, _) => true,
            (Some(_), None) => false,
        };
        self.rail == rail && self.transport == transport && model_matches && payer_matches
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ScopedBoundlessAgentPass {
    pub thread_id: String,
    pub project_grant_id: String,
    pub rail: BoundlessRailKind,
    pub model: String,
    pub transport: String,
    pub payer: Option<String>,
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub spend_policy_fingerprint: String,
    pub session_id: Option<Uuid>,
}

#[derive(Debug, Default)]
pub(crate) struct BoundlessRuntimeState {
    pub startup_error: Option<cloak_door::DoorFailure>,
    pub active_session: Option<BoundlessTaskSession>,
    pub active_passes: BTreeMap<Uuid, ScopedBoundlessAgentPass>,
    pub recent_receipts: VecDeque<BoundlessReceiptEntry>,
    pub cloud_routing: CloudAgentRoutingState,
}

/// Ordered list of every cloud `DoorRoute` supported by Cloak's extensible agent routing.
pub const ALL_CLOUD_ROUTES: &[DoorRoute] = &[
    DoorRoute::Tempo,
    DoorRoute::BoundlessX402,
    DoorRoute::BoundlessKey,
    DoorRoute::Near,
    DoorRoute::Venice,
    DoorRoute::Surplus,
    DoorRoute::Zkapi,
    DoorRoute::Phala,
    DoorRoute::OpenRouter,
    DoorRoute::PrimeInference,
    DoorRoute::Malibu,
    DoorRoute::Pearl,
    DoorRoute::OrbioIncognito,
    DoorRoute::OrbioGateway,
    DoorRoute::OpenGradientPrivate,
    DoorRoute::OpenGradientVerified,
    DoorRoute::Engy,
    DoorRoute::DeepInfra,
    DoorRoute::AkashMl,
    DoorRoute::Dolphin,
    DoorRoute::Gray,
    DoorRoute::Chutes,
    DoorRoute::Blackthorn,
    DoorRoute::Antseed,
];

/// Flagship cloud routes cycled cleanly from the compact native OS menu bar / tray.
pub const TRAY_CYCLE_CLOUD_ROUTES: &[DoorRoute] = &[
    DoorRoute::Tempo,
    DoorRoute::BoundlessX402,
    DoorRoute::BoundlessKey,
    DoorRoute::Near,
    DoorRoute::Venice,
    DoorRoute::Surplus,
    DoorRoute::Phala,
    DoorRoute::OpenRouter,
    DoorRoute::PrimeInference,
    DoorRoute::Malibu,
    DoorRoute::Pearl,
    DoorRoute::Zkapi,
];

pub fn cloud_route_short_label(route: DoorRoute) -> &'static str {
    match route {
        DoorRoute::Tempo => "Boundless · Tempo",
        DoorRoute::BoundlessX402 => "Boundless · Base",
        DoorRoute::BoundlessKey => "Boundless · API key",
        DoorRoute::Near => "NEAR AI",
        DoorRoute::Venice => "Venice",
        DoorRoute::Surplus => "Surplus",
        DoorRoute::Zkapi => "Anon Inference",
        DoorRoute::Phala => "Phala",
        DoorRoute::OpenRouter => "OpenRouter",
        DoorRoute::PrimeInference => "Prime Intellect",
        DoorRoute::Malibu => "Malibu",
        DoorRoute::Pearl => "Pearl",
        DoorRoute::OrbioIncognito => "Orbio Incognito",
        DoorRoute::OrbioGateway => "Orbio Gateway",
        DoorRoute::OpenGradientPrivate => "OpenGradient Private",
        DoorRoute::OpenGradientVerified => "OpenGradient Verified",
        DoorRoute::Engy => "Engy",
        DoorRoute::DeepInfra => "DeepInfra",
        DoorRoute::AkashMl => "AkashML",
        DoorRoute::Dolphin => "Dolphin",
        DoorRoute::Gray => "Gray.ai",
        DoorRoute::Chutes => "Chutes",
        DoorRoute::Blackthorn => "Blackthorn",
        DoorRoute::Antseed => "Antseed",
        DoorRoute::Local => "Local",
    }
}

pub fn cloud_route_next_in_cycle(route: DoorRoute) -> DoorRoute {
    let idx = TRAY_CYCLE_CLOUD_ROUTES
        .iter()
        .position(|&r| r == route)
        .map_or(0, |i| (i + 1) % TRAY_CYCLE_CLOUD_ROUTES.len());
    TRAY_CYCLE_CLOUD_ROUTES[idx]
}

pub fn cloud_route_uses_tor_toggle(route: DoorRoute) -> bool {
    matches!(
        route,
        DoorRoute::Tempo
            | DoorRoute::BoundlessX402
            | DoorRoute::BoundlessKey
            | DoorRoute::Near
            | DoorRoute::Venice
            | DoorRoute::Surplus
            | DoorRoute::Phala
            | DoorRoute::PrimeInference
            | DoorRoute::Pearl
            | DoorRoute::OrbioIncognito
            | DoorRoute::OrbioGateway
            | DoorRoute::OpenGradientPrivate
            | DoorRoute::OpenGradientVerified
            | DoorRoute::Gray
            | DoorRoute::Blackthorn
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRouteCompatibility {
    pub compatible: bool,
    pub reason: Option<String>,
    pub suggested_alternatives: Vec<DoorRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncompatibleCloudApp {
    pub app_name: String,
    pub requested_route: DoorRoute,
    pub reason: String,
    pub suggested_alternatives: Vec<DoorRoute>,
}

/// Checks whether a coding app or tool ID supports `route` directly without silent substitution.
pub fn cloud_route_compatibility_for_app(
    app_name_or_tool_id: &str,
    route: DoorRoute,
) -> CloudRouteCompatibility {
    let norm = app_name_or_tool_id.trim().to_ascii_lowercase();
    let needs_non_x402 = matches!(
        norm.as_str(),
        "claude-code"
            | "claude code"
            | "claude-desktop"
            | "claude desktop"
            | "codex"
            | "chatgpt"
            | "t3-desktop"
            | "t3 desktop"
    );
    if route == DoorRoute::BoundlessX402 && needs_non_x402 {
        return CloudRouteCompatibility {
            compatible: false,
            reason: Some(
                "Boundless · Base requires native Chat Completions; choose Boundless · Tempo or \
                 Boundless · API key for this app."
                    .into(),
            ),
            suggested_alternatives: vec![DoorRoute::Tempo, DoorRoute::BoundlessKey],
        };
    }
    CloudRouteCompatibility {
        compatible: true,
        reason: None,
        suggested_alternatives: Vec::new(),
    }
}

/// Preserves the caller's chosen route without silently substituting another payment rail.
/// Use `cloud_route_compatibility_for_app` to inspect explicit incompatibilities and alternatives.
pub fn cloud_route_effective_for_tool(_tool_id: &str, route: DoorRoute) -> DoorRoute {
    route
}

#[derive(Debug, Clone)]
pub(crate) struct CloudAgentRoutingState {
    pub selected_route: DoorRoute,
    pub enabled: bool,
    pub saved_non_cloud_route: DoorRoute,
    pub suspended_app_ids: Vec<Uuid>,
}

impl Default for CloudAgentRoutingState {
    fn default() -> Self {
        Self {
            selected_route: DoorRoute::Tempo,
            enabled: false,
            saved_non_cloud_route: DoorRoute::Local,
            suspended_app_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentRoutingSnapshot {
    pub enabled: bool,
    pub selected_route: DoorRoute,
    pub route_label: String,
    pub next_route_label: String,
    #[serde(default)]
    pub ranked_routes: Vec<DoorRoute>,
    pub token_tor: bool,
    pub tor_available: bool,
    pub can_toggle_tor: bool,
    pub security_profile: cloak_core::security_profile::SecurityProfile,
    pub offline: bool,
    pub paranoid: bool,
    pub blocked: bool,
    pub routed_agent_count: usize,
    pub active_session_label: Option<String>,
    pub allowance_label: String,
    pub per_call_cap_micro_usd: u64,
    #[serde(default)]
    pub skipped_local_only_apps: Vec<String>,
    #[serde(default)]
    pub skipped_paused_apps: Vec<String>,
    #[serde(default)]
    pub incompatible_apps: Vec<IncompatibleCloudApp>,
}

impl BoundlessRuntimeState {
    pub(crate) fn invalidate_all(&mut self) {
        self.active_session = None;
        self.active_passes.clear();
    }

    pub(crate) fn push_receipt(&mut self, entry: BoundlessReceiptEntry) {
        self.recent_receipts.push_front(entry);
        while self.recent_receipts.len() > MAX_BOUNDLESS_RECEIPTS {
            self.recent_receipts.pop_back();
        }
    }
}

/// Checked pure-integer USD parser (up to 6 fractional digits, optional leading `$` and
/// thousands commas). Rejects empty, negative, `NaN`, `Inf`, zero, >6 decimals, and overflow.
pub fn parse_usd_micros_checked(raw: &str) -> Result<u64, String> {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix('$') {
        s = rest.trim();
    }
    if s.is_empty() {
        return Err("Enter a USD amount greater than $0.".into());
    }
    if s.starts_with('-') || s.starts_with('+') {
        return Err("Enter a positive USD amount (up to 6 decimals).".into());
    }
    let mut parts = s.split('.');
    let raw_whole = parts.next().unwrap_or("");
    let raw_frac = parts.next();
    if parts.next().is_some() {
        return Err("Enter a valid USD amount with at most one decimal point.".into());
    }
    let whole_clean = if raw_whole.contains(',') {
        let groups: Vec<&str> = raw_whole.split(',').collect();
        if groups.len() < 2
            || !(1..=3).contains(&groups[0].len())
            || !groups[0].bytes().all(|b| b.is_ascii_digit())
            || !groups[1..]
                .iter()
                .all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("Enter a valid USD amount (e.g. 5.00 or 25.50).".into());
        }
        groups.concat()
    } else if raw_whole.is_empty() {
        "0".to_owned()
    } else {
        raw_whole.to_owned()
    };
    let frac_str = raw_frac.unwrap_or("");
    if (raw_whole.is_empty() && frac_str.is_empty())
        || !whole_clean.bytes().all(|b| b.is_ascii_digit())
        || !frac_str.bytes().all(|b| b.is_ascii_digit())
        || frac_str.len() > 6
    {
        return Err("Enter a valid USD amount (up to 6 decimals).".into());
    }
    let whole: u64 = whole_clean
        .parse()
        .map_err(|_| "USD amount is too large.".to_owned())?;
    let scaled = whole
        .checked_mul(1_000_000)
        .ok_or_else(|| "USD amount is too large.".to_owned())?;
    let frac: u64 = if frac_str.is_empty() {
        0
    } else {
        let parsed: u64 = frac_str
            .parse()
            .map_err(|_| "Enter a valid USD amount (up to 6 decimals).".to_owned())?;
        parsed
            .checked_mul(10u64.pow((6 - frac_str.len()) as u32))
            .ok_or_else(|| "USD amount is too large.".to_owned())?
    };
    let total = scaled
        .checked_add(frac)
        .ok_or_else(|| "USD amount is too large.".to_owned())?;
    if total == 0 {
        return Err("Enter a USD amount greater than $0.".into());
    }
    Ok(total)
}

/// Per-request ceiling derived from `SpendPolicy.per_call_limit_micro_usd` when Spend Guard is
/// enabled, or the protocol sanity guard (`$1,000`) when disabled — never `$0.05` or `$0.25`.
pub fn effective_boundless_per_call_cap_micro_usd(policy: &SpendPolicy) -> u64 {
    if policy.enabled {
        policy.per_call_limit_micro_usd.min(PROTOCOL_MAX_MICRO_USD)
    } else {
        PROTOCOL_MAX_MICRO_USD
    }
}

/// Active maximum 1-hour session cap bounded by Spend Guard daily/monthly limits when enabled.
/// Returns `None` when Spend Guard is disabled (allowing any positive custom 1-hour cap).
pub fn max_boundless_session_budget_micro_usd(
    policy: &SpendPolicy,
    snapshot: Option<&SpendSnapshot>,
) -> Option<u64> {
    if !policy.enabled {
        return None;
    }
    let Some(snap) = snapshot else {
        let mut cap = policy.daily_limit_micro_usd;
        if let Some(m) = policy.monthly_limit_micro_usd {
            cap = cap.min(m);
        }
        return Some(cap);
    };
    if snap.corruption.is_some() {
        return Some(0);
    }
    let mut cap = snap.remaining_today_micro_usd(policy.daily_limit_micro_usd);
    if let Some(m) = policy.monthly_limit_micro_usd {
        cap = cap.min(snap.remaining_this_month_micro_usd(m));
    }
    Some(cap)
}

pub fn validate_boundless_session_budget(
    rail: BoundlessRailKind,
    amount_micro_usd: u64,
    min_exclusive_micro_usd: u64,
    max_allowed_micro_usd: Option<u64>,
) -> Result<u64, String> {
    if amount_micro_usd == 0 {
        return Err("Enter a 1-hour spending cap greater than $0.".into());
    }
    if rail == BoundlessRailKind::BaseX402 && amount_micro_usd < BOUNDLESS_MIN_QUOTE_MICRO_USD {
        return Err("Boundless Base x402 minimum is $0.001.".into());
    }
    if amount_micro_usd <= min_exclusive_micro_usd {
        return Err(format!(
            "Must be greater than {}.",
            format_micro_usd(min_exclusive_micro_usd)
        ));
    }
    if let Some(max_allowed) = max_allowed_micro_usd
        && amount_micro_usd > max_allowed
    {
        return Err(format!(
            "Exceeds active Spend Guard limit ({} available).",
            format_micro_usd(max_allowed)
        ));
    }
    Ok(amount_micro_usd)
}

pub(crate) fn spend_policy_fingerprint(policy: &SpendPolicy) -> String {
    let raw = serde_json::to_vec(policy).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    hex::encode(hasher.finalize())
}

impl DesktopService {
    pub(crate) fn live_spend_policy_and_snapshot(&self) -> (SpendPolicy, Option<SpendSnapshot>) {
        if let Some(door) = self.door_spend_sink() {
            let policy = door.config().spend_policy;
            let snap = door.spend_snapshot();
            return (policy, Some(snap));
        }
        let (ws_root, ro) = {
            let g = self.lock_inner();
            (
                g.workspace_agent.workspace_root.clone(),
                g.readonly_host_dir.clone(),
            )
        };
        let cfg = load_readonly_config(&ws_root, ro.as_deref());
        (cfg.spend_policy, None)
    }

    /// Strictly side-effect-free projection of Boundless rail readiness, active 1-hour session,
    /// active caps, and recent receipts.
    pub fn boundless_snapshot(&self) -> BoundlessServiceSnapshot {
        let (policy, spend_snap) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let (ws_root, ro, tor_available, active, passes, receipts) = {
            let g = self.lock_inner();
            let now = Instant::now();
            let live_session = g
                .boundless
                .active_session
                .as_ref()
                .filter(|s| {
                    !g.meta.locked
                        && !g.meta.offline_session_enforced
                        && wire_to_profile(&g.meta.security_profile).allows_token_inference()
                        && s.is_live(
                            now,
                            g.meta.policy_epoch,
                            g.meta.service_generation,
                            &spend_fp,
                            g.meta.apps_paused,
                        )
                })
                .map(|s| s.snapshot(now));
            (
                g.workspace_agent.workspace_root.clone(),
                g.readonly_host_dir.clone(),
                g.meta.tor_available,
                live_session,
                g.boundless.active_passes.len(),
                g.boundless.recent_receipts.iter().cloned().collect(),
            )
        };
        let cfg = load_readonly_config(&ws_root, ro.as_deref());
        let payer_address =
            load_provider_wallet_readonly(WalletKind::Tempo, &ws_root, ro.as_deref())
                .ok()
                .flatten()
                .map(|(addr, _)| addr);
        let api_key_ready =
            load_provider_api_key_readonly("boundless_key", &ws_root, ro.as_deref())
                .ok()
                .flatten()
                .is_some();
        let wallet_ready = payer_address.is_some();

        BoundlessServiceSnapshot {
            active_session: active,
            per_call_cap_micro_usd: effective_boundless_per_call_cap_micro_usd(&policy),
            max_session_budget_micro_usd: max_boundless_session_budget_micro_usd(
                &policy,
                spend_snap.as_ref(),
            ),
            spend_guard_enabled: policy.enabled,
            tempo_wallet_ready: wallet_ready,
            base_wallet_ready: wallet_ready,
            api_key_ready,
            payer_address,
            token_tor: cfg.firewall_snapshot.token_tor,
            tor_available,
            active_pass_count: passes,
            recent_receipts: receipts,
        }
    }

    /// Grants a fresh in-memory 1-hour Boundless session (with any user-chosen custom USD cap
    /// validated against active SpendPolicy when enabled). Runs OS owner presence confirmation
    /// on paid rails (`BaseX402` and `Tempo`) outside the service mutex.
    pub fn grant_boundless_session(
        &self,
        rail: BoundlessRailKind,
        scope: BoundlessSessionScopeKind,
        model: String,
        budget_micro_usd: Option<u64>,
        custom_usd_input: Option<&str>,
    ) -> Result<BoundlessSessionSnapshot, ServiceError> {
        let (policy, spend_snap) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let max_allowed = max_boundless_session_budget_micro_usd(&policy, spend_snap.as_ref());
        let per_call = effective_boundless_per_call_cap_micro_usd(&policy);

        let resolved_budget: Option<u64> = match (rail, custom_usd_input, budget_micro_usd) {
            (BoundlessRailKind::ApiKey, _, _) => None,
            (_, Some(raw), _) => {
                let parsed =
                    parse_usd_micros_checked(raw).map_err(ServiceError::ExecutionBlocked)?;
                let validated = validate_boundless_session_budget(rail, parsed, 0, max_allowed)
                    .map_err(ServiceError::ExecutionBlocked)?;
                Some(validated)
            }
            (_, None, Some(micros)) => {
                let validated = validate_boundless_session_budget(rail, micros, 0, max_allowed)
                    .map_err(ServiceError::ExecutionBlocked)?;
                Some(validated)
            }
            (BoundlessRailKind::BaseX402, None, None) => {
                return Err(ServiceError::ExecutionBlocked(
                    "Choose a preset or enter a custom 1-hour Base x402 spending cap.".into(),
                ));
            }
            (BoundlessRailKind::Tempo, None, None) => None,
        };

        let (ws_root, ro, fixture_mode, policy_epoch, service_gen, auth_gen) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::Locked(
                    "Unlock Cloak before granting a Boundless session.".into(),
                ));
            }
            if g.meta.offline_session_enforced {
                return Err(ServiceError::ExecutionBlocked(
                    "Boundless sessions are unavailable while Offline Session is active.".into(),
                ));
            }
            let profile = wire_to_profile(&g.meta.security_profile);
            if !profile.allows_token_inference() {
                return Err(ServiceError::ExecutionBlocked(
                    "Switch Allowed connections to Private Cloud to authorize Boundless.".into(),
                ));
            }
            if g.meta.apps_paused {
                return Err(ServiceError::ExecutionBlocked(
                    "Resume Connected Apps before granting a Boundless session.".into(),
                ));
            }
            (
                g.workspace_agent.workspace_root.clone(),
                g.readonly_host_dir.clone(),
                g.fixture_mode,
                g.meta.policy_epoch,
                g.meta.service_generation,
                g.presence_lock_epoch,
            )
        };

        let cfg = load_readonly_config(&ws_root, ro.as_deref());
        let transport = if cfg.firewall_snapshot.token_tor {
            "tor".to_owned()
        } else {
            "direct".to_owned()
        };
        let payer = if rail.requires_wallet_payment() {
            let wallet = load_provider_wallet_readonly(WalletKind::Tempo, &ws_root, ro.as_deref())
                .map_err(ServiceError::Runtime)?;
            let Some((addr, _)) = wallet else {
                return Err(ServiceError::ExecutionBlocked(
                    "Create or fund your Boundless wallet in Cloud & Credits first.".into(),
                ));
            };
            Some(addr)
        } else {
            let key = load_provider_api_key_readonly("boundless_key", &ws_root, ro.as_deref())
                .map_err(ServiceError::Runtime)?;
            if key.is_none() {
                return Err(ServiceError::ExecutionBlocked(
                    "Add your Boundless API key in Cloud & Credits first.".into(),
                ));
            }
            None
        };

        let trimmed_model = model.trim().to_owned();
        if rail.requires_wallet_payment() && !fixture_mode {
            let model_label = if trimmed_model.is_empty() {
                "selected Boundless model".to_owned()
            } else {
                trimmed_model.clone()
            };
            let cap_phrase = match resolved_budget {
                Some(b) => format!("up to {}", format_micro_usd(b)),
                None => "under your active Spend Guard limits".into(),
            };
            let reason = format!(
                "allow {} to spend {} on {} for Boundless · {} for 1 hour",
                scope.label(),
                cap_phrase,
                rail.label(),
                model_label
            );
            self.owner_presence_auth
                .verify_presence(&reason, auth_gen)
                .map_err(|e| {
                    ServiceError::ExecutionBlocked(format!(
                        "Owner authentication cancelled or failed: {e}"
                    ))
                })?;
        }

        let (live_policy, _) = self.live_spend_policy_and_snapshot();
        let live_fp = spend_policy_fingerprint(&live_policy);
        let now = Instant::now();
        let expires_at = now + Duration::from_secs(BOUNDLESS_SESSION_DURATION_SECS);
        let expires_at_unix = Utc::now().timestamp() + BOUNDLESS_SESSION_DURATION_SECS as i64;
        let effective_per_call = resolved_budget.map_or(per_call, |b| per_call.min(b));

        let mut g = self.lock_inner();
        if g.meta.locked
            || g.meta.offline_session_enforced
            || g.meta.apps_paused
            || g.meta.policy_epoch != policy_epoch
            || g.meta.service_generation != service_gen
            || live_fp != spend_fp
        {
            return Err(ServiceError::ExecutionBlocked(
                "Security posture or spending rules changed during approval. Review and try again."
                    .into(),
            ));
        }

        let session = BoundlessTaskSession {
            session_id: Uuid::new_v4(),
            rail,
            scope,
            model: trimmed_model,
            transport,
            payer,
            policy_epoch,
            service_generation: service_gen,
            spend_policy_fingerprint: spend_fp,
            per_call_cap_micro_usd: effective_per_call,
            budget_micro_usd: resolved_budget,
            used_micro_usd: 0,
            expires_at,
            expires_at_unix,
        };
        let snap = session.snapshot(now);
        g.boundless.active_session = Some(session);
        broadcast_workspace_update(&mut g, None);
        Ok(snap)
    }

    pub fn revoke_boundless_session(&self, _reason: &str) {
        let mut g = self.lock_inner();
        if g.boundless.active_session.is_some() || !g.boundless.active_passes.is_empty() {
            g.boundless.invalidate_all();
            broadcast_workspace_update(&mut g, None);
        }
    }

    fn resolve_boundless_rail_session(
        g: &ServiceInner,
        spend: (&str, u64),
        rail: BoundlessRailKind,
        model: &str,
        transport: &str,
        payer: Option<&str>,
        nanocode: bool,
    ) -> Result<(Option<Uuid>, u64), String> {
        let (spend_fp, per_call) = spend;
        if nanocode {
            if g.meta.locked {
                return Err("Unlock Cloak before running Nanocode on Boundless.".into());
            }
            if g.meta.offline_session_enforced {
                return Err(
                    "Nanocode on Boundless is paused while Offline Session is active.".into(),
                );
            }
            if g.meta.apps_paused {
                return Err("Resume Connected Apps before running Nanocode on Boundless.".into());
            }
            if !wire_to_profile(&g.meta.security_profile).allows_token_inference() {
                return Err(
                    "Switch Allowed connections to Private Cloud to run Nanocode on Boundless."
                        .into(),
                );
            }
        } else if g.meta.locked || g.meta.offline_session_enforced || g.meta.apps_paused {
            return Err("Boundless is unavailable in the current posture.".into());
        }
        let now = Instant::now();
        let session = g.boundless.active_session.as_ref().filter(|s| {
            s.is_live(
                now,
                g.meta.policy_epoch,
                g.meta.service_generation,
                spend_fp,
                g.meta.apps_paused,
            ) && s.matches_request(rail, model, transport, payer)
        });
        match (rail, session) {
            (BoundlessRailKind::BaseX402 | BoundlessRailKind::Tempo, Some(s)) => {
                let rem = s.remaining_micro_usd().unwrap_or(u64::MAX);
                Ok((
                    Some(s.session_id),
                    per_call.min(s.per_call_cap_micro_usd).min(rem),
                ))
            }
            (BoundlessRailKind::BaseX402, None) if nanocode => Err(
                "Authorize a 1-hour Base x402 session (preset or custom USD cap) above the \
                 composer or in Cloud → Boundless before running Nanocode on Base x402."
                    .into(),
            ),
            (BoundlessRailKind::BaseX402, None) => Err(
                "Authorize a 1-hour Base x402 session (preset or custom USD cap) above the \
                 composer or in Cloud → Boundless before paying on Base."
                    .into(),
            ),
            (BoundlessRailKind::Tempo, None) if nanocode => Err(
                "Authorize a 1-hour Tempo session (standard limits or custom USD cap) above the \
                 composer or in Cloud → Boundless before running Nanocode on Tempo."
                    .into(),
            ),
            (BoundlessRailKind::Tempo, None) => Ok((None, per_call)),
            (BoundlessRailKind::ApiKey, maybe_s) => Ok((maybe_s.map(|s| s.session_id), per_call)),
        }
    }

    /// Strictly side-effect-free pre-check verifying that Nanocode can mint a scoped
    /// `AgentPass` on this Boundless rail right now (called before allocating a thread turn).
    pub(crate) fn precheck_boundless_agent_session(
        &self,
        rail: BoundlessRailKind,
        model: &str,
        transport: &str,
        payer: Option<&str>,
    ) -> Result<u64, String> {
        let (policy, _) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let per_call = effective_boundless_per_call_cap_micro_usd(&policy);
        let g = self.lock_inner();
        Self::resolve_boundless_rail_session(
            &g,
            (&spend_fp, per_call),
            rail,
            model,
            transport,
            payer,
            true,
        )
        .map(|(_, cap)| cap)
    }

    /// Mints a scoped, ephemeral `AgentPass` for a single Nanocode run on a Boundless rail.
    /// Paid rails (`BaseX402`, `Tempo`) require an active matching 1-hour session unless
    /// `ApiKey` is selected.
    pub(crate) fn begin_boundless_agent_pass(
        &self,
        thread_id: &str,
        project_grant_id: &str,
        rail: BoundlessRailKind,
        model: &str,
        transport: &str,
        payer: Option<&str>,
    ) -> Result<(Uuid, Option<Uuid>, u64), String> {
        let (policy, _) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let per_call = effective_boundless_per_call_cap_micro_usd(&policy);
        let mut g = self.lock_inner();
        let (session_id, effective_cap) = Self::resolve_boundless_rail_session(
            &g,
            (&spend_fp, per_call),
            rail,
            model,
            transport,
            payer,
            true,
        )?;
        let pass_id = Uuid::new_v4();
        let (policy_epoch, service_generation) = (g.meta.policy_epoch, g.meta.service_generation);
        g.boundless.active_passes.insert(
            pass_id,
            ScopedBoundlessAgentPass {
                thread_id: thread_id.to_owned(),
                project_grant_id: project_grant_id.to_owned(),
                rail,
                model: model.to_owned(),
                transport: transport.to_owned(),
                payer: payer.map(str::to_owned),
                policy_epoch,
                service_generation,
                spend_policy_fingerprint: spend_fp,
                session_id,
            },
        );
        Ok((pass_id, session_id, effective_cap))
    }

    /// Revalidates an active `ScopedBoundlessAgentPass` (and its 1-hour session if paid) before
    /// every single Nanocode tool-loop turn. Returns the live per-call ceiling in micro-USD.
    pub(crate) fn revalidate_boundless_agent_pass(&self, pass_id: Uuid) -> Result<u64, String> {
        let (policy, _) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let per_call = effective_boundless_per_call_cap_micro_usd(&policy);
        let now = Instant::now();
        let g = self.lock_inner();
        if g.meta.locked || g.meta.offline_session_enforced || g.meta.apps_paused {
            return Err(
                "Boundless session ended because Cloak posture or pause state changed.".into(),
            );
        }
        let Some(pass) = g.boundless.active_passes.get(&pass_id) else {
            return Err("Boundless agent pass was revoked.".into());
        };
        if pass.policy_epoch != g.meta.policy_epoch
            || pass.service_generation != g.meta.service_generation
            || pass.spend_policy_fingerprint != spend_fp
        {
            return Err("Security posture or spending policy changed. Start a new session.".into());
        }
        if g.workspace_agent.gate_store.is_tombstoned(&pass.thread_id) {
            return Err("Conversation was removed.".into());
        }
        if g.workspace_agent
            .grants
            .get(&pass.project_grant_id)
            .is_none_or(|grant| grant.revoked)
        {
            return Err("Project folder access was revoked.".into());
        }
        if let Some(sid) = pass.session_id {
            let Some(session) = g
                .boundless
                .active_session
                .as_ref()
                .filter(|s| s.session_id == sid)
            else {
                return Err("The 1-hour Boundless session ended.".into());
            };
            if !session.is_live(
                now,
                g.meta.policy_epoch,
                g.meta.service_generation,
                &spend_fp,
                g.meta.apps_paused,
            ) || !session.matches_request(
                pass.rail,
                &pass.model,
                &pass.transport,
                pass.payer.as_deref(),
            ) {
                return Err("The 1-hour Boundless session expired or reached its budget.".into());
            }
            let rem = session.remaining_micro_usd().unwrap_or(per_call);
            return Ok(per_call.min(session.per_call_cap_micro_usd).min(rem));
        }
        Ok(per_call)
    }

    /// Checks active 1-hour Base x402 / Tempo session for an Ask turn (without an `AgentPass`)
    /// and returns `(session_id, live_per_call_limit)`.
    pub(crate) fn check_boundless_ask_session(
        &self,
        rail: BoundlessRailKind,
        model: &str,
        transport: &str,
        payer: Option<&str>,
    ) -> Result<(Option<Uuid>, u64), String> {
        let (policy, _) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let per_call = effective_boundless_per_call_cap_micro_usd(&policy);
        let g = self.lock_inner();
        Self::resolve_boundless_rail_session(
            &g,
            (&spend_fp, per_call),
            rail,
            model,
            transport,
            payer,
            false,
        )
    }

    /// Atomically checks and deducts an upfront micro-USD amount against an active 1-hour
    /// `BoundlessTaskSession` right before signing/dispatching.
    pub(crate) fn consume_boundless_session_budget(
        &self,
        session_id: Option<Uuid>,
        amount_micro_usd: u64,
    ) -> Result<(), String> {
        let Some(sid) = session_id else {
            return Ok(());
        };
        let (policy, _) = self.live_spend_policy_and_snapshot();
        let spend_fp = spend_policy_fingerprint(&policy);
        let now = Instant::now();
        let mut g = self.lock_inner();
        let (policy_epoch, service_gen, apps_paused) = (
            g.meta.policy_epoch,
            g.meta.service_generation,
            g.meta.apps_paused,
        );
        let Some(session) = g
            .boundless
            .active_session
            .as_mut()
            .filter(|s| s.session_id == sid)
        else {
            return Err("The 1-hour Boundless session ended before signing.".into());
        };
        if !session.is_live(now, policy_epoch, service_gen, &spend_fp, apps_paused) {
            g.boundless.active_session = None;
            broadcast_workspace_update(&mut g, None);
            return Err("The 1-hour Boundless session expired or policy changed.".into());
        }
        if amount_micro_usd > session.per_call_cap_micro_usd {
            return Err(format!(
                "Quote ({}) exceeds the per-request cap ({}).",
                format_micro_usd(amount_micro_usd),
                format_micro_usd(session.per_call_cap_micro_usd)
            ));
        }
        if let Some(rem) = session.remaining_micro_usd()
            && amount_micro_usd > rem
        {
            return Err(format!(
                "Quote ({}) exceeds remaining 1-hour session budget ({}).",
                format_micro_usd(amount_micro_usd),
                format_micro_usd(rem)
            ));
        }
        session.used_micro_usd = session.used_micro_usd.saturating_add(amount_micro_usd);
        if session.rail == BoundlessRailKind::BaseX402
            && session
                .remaining_micro_usd()
                .is_some_and(|rem| rem < BOUNDLESS_MIN_QUOTE_MICRO_USD)
        {
            g.boundless.active_session = None;
        }
        broadcast_workspace_update(&mut g, None);
        Ok(())
    }

    pub(crate) fn revoke_boundless_agent_pass(&self, pass_id: Uuid) {
        let mut g = self.lock_inner();
        if g.boundless.active_passes.remove(&pass_id).is_some() {
            broadcast_workspace_update(&mut g, None);
        }
    }

    pub(crate) fn record_boundless_receipt(&self, entry: BoundlessReceiptEntry) {
        let mut g = self.lock_inner();
        g.boundless.push_receipt(entry);
        broadcast_workspace_update(&mut g, None);
    }

    /// Strictly side-effect-free projection of the extensible Cloud Agent Routing switch,
    /// active provider, Tor/Cloud Direct posture, spending allowances, and explicit app
    /// posture/compatibility disclosures read directly from Door's gateway.
    pub fn cloud_routing_snapshot(&self) -> CloudAgentRoutingSnapshot {
        let door = self.door_gateway_snapshot();
        let boundless = self.boundless_snapshot();
        let (app_states, _apps_err) = self.connected_app_rules();
        let (
            state_enabled,
            selected_route,
            profile,
            offline,
            locked,
            apps_paused,
            readonly_host_dir,
        ) = {
            let g = self.lock_inner();
            let profile = wire_to_profile(&g.meta.security_profile);
            (
                g.boundless.cloud_routing.enabled,
                g.boundless.cloud_routing.selected_route,
                profile,
                g.meta.offline_session_enforced,
                g.meta.locked,
                g.meta.apps_paused,
                g.readonly_host_dir.clone(),
            )
        };
        let cfg = load_readonly_config(&self.data_dir(), readonly_host_dir.as_deref());
        let selected_route = if selected_route == DoorRoute::Local {
            if cfg.default_route != DoorRoute::Local {
                cfg.default_route
            } else {
                DoorRoute::Tempo
            }
        } else {
            selected_route
        };
        let effective_profile = if offline {
            cloak_core::security_profile::SecurityProfile::LocalOnly
        } else {
            profile
        };
        let paranoid = door.paranoid.enabled;
        let route_allowed = effective_profile.route_refusal(selected_route).is_none();
        let mut routed_agent_count = 0usize;
        let mut daily_caps = std::collections::BTreeSet::new();
        let mut skipped_local_only_apps = Vec::new();
        let mut skipped_paused_apps = Vec::new();
        let mut incompatible_apps = Vec::new();
        for app in &app_states {
            let Some(policy) = app.effective.as_ref() else {
                continue;
            };
            if policy.is_paused {
                skipped_paused_apps.push(app.saved.name.clone());
                continue;
            }
            if policy.local_only {
                skipped_local_only_apps.push(app.saved.name.clone());
                continue;
            }
            if uses_cloud_route(policy, cfg.default_route) {
                routed_agent_count += 1;
                daily_caps.insert(policy.daily_limit_micro_usd);
            }
            let compat = cloud_route_compatibility_for_app(&app.saved.name, selected_route);
            if !compat.compatible {
                incompatible_apps.push(IncompatibleCloudApp {
                    app_name: app.saved.name.clone(),
                    requested_route: selected_route,
                    reason: compat.reason.unwrap_or_default(),
                    suggested_alternatives: compat.suggested_alternatives,
                });
            }
        }
        let enabled = !locked
            && !offline
            && !apps_paused
            && route_allowed
            && (state_enabled
                || (cfg.default_route != DoorRoute::Local && door.running)
                || routed_agent_count > 0);
        let blocked = locked
            || offline
            || (paranoid && effective_profile.route_refusal(selected_route).is_some());
        let token_tor = if selected_route == DoorRoute::Zkapi {
            true
        } else if cloud_route_uses_tor_toggle(selected_route) {
            boundless.token_tor
        } else {
            false
        };
        let can_toggle_tor =
            !locked && !offline && !paranoid && cloud_route_uses_tor_toggle(selected_route);
        let active_session_label = boundless.active_session.as_ref().map(|s| {
            let rem = s
                .remaining_micro_usd
                .map_or_else(|| "Standard".into(), format_micro_usd);
            let mins = s.remaining_secs.div_ceil(60);
            format!("{} · {rem} left ({mins}m)", s.rail.short_label())
        });
        let allowance_label = if let Some(ref sess) = active_session_label {
            sess.clone()
        } else if daily_caps.len() > 1 {
            "Daily caps vary by app".into()
        } else if let Some(Some(cap)) = daily_caps.first() {
            format!("{}/day per app", format_micro_usd(*cap))
        } else if boundless.spend_guard_enabled {
            format!(
                "Up to {}/req",
                format_micro_usd(boundless.per_call_cap_micro_usd)
            )
        } else {
            "Standard limits".into()
        };
        let ranked_routes = if locked || offline {
            Vec::new()
        } else {
            self.cloud_backup_plan()
                .1
                .tiers
                .into_iter()
                .flatten()
                .map(|item| item.route)
                .filter(|&route| effective_profile.route_refusal(route).is_none())
                .take(3)
                .collect()
        };
        CloudAgentRoutingSnapshot {
            enabled,
            ranked_routes,
            selected_route,
            route_label: cloud_route_short_label(selected_route).into(),
            next_route_label: cloud_route_short_label(cloud_route_next_in_cycle(selected_route))
                .into(),
            token_tor,
            tor_available: boundless.tor_available,
            can_toggle_tor,
            security_profile: effective_profile,
            offline,
            paranoid,
            blocked,
            routed_agent_count,
            active_session_label,
            allowance_label,
            per_call_cap_micro_usd: boundless.per_call_cap_micro_usd,
            skipped_local_only_apps,
            skipped_paused_apps,
            incompatible_apps,
        }
    }

    /// Toggles Cloud Agent Routing ON or OFF for ANY cloud `DoorRoute` through Door's
    /// single revision-aware Connected Apps gateway.
    /// Explicit per-app `local_only` and `is_paused` rules are never silently overridden,
    /// and incompatible apps are preserved and reported rather than silently substituted.
    pub fn cloud_routing_set_enabled(
        &self,
        enable: bool,
        route: Option<DoorRoute>,
    ) -> Result<CloudAgentRoutingSnapshot, ServiceError> {
        let (locked, offline, profile) = {
            let g = self.lock_inner();
            (
                g.meta.locked,
                g.meta.offline_session_enforced,
                wire_to_profile(&g.meta.security_profile),
            )
        };
        if locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before changing cloud agent routing.".into(),
            ));
        }
        let door_snap = self.door_gateway_snapshot();
        if enable {
            if offline {
                return Err(ServiceError::ExecutionBlocked(
                    "End Offline Session before enabling cloud routing.".into(),
                ));
            }
            let target = {
                let g = self.lock_inner();
                route
                    .filter(|&r| r != DoorRoute::Local)
                    .unwrap_or(g.boundless.cloud_routing.selected_route)
            };
            let target = if target == DoorRoute::Local {
                DoorRoute::Tempo
            } else {
                target
            };
            if door_snap.paranoid.enabled
                && cloak_core::security_profile::SecurityProfile::AnonCloud
                    .route_refusal(target)
                    .is_some()
            {
                return Err(ServiceError::ExecutionBlocked(format!(
                    "{} requires turning off Paranoid Mode (or switch to Anon Inference / NEAR AI).",
                    cloud_route_short_label(target)
                )));
            }
            if !door_snap.paranoid.enabled && profile.route_refusal(target).is_some() {
                self.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
                    cloak_core::security_profile::SecurityProfile::PrivateCloud,
                ))?;
            }
            let ro_dir = self.lock_inner().readonly_host_dir.clone();
            let current_cfg = load_readonly_config(&self.data_dir(), ro_dir.as_deref());
            let suspended_ids = self
                .lock_inner()
                .boundless
                .cloud_routing
                .suspended_app_ids
                .clone();
            self.handle_lifecycle_event(LifecycleEvent::DoorPaused(false))?;
            self.update_connected_apps_cloud_posture(true, target, &suspended_ids)?;
            self.door_gateway_set_default_route(target);
            {
                let mut g = self.lock_inner();
                if current_cfg.default_route == DoorRoute::Local {
                    g.boundless.cloud_routing.saved_non_cloud_route = DoorRoute::Local;
                }
                g.boundless.cloud_routing.selected_route = target;
                g.boundless.cloud_routing.enabled = true;
                g.boundless.cloud_routing.suspended_app_ids.clear();
                broadcast_workspace_update(&mut g, None);
            }
            Ok(self.cloud_routing_snapshot())
        } else {
            let restore_route = {
                let mut g = self.lock_inner();
                g.boundless.invalidate_all();
                g.boundless.cloud_routing.enabled = false;
                g.boundless.cloud_routing.saved_non_cloud_route
            };
            self.door_gateway_set_default_route(restore_route);
            let suspended = self.update_connected_apps_cloud_posture(false, restore_route, &[])?;
            {
                let mut g = self.lock_inner();
                for id in suspended {
                    if !g.boundless.cloud_routing.suspended_app_ids.contains(&id) {
                        g.boundless.cloud_routing.suspended_app_ids.push(id);
                    }
                }
                broadcast_workspace_update(&mut g, None);
            }
            Ok(self.cloud_routing_snapshot())
        }
    }

    /// Selects ANY cloud provider (`DoorRoute`) for Cloud Agent Routing; updates active Door
    /// default route and compatible non-paused, non-local-only connected apps through Door's
    /// revision-aware gateway.
    pub fn cloud_routing_select_route(
        &self,
        route: DoorRoute,
    ) -> Result<CloudAgentRoutingSnapshot, ServiceError> {
        if route == DoorRoute::Local {
            return self.cloud_routing_set_enabled(false, None);
        }
        let (was_enabled, offline) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::ExecutionBlocked(
                    "Unlock Cloak before switching cloud providers.".into(),
                ));
            }
            (
                g.boundless.cloud_routing.enabled,
                g.meta.offline_session_enforced,
            )
        };
        if was_enabled {
            if offline {
                return Err(ServiceError::ExecutionBlocked(
                    "End Offline Session before switching cloud providers.".into(),
                ));
            }
            let door_snap = self.door_gateway_snapshot();
            if door_snap.paranoid.enabled
                && cloak_core::security_profile::SecurityProfile::AnonCloud
                    .route_refusal(route)
                    .is_some()
            {
                return Err(ServiceError::ExecutionBlocked(format!(
                    "{} requires turning off Paranoid Mode (or switch to Anon Inference / NEAR AI).",
                    cloud_route_short_label(route)
                )));
            }
            self.update_connected_apps_cloud_posture(true, route, &[])?;
            self.door_gateway_set_default_route(route);
        }
        {
            let mut g = self.lock_inner();
            g.boundless.cloud_routing.selected_route = route;
            if !matches!(
                route,
                DoorRoute::Tempo | DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey
            ) {
                g.boundless.invalidate_all();
            }
            broadcast_workspace_update(&mut g, None);
        }
        Ok(self.cloud_routing_snapshot())
    }

    pub fn cloud_routing_cycle_route(&self) -> Result<CloudAgentRoutingSnapshot, ServiceError> {
        let next = {
            let g = self.lock_inner();
            cloud_route_next_in_cycle(g.boundless.cloud_routing.selected_route)
        };
        self.cloud_routing_select_route(next)
    }

    pub fn cloud_routing_set_tor(
        &self,
        use_tor: bool,
    ) -> Result<CloudAgentRoutingSnapshot, ServiceError> {
        let snap = self.cloud_routing_snapshot();
        if !snap.can_toggle_tor {
            return Err(ServiceError::ExecutionBlocked(
                "Transport mode cannot be toggled for this provider or posture.".into(),
            ));
        }
        let gw = self.door_gateway_set_token_tor(use_tor);
        if let Some(err) = gw.last_error.or(gw.policy_error) {
            return Err(ServiceError::ExecutionBlocked(err));
        }
        Ok(self.cloud_routing_snapshot())
    }

    /// Validate the entire change before writing the first app. Door still owns
    /// individual revisions and reports any disk failure after a partial change.
    pub fn cloud_routing_apply_allowance(
        &self,
        generation: u64,
        daily_limit_micro_usd: Option<u64>,
    ) -> Result<BulkAllowanceOutcome, ServiceError> {
        let _dispatch = self.dispatch_invalidation_gate.lock().expect("gate");
        let rt = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::ExecutionBlocked(
                    "Unlock Cloak before updating spending caps.".into(),
                ));
            }
            if g.meta.service_generation != generation {
                return Err(ServiceError::ExecutionBlocked(
                    "Session changed. Reopen Connected Apps before updating spending caps.".into(),
                ));
            }
            g.door_gateway.get().ok_or_else(|| {
                ServiceError::ExecutionBlocked("App rules are unavailable.".into())
            })?
        };
        if rt.is_readonly_or_closed() {
            return Err(ServiceError::ExecutionBlocked(
                "App rules are read-only in this session.".into(),
            ));
        }
        let (apps, read_err) = rt.door_state.file_app_states();
        if let Some(err) = read_err {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Could not read Connected Apps: {err}"
            )));
        }
        let default = rt.door_state.config().default_route;
        let mut eligible = 0;
        let mut changes = Vec::new();
        for app in apps {
            let Some(mut policy) = app.effective else {
                continue;
            };
            if !uses_cloud_route(&policy, default) {
                continue;
            }
            eligible += 1;
            if policy.daily_limit_micro_usd == daily_limit_micro_usd {
                continue;
            }
            ConnectedAppSpendLimits {
                daily_limit_micro_usd,
                monthly_limit_micro_usd: policy.monthly_limit_micro_usd,
                per_request_limit_micro_usd: policy.per_request_limit_micro_usd,
            }
            .validate()
            .map_err(|reason| {
                ServiceError::ExecutionBlocked(format!(
                    "{}: {reason} No caps changed.",
                    app.saved.name
                ))
            })?;
            policy.daily_limit_micro_usd = daily_limit_micro_usd;
            changes.push((app.saved, app.revision, policy));
        }
        let total = changes.len();
        let mut written = 0usize;
        for (saved, revision, policy) in changes {
            if let Err(e) = rt
                .door_state
                .edit_file_app(saved.id, revision, Some(policy))
            {
                let mut g = self.lock_inner();
                g.broadcast_current(ServiceEventKind::ConnectedAppsChanged);
                broadcast_workspace_update(&mut g, None);
                return Err(ServiceError::ExecutionBlocked(format!(
                    "Saved {written} of {total} changes. Check {} in Per-App Spend Caps: {e}",
                    saved.name
                )));
            }
            written += 1;
        }
        if written != 0 {
            let mut g = self.lock_inner();
            g.broadcast_current(ServiceEventKind::ConnectedAppsChanged);
            broadcast_workspace_update(&mut g, None);
        }
        Ok(BulkAllowanceOutcome {
            eligible,
            updated: written,
        })
    }

    fn update_connected_apps_cloud_posture(
        &self,
        enable: bool,
        target_route: DoorRoute,
        restore_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, ServiceError> {
        let _dispatch = self.dispatch_invalidation_gate.lock().expect("gate");
        let rt = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::ExecutionBlocked(
                    "Unlock Cloak before updating connected apps.".into(),
                ));
            }
            g.door_gateway.get().ok_or_else(|| {
                ServiceError::ExecutionBlocked("App rules are unavailable.".into())
            })?
        };
        if rt.is_readonly_or_closed() {
            return Ok(Vec::new());
        }
        let (apps, read_err) = rt.door_state.file_app_states();
        if let Some(err) = read_err {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Could not read Connected Apps: {err}"
            )));
        }
        let mut touched = Vec::new();
        let mut attempted_edit = false;
        for app in apps {
            let Some(mut policy) = app.effective else {
                continue;
            };
            // Always preserve explicit per-app Pause and Local Only posture.
            if policy.is_paused || policy.local_only {
                continue;
            }
            if enable {
                let is_cloud = policy.route.is_some_and(|r| r != DoorRoute::Local);
                let was_suspended = restore_ids.contains(&app.saved.id);
                if !(is_cloud || was_suspended) {
                    continue;
                }
                if !cloud_route_compatibility_for_app(&app.saved.name, target_route).compatible {
                    continue;
                }
                if policy.route != Some(target_route) {
                    policy.route = Some(target_route);
                    attempted_edit = true;
                    rt.door_state
                        .edit_file_app(app.saved.id, app.revision, Some(policy))
                        .map_err(|e| {
                            self.lock_inner()
                                .broadcast_current(ServiceEventKind::ConnectedAppsChanged);
                            ServiceError::ExecutionBlocked(format!(
                                "Could not update {}: {e}",
                                app.saved.name
                            ))
                        })?;
                }
                touched.push(app.saved.id);
            } else if policy.route.is_some_and(|r| r != DoorRoute::Local) {
                policy.route = Some(DoorRoute::Local);
                attempted_edit = true;
                rt.door_state
                    .edit_file_app(app.saved.id, app.revision, Some(policy))
                    .map_err(|e| {
                        self.lock_inner()
                            .broadcast_current(ServiceEventKind::ConnectedAppsChanged);
                        ServiceError::ExecutionBlocked(format!(
                            "Could not update {}: {e}",
                            app.saved.name
                        ))
                    })?;
                touched.push(app.saved.id);
            }
        }
        if attempted_edit {
            self.lock_inner()
                .broadcast_current(ServiceEventKind::ConnectedAppsChanged);
        }
        Ok(touched)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BulkAllowanceOutcome {
    pub eligible: usize,
    pub updated: usize,
}

fn uses_cloud_route(policy: &cloak_core::ConnectedAppPolicy, default: DoorRoute) -> bool {
    !policy.is_paused && !policy.local_only && policy.route.unwrap_or(default) != DoorRoute::Local
}

pub(crate) fn invalidate_boundless_in(g: &mut ServiceInner) {
    g.boundless.invalidate_all();
}
