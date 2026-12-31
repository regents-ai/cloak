//! Smart Private Cloud provider ordering, normalized routing outcomes, and cooldowns.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use cloak_core::{CloakConfig, ConnectedAppPolicy, DoorRoute, SecurityProfile, SmartPrivatePreset};
use serde::{Deserialize, Serialize};
use crate::decisions::{DecisionEngine, SmartRouteDecision};

const EXTENDED_ROUTES: [DoorRoute; 16] = [
    DoorRoute::Surplus, DoorRoute::PrimeInference, DoorRoute::OpenRouter, DoorRoute::Engy,
    DoorRoute::Fireworks, DoorRoute::Fluence, DoorRoute::Lutheos, DoorRoute::Morph,
    DoorRoute::OffRouter, DoorRoute::DeepInfra, DoorRoute::AkashMl, DoorRoute::Dolphin,
    DoorRoute::Malibu, DoorRoute::Gray, DoorRoute::Chutes, DoorRoute::Phala,
];

const fn core_preset_order(preset: SmartPrivatePreset) -> [DoorRoute; 4] {
    preset.backup_routes()
}

fn preferred_order(preset: SmartPrivatePreset) -> impl Iterator<Item = DoorRoute> {
    core_preset_order(preset).into_iter().chain(EXTENDED_ROUTES)
}

const fn no_auto_failover(route: DoorRoute) -> bool {
    matches!(
        route,
        DoorRoute::Pearl | DoorRoute::Antseed | DoorRoute::Blackthorn | DoorRoute::OrbioIncognito
            | DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey
    )
}

/// Shared normalized routing outcome taxonomy used consistently across Rust and Swift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RoutingOutcomeKind {
    TemporarilyBusy, Unavailable, FundingRequired, UnsupportedCapabilityOrContext,
    AuthOrAuthorizationFailure, UserCancelled, AcceptedOutcomeUncertain,
}

/// Distinct cancellation lifecycle stages so execution reservations track real worker state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CancellationStage { StreamStopped, WorkerCancelRequested, WorkerConfirmedStopped }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedRoutingOutcome {
    pub kind: RoutingOutcomeKind,
    pub cooldown_secs: u64,
    pub model_scoped_cooldown: bool,
    pub allows_fallback: bool,
    pub penalizes_provider_health: bool,
    pub requires_reconciliation: bool,
    pub vendor_detail: Option<String>,
}

const DEFAULT_BUSY_SECS: u64 = 60;
const OUTAGE_SECS: u64 = 120;
const NO_FUNDS_SECS: u64 = 300;

fn has_code_token(low: &str, token: &str) -> bool {
    low.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| part == token)
}

/// Classifies a provider error code into a shared normalized routing outcome.
/// `accepted_paid_work` must be set ONLY when the upstream/settlement layer actually accepted
/// paid work and its completion became uncertain — never inferred from a pre-accept timeout.
pub fn classify_routing_outcome(
    route: DoorRoute, code: &str, retry_after_secs: Option<u64>, accepted_paid_work: bool,
) -> NormalizedRoutingOutcome {
    let trimmed = code.trim();
    let low = trimmed.to_ascii_lowercase();
    let vendor_detail = (!trimmed.is_empty()).then(|| trimmed.chars().take(120).collect());
    let has = |keys: &[&str]| keys.iter().any(|k| low.contains(k));
    let tok = |codes: &[&str]| codes.iter().any(|c| has_code_token(&low, c));
    let can_fallback = !no_auto_failover(route);
    let mk = |kind, cooldown_secs, model_scoped_cooldown, allows_fallback, penalizes_provider_health, requires_reconciliation| {
        NormalizedRoutingOutcome {
            kind, cooldown_secs, model_scoped_cooldown, allows_fallback, penalizes_provider_health,
            requires_reconciliation, vendor_detail: vendor_detail.clone(),
        }
    };
    // Transport / reachability / Tor / pre-dispatch failures MUST enter cooldown instead of 0s AcceptedOutcomeUncertain.
    let pre_dispatch_transport = has(&[
        "tor_down", "tor_exit_blocked", "unreachable", "unavailable", "sender_unreachable",
        "sender_sidecar_unavailable", "provider_unreachable", "provider_unavailable",
        "near_unreachable", "surplus_unreachable", "zkapi_unreachable", "pearl_tor_required",
    ]);
    if !pre_dispatch_transport
        && (accepted_paid_work || has(&["accepted_outcome_uncertain", "payment_outcome_uncertain", "settlement_ambiguous"]))
    {
        return mk(RoutingOutcomeKind::AcceptedOutcomeUncertain, 0, false, false, false, true);
    }
    if has(&["user_cancelled", "user_canceled", "request_cancelled", "client_disconnected", "aborted", "cancelled", "canceled"]) {
        return mk(RoutingOutcomeKind::UserCancelled, 0, false, false, false, false);
    }
    if has(&[
        "unauthorized", "invalid_api_key", "forbidden", "permission_denied", "permission_budget_exhausted",
        "security_profile_blocked", "browser_origin_denied", "auth_failed", "private_cloud_off", "app_paused",
        "app_changed", "tool_reply_blocked", "tool_results_local",
        "connected_apps_paused", "secret_blocked", "pearl_unauthorized", "pearl_not_configured", "pearl_profile_blocked",
        "fireworks_unauthorized", "fireworks_forbidden", "fireworks_account_precondition",
    ]) || tok(&["401", "403"]) {
        return mk(RoutingOutcomeKind::AuthOrAuthorizationFailure, 0, false, false, false, false);
    }
    if has(&[
        "insufficient_funds", "funding_required", "no_funds", "no_deposit", "no_wallet",
        "surplus_wallet_required", "surplus_cap_exceeded", "payment_required", "balance_depleted",
        "credit_exhausted", "pearl_credit_exhausted", "pearl_spend_cap_exceeded",
        "fireworks_insufficient_credits", "lutheos_insufficient_credit",
        "morph_insufficient_credits",
    ]) || tok(&["402"]) {
        // Pearl, Antseed, and Blackthorn must NEVER auto-failover to another provider.
        return mk(RoutingOutcomeKind::FundingRequired, NO_FUNDS_SECS, false, can_fallback, false, false);
    }
    if has(&[
        "context_length_exceeded", "context_overflow", "unsupported_capability", "unsupported_operation",
        "unsupported_media_type", "model_not_found", "invalid_request_error", "request_too_large",
        "vision_unsupported", "tools_unsupported", "structured_output_unsupported", "pearl_model_not_found",
        "pearl_bad_request", "pearl_residency_mismatch", "fireworks_store_blocked",
        "fireworks_third_party_model_blocked", "fireworks_residency_mismatch", "fireworks_model_unavailable",
    ]) || tok(&["400", "404", "413", "422"]) {
        return mk(RoutingOutcomeKind::UnsupportedCapabilityOrContext, 0, false, false, false, false);
    }
    if has(&["rate_limit", "too_many", "temporarily_busy", "capacity_exhausted", "overloaded", "shedding", "pearl_rate_limited"])
        || tok(&["429", "529"])
    {
        let wait = retry_after_secs.map_or(DEFAULT_BUSY_SECS, |s| s.clamp(5, 180));
        return mk(RoutingOutcomeKind::TemporarilyBusy, wait, true, can_fallback, false, false);
    }
    if has(&[
        "attestation_failed", "phala_receipt_failed", "zdr_unavailable", "privacy_level_unavailable",
        "chutes_e2ee_not_configured", "chutes_attestation_failed", "signature_invalid", "signature_unavailable",
    ]) {
        let uncertain = accepted_paid_work || low.contains("phala_receipt_failed");
        let kind = if uncertain { RoutingOutcomeKind::AcceptedOutcomeUncertain }
            else { RoutingOutcomeKind::UnsupportedCapabilityOrContext };
        return mk(kind, 0, false, false, false, uncertain);
    }
    if has(&[
        "unavailable", "timed_out", "timeout", "tor_down", "tor_exit_blocked", "unreachable", "failed",
        "provider_upstream_error", "sender_failed", "deposit_persist_failed", "invalid_upstream_response",
        "model_budget_unavailable", "pay_frame_too_large", "pay_stream_closed", "pay_frame_error",
        "pay_invalid_held", "pay_invalid_answer", "pay_unknown_frame", "pearl_upstream_error", "pearl_tor_required",
    ]) || tok(&["502", "503", "504"]) {
        return mk(RoutingOutcomeKind::Unavailable, OUTAGE_SECS, false, can_fallback, true, false);
    }
    // Conservative unknown vendor outcome: allow fallback only when caller permits
    // (never Pearl, Antseed, or Blackthorn), do not fabricate a 120s outage.
    mk(RoutingOutcomeKind::Unavailable, 0, false, can_fallback, false, false)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCooldownSnapshot {
    pub model_id: String,
    pub remaining_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCooldownSnapshot {
    pub route: DoorRoute,
    pub provider_outcome: Option<RoutingOutcomeKind>,
    pub provider_remaining_secs: u64,
    pub busy_models: Vec<ModelCooldownSnapshot>,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderHealth {
    resting_until: HashMap<DoorRoute, (Instant, RoutingOutcomeKind)>,
    model_busy_until: HashMap<(DoorRoute, String), Instant>,
}

impl ProviderHealth {
    pub fn record(&mut self, route: DoorRoute, failure: Option<&str>, now: Instant) {
        self.record_for_model(route, None, failure, false, now);
    }
    pub fn record_for_model(
        &mut self, route: DoorRoute, model_id: Option<&str>, failure: Option<&str>, accepted_paid_work: bool, now: Instant,
    ) {
        if !route.is_cloud() { return; }
        match failure {
            None => self.record_success(route, model_id),
            Some(code) => {
                let outcome = classify_routing_outcome(route, code, None, accepted_paid_work);
                self.record_outcome(route, model_id, &outcome, now);
            }
        }
    }
    pub fn record_success(&mut self, route: DoorRoute, model_id: Option<&str>) {
        self.resting_until.remove(&route);
        if let Some(m) = model_id { self.model_busy_until.remove(&(route, m.to_string())); }
    }
    pub fn record_outcome(
        &mut self, route: DoorRoute, model_id: Option<&str>, outcome: &NormalizedRoutingOutcome, now: Instant,
    ) {
        self.prune_expired(now);
        if !route.is_cloud() || outcome.cooldown_secs == 0 { return; }
        let until = now + Duration::from_secs(outcome.cooldown_secs);
        if outcome.model_scoped_cooldown && let Some(m) = model_id.filter(|s| !s.trim().is_empty()) {
            let key = (route, m.to_string());
            if self.model_busy_until.get(&key).is_none_or(|&prev| until > prev) {
                self.model_busy_until.insert(key, until);
            }
            return;
        }
        if self.resting_until.get(&route).is_none_or(|&(prev_until, _)| until > prev_until) {
            self.resting_until.insert(route, (until, outcome.kind));
        }
    }
    pub fn prune_expired(&mut self, now: Instant) {
        self.resting_until.retain(|_, (u, _)| *u > now);
        self.model_busy_until.retain(|_, u| *u > now);
    }
    pub fn active_outcome(&self, route: DoorRoute, now: Instant) -> Option<RoutingOutcomeKind> {
        self.resting_until.get(&route).filter(|(u, _)| *u > now).map(|(_, k)| *k)
    }
    pub fn is_model_busy(&self, route: DoorRoute, model_id: &str, now: Instant) -> bool {
        self.model_busy_until.get(&(route, model_id.to_string())).is_some_and(|&u| u > now)
    }
    /// Passive, side-effect-free snapshot of all active provider-level and model-level cooldowns.
    pub fn cooldown_snapshots(&self, now: Instant) -> Vec<ProviderCooldownSnapshot> {
        let mut by_route: BTreeMap<&'static str, ProviderCooldownSnapshot> = BTreeMap::new();
        for (&route, &(until, kind)) in &self.resting_until {
            if until > now {
                let remaining_secs = until.saturating_duration_since(now).as_secs().max(1);
                by_route.insert(
                    route.as_str(),
                    ProviderCooldownSnapshot {
                        route,
                        provider_outcome: Some(kind),
                        provider_remaining_secs: remaining_secs,
                        busy_models: Vec::new(),
                    },
                );
            }
        }
        for ((route, model_id), &until) in &self.model_busy_until {
            if until > now {
                let remaining_secs = until.saturating_duration_since(now).as_secs().max(1);
                let entry = by_route
                    .entry(route.as_str())
                    .or_insert_with(|| ProviderCooldownSnapshot {
                        route: *route,
                        provider_outcome: None,
                        provider_remaining_secs: 0,
                        busy_models: Vec::new(),
                    });
                entry.busy_models.push(ModelCooldownSnapshot {
                    model_id: model_id.clone(),
                    remaining_secs,
                });
            }
        }
        let mut out: Vec<ProviderCooldownSnapshot> = by_route.into_values().collect();
        for item in &mut out {
            item.busy_models.sort_by(|a, b| a.model_id.cmp(&b.model_id));
        }
        out
    }
    pub fn plan_for_model(
        &self, preset: SmartPrivatePreset, profile: SecurityProfile, model_id: Option<&str>,
        ready: impl Fn(DoorRoute) -> bool, now: Instant,
    ) -> Vec<DoorRoute> {
        let (healthy, resting): (Vec<_>, Vec<_>) = preferred_order(preset)
            .filter(|&r| profile.allows_route(r) && ready(r))
            .partition(|&r| {
                self.resting_until.get(&r).is_none_or(|&(u, _)| u <= now)
                    && model_id.is_none_or(|m| !self.is_model_busy(r, m, now))
            });
        healthy.into_iter().chain(resting).collect()
    }
    pub fn plan(
        &self, preset: SmartPrivatePreset, profile: SecurityProfile, ready: impl Fn(DoorRoute) -> bool, now: Instant,
    ) -> Vec<DoorRoute> {
        self.plan_for_model(preset, profile, None, ready, now)
    }
    pub fn failover(&self, primary: DoorRoute, preset: SmartPrivatePreset, profile: SecurityProfile, now: Instant) -> Vec<DoorRoute> {
        if !primary.is_cloud() || no_auto_failover(primary) {
            return Vec::new();
        }
        let core = core_preset_order(preset);
        let mut routes = self.plan(preset, profile, |r| core.contains(&r), now);
        routes.retain(|&r| r != primary);
        routes
    }

    /// The app's own alternatives precede optional backups. Selection happens before
    /// dispatch, never by resending a request after payment or output has begun.
    pub(crate) fn connected_app_candidates(
        &self, cfg: &CloakConfig, policy: &ConnectedAppPolicy, model_pinned: bool,
        session: u64, now: Instant,
    ) -> (DoorRoute, Vec<DoorRoute>) {
        if policy.local_only {
            return (DoorRoute::Local, vec![DoorRoute::Local]);
        }
        let primary = policy.route.unwrap_or(cfg.default_route);
        let mut routes = vec![primary];
        if policy.route.is_some() || model_pinned || no_auto_failover(primary)
            || matches!(primary, DoorRoute::Phala | DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified | DoorRoute::Zkapi)
            || (primary == DoorRoute::Chutes && cfg.chutes_e2ee_enabled)
        {
            return (primary, routes);
        }
        for &alt in &policy.allowed_alternatives {
            if !matches!(alt, DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey) && !routes.contains(&alt) {
                routes.push(alt);
            }
        }
        let profile = cfg.effective_security_profile();
        if !cfg.smart_auto_failover || profile == SecurityProfile::LocalOnly || !primary.is_cloud() {
            return (primary, routes);
        }
        let eligible = self.failover(primary, cfg.smart_private_preset, profile, now);
        if profile == SecurityProfile::AnonCloud {
            for r in eligible {
                if !routes.contains(&r) {
                    routes.push(r);
                }
            }
            return (primary, routes);
        }
        let backups = cfg.cloud_backups();
        // Keep the priority of explicit alternatives. A cooling backup goes behind
        // every healthy tier and contributes no weight to the current selection.
        let mut cooling = Vec::new();
        for (tier, weighted) in backups.tiers.iter().zip(backups.weighted) {
            let mut ready = Vec::new();
            for item in tier {
                if !eligible.contains(&item.route) || routes.contains(&item.route) {
                    continue;
                }
                if self.resting_until.get(&item.route).is_some_and(|&(until, _)| until > now) {
                    cooling.push(item.route);
                } else {
                    ready.push(item);
                }
            }
            if weighted && ready.len() > 1 {
                let total: u64 = ready.iter().map(|b| u64::from(b.weight)).sum();
                let mut slot = session % total;
                for (i, item) in ready.iter().enumerate() {
                    if slot < u64::from(item.weight) {
                        ready.rotate_left(i);
                        break;
                    }
                    slot -= u64::from(item.weight);
                }
            }
            routes.extend(ready.into_iter().map(|item| item.route));
        }
        routes.extend(cooling);
        (primary, routes)
    }
}

/// Selects the ordered candidate route list for an `Auto` turn using the System One
/// Decision Engine when a prompt is supplied, falling back seamlessly to deterministic
/// preset ordering while strictly honoring `SecurityProfile`.
#[allow(clippy::too_many_arguments)]
pub async fn select_auto_routes(
    health: &ProviderHealth, decisions: &DecisionEngine, prompt: Option<&str>, preset: SmartPrivatePreset,
    profile: SecurityProfile, local_ready: bool, ready: impl Fn(DoorRoute) -> bool, now: Instant,
) -> (Vec<DoorRoute>, Option<SmartRouteDecision>) {
    let mut ordered = health.plan(preset, profile, &ready, now);
    if profile == SecurityProfile::LocalOnly {
        return (if local_ready { vec![DoorRoute::Local] } else { Vec::new() }, None);
    }
    if let Some(text) = prompt.filter(|s| !s.trim().is_empty()) {
        let decision = decisions.classify_smart_route(text, profile, preset, local_ready).await;
        if decision.bucket == "local_required_unavailable" { return (Vec::new(), Some(decision)); }
        let pick = decision.recommended_route;
        if !matches!(pick, DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey)
            && profile.allows_route(pick)
            && (pick == DoorRoute::Local && local_ready || pick != DoorRoute::Local && ready(pick))
        {
            ordered.retain(|&r| r != pick);
            ordered.insert(0, pick);
        }
        return (ordered, Some(decision));
    }
    (ordered, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failover_stays_inside_the_profile_and_tries_resting_providers_last() {
        let (mut health, now, private, coding) = (ProviderHealth::default(), Instant::now(), SecurityProfile::PrivateCloud, SmartPrivatePreset::Coding);
        assert_eq!(health.failover(DoorRoute::Venice, coding, private, now), [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Zkapi]);
        assert_eq!(health.failover(DoorRoute::Venice, coding, SecurityProfile::AnonCloud, now), [DoorRoute::Zkapi]);
        assert!(health.failover(DoorRoute::Local, coding, private, now).is_empty());
        assert!(health.failover(DoorRoute::Venice, coding, SecurityProfile::LocalOnly, now).is_empty());
        for preset in [SmartPrivatePreset::Fast, coding, SmartPrivatePreset::Reasoning] {
            assert_eq!(health.plan(preset, private, |_| true, now).last(), Some(&DoorRoute::Phala));
            assert!(!core_preset_order(preset).contains(&DoorRoute::Phala));
        }

        // Auth failure MUST NOT demote a healthy provider into a 120s outage.
        health.record(DoorRoute::Near, Some("near_unauthorized"), now);
        assert_eq!(health.active_outcome(DoorRoute::Near, now), None);
        assert_eq!(health.failover(DoorRoute::Venice, coding, private, now)[0], DoorRoute::Near);

        // Outage (120s) + FundingRequired (300s) demote appropriately and expire on distinct schedules.
        health.record(DoorRoute::Near, Some("near_unavailable"), now);
        health.record(DoorRoute::Tempo, Some("insufficient_funds"), now);
        assert_eq!(health.active_outcome(DoorRoute::Near, now), Some(RoutingOutcomeKind::Unavailable));
        assert_eq!(health.active_outcome(DoorRoute::Tempo, now), Some(RoutingOutcomeKind::FundingRequired));
        assert_eq!(health.failover(DoorRoute::Venice, coding, private, now), [DoorRoute::Zkapi, DoorRoute::Near, DoorRoute::Tempo]);
        assert_eq!(health.failover(DoorRoute::Venice, coding, private, now + Duration::from_secs(120)), [DoorRoute::Near, DoorRoute::Zkapi, DoorRoute::Tempo]);
        let funds_over = now + Duration::from_secs(300);
        health.record(DoorRoute::Tempo, Some("model_unavailable"), funds_over);
        health.record(DoorRoute::Zkapi, Some("zkapi_unreachable"), funds_over);
        assert_eq!(health.failover(DoorRoute::Venice, coding, private, funds_over), [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Zkapi]);
        health.record(DoorRoute::Near, Some("near_timed_out"), now);
        health.record(DoorRoute::Near, None, now);
        assert_eq!(health.failover(DoorRoute::Venice, coding, private, now)[0], DoorRoute::Near);
    }

    #[test]
    fn normalized_outcome_taxonomy_separates_busy_cancel_auth_funds_capability_and_uncertain() {
        let now = Instant::now();
        let mut health = ProviderHealth::default();

        // 1. UserCancelled: zero penalty, no fallback.
        let cancelled = classify_routing_outcome(DoorRoute::Near, "user_cancelled", None, false);
        assert_eq!(cancelled.kind, RoutingOutcomeKind::UserCancelled);
        assert!(!cancelled.penalizes_provider_health && !cancelled.allows_fallback && cancelled.cooldown_secs == 0);
        health.record_outcome(DoorRoute::Near, Some("deepseek-v3"), &cancelled, now);
        assert_eq!(health.active_outcome(DoorRoute::Near, now), None);

        // 2. TemporarilyBusy: model-scoped cooldown does NOT mark the entire provider down.
        let busy = classify_routing_outcome(DoorRoute::Venice, "rate_limit_429", Some(45), false);
        assert_eq!(busy.kind, RoutingOutcomeKind::TemporarilyBusy);
        assert_eq!(busy.cooldown_secs, 45);
        assert!(busy.model_scoped_cooldown && !busy.penalizes_provider_health);
        health.record_outcome(DoorRoute::Venice, Some("qwen3-235b"), &busy, now);
        assert!(health.is_model_busy(DoorRoute::Venice, "qwen3-235b", now));
        assert!(!health.is_model_busy(DoorRoute::Venice, "llama-3.3-70b", now));
        assert_eq!(health.active_outcome(DoorRoute::Venice, now), None);

        // 3. UnsupportedCapabilityOrContext: no outage penalty, no blind unchanged retry.
        let overflow = classify_routing_outcome(DoorRoute::Near, "context_length_exceeded", None, false);
        assert_eq!(overflow.kind, RoutingOutcomeKind::UnsupportedCapabilityOrContext);
        assert!(!overflow.allows_fallback && !overflow.penalizes_provider_health && overflow.cooldown_secs == 0);

        // 4. AuthOrAuthorizationFailure: no 120s outage on NEAR or Venice.
        let auth = classify_routing_outcome(DoorRoute::Venice, "venice_unauthorized", None, false);
        assert_eq!(auth.kind, RoutingOutcomeKind::AuthOrAuthorizationFailure);
        assert_eq!(auth.cooldown_secs, 0);

        // 5. FundingRequired: distinct from outage, 300s cooldown.
        let funds = classify_routing_outcome(DoorRoute::Zkapi, "funding_required", None, false);
        assert_eq!(funds.kind, RoutingOutcomeKind::FundingRequired);
        assert_eq!(funds.cooldown_secs, 300);
        assert!(!funds.penalizes_provider_health);

        // 6. AcceptedOutcomeUncertain: ONLY when accepted_paid_work is true (never from generic pre-accept timeout!).
        let pre_accept_timeout = classify_routing_outcome(DoorRoute::Tempo, "timed_out", None, false);
        assert_eq!(pre_accept_timeout.kind, RoutingOutcomeKind::Unavailable);
        assert!(!pre_accept_timeout.requires_reconciliation);
        let post_accept_timeout = classify_routing_outcome(DoorRoute::Tempo, "timed_out", None, true);
        assert_eq!(post_accept_timeout.kind, RoutingOutcomeKind::AcceptedOutcomeUncertain);
        assert!(post_accept_timeout.requires_reconciliation && !post_accept_timeout.allows_fallback);

        // P0: Transport/Tor errors ALWAYS trigger cooldown even if accepted_paid_work was mistakenly set.
        let tor_err = classify_routing_outcome(DoorRoute::Tempo, "tor_down", None, true);
        assert_eq!((tor_err.kind, tor_err.cooldown_secs), (RoutingOutcomeKind::Unavailable, OUTAGE_SECS));

        // P0: Longer FundingRequired (300s) MUST NOT be overwritten by shorter Unavailable (120s).
        health.record(DoorRoute::OpenRouter, Some("insufficient_funds"), now);
        health.record(DoorRoute::OpenRouter, Some("provider_unavailable"), now + Duration::from_secs(10));
        assert_eq!(health.active_outcome(DoorRoute::OpenRouter, now + Duration::from_secs(200)), Some(RoutingOutcomeKind::FundingRequired));

        // P0: plan_for_model enforces model_busy_until and supports all cloud routes (e.g. OpenRouter/Surplus).
        let planned = health.plan_for_model(
            SmartPrivatePreset::Fast, SecurityProfile::PrivateCloud, Some("qwen3-235b"),
            |r| matches!(r, DoorRoute::Venice | DoorRoute::Surplus | DoorRoute::OpenRouter),
            now,
        );
        // Surplus is healthy; Venice (model busy) and OpenRouter (funding cooldown) are moved behind Surplus.
        assert_eq!(planned[0], DoorRoute::Surplus);
        // Security/attestation/E2EE/ZDR/Phala-receipt refusals must never allow silent fallback.
        for code in ["attestation_failed", "zdr_unavailable", "chutes_e2ee_not_configured", "signature_invalid"] {
            let o = classify_routing_outcome(DoorRoute::Near, code, None, false);
            assert!(!o.allows_fallback && !o.requires_reconciliation, "{code}");
        }
        let phala_rcpt = classify_routing_outcome(DoorRoute::Phala, "phala_receipt_failed", None, false);
        assert!(!phala_rcpt.allows_fallback && phala_rcpt.requires_reconciliation && phala_rcpt.kind == RoutingOutcomeKind::AcceptedOutcomeUncertain);
    }
}
