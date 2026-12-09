//! Smart Private Cloud provider ordering and outage/funding cooldowns (`SmartRouterHealthTracker`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cloak_core::{DoorRoute, SecurityProfile, SmartPrivatePreset};

use crate::decisions::{DecisionEngine, SmartRouteDecision};

const fn preferred_order(preset: SmartPrivatePreset) -> [DoorRoute; 4] {
    match preset {
        SmartPrivatePreset::Fast => [DoorRoute::Near, DoorRoute::Venice, DoorRoute::Tempo, DoorRoute::Zkapi],
        SmartPrivatePreset::Coding => [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Venice, DoorRoute::Zkapi],
        SmartPrivatePreset::Reasoning => [DoorRoute::Zkapi, DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Venice],
    }
}

fn rest_after(route: DoorRoute, code: &str) -> Option<Duration> {
    const NO_FUNDS: Duration = Duration::from_secs(300);
    const OUTAGE: Duration = Duration::from_secs(120);
    match (route, code) {
        (DoorRoute::Near | DoorRoute::Venice, _) => Some(OUTAGE),
        (DoorRoute::Surplus, "insufficient_funds" | "surplus_wallet_required" | "surplus_cap_exceeded")
        | (DoorRoute::Tempo | DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes, "insufficient_funds")
        | (DoorRoute::Zkapi, "funding_required") => Some(NO_FUNDS),
        (DoorRoute::Surplus, "surplus_unreachable" | "surplus_failed" | "tor_down")
        | (DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes,
            "provider_unreachable" | "provider_upstream_error" | "provider_unavailable" | "tor_down" | "tor_exit_blocked" | "rate_limited")
        | (DoorRoute::Tempo, "tor_down" | "tor_exit_blocked" | "sender_failed" | "deposit_persist_failed" | "invalid_upstream_response")
        | (DoorRoute::Zkapi, "model_budget_unavailable" | "tor_down" | "provider_failed" | "zkapi_failed" | "zkapi_task_failed"
            | "pay_frame_too_large" | "pay_stream_closed" | "pay_frame_error" | "pay_invalid_held" | "pay_invalid_answer" | "pay_unknown_frame") => Some(OUTAGE),
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct ProviderHealth {
    resting_until: HashMap<DoorRoute, Instant>,
}

impl ProviderHealth {
    pub fn record(&mut self, route: DoorRoute, failure: Option<&str>, now: Instant) {
        if !route.is_cloud() { return; }
        match failure {
            None => { self.resting_until.remove(&route); }
            Some(code) => if let Some(rest) = rest_after(route, code) { self.resting_until.insert(route, now + rest); },
        }
    }

    pub fn plan(&self, preset: SmartPrivatePreset, profile: SecurityProfile, ready: impl Fn(DoorRoute) -> bool, now: Instant) -> Vec<DoorRoute> {
        let (healthy, resting): (Vec<_>, Vec<_>) = preferred_order(preset)
            .into_iter()
            .filter(|&r| profile.allows_route(r) && ready(r))
            .partition(|r| self.resting_until.get(r).is_none_or(|&u| u <= now));
        healthy.into_iter().chain(resting).collect()
    }

    pub fn failover(&self, primary: DoorRoute, preset: SmartPrivatePreset, profile: SecurityProfile, now: Instant) -> Vec<DoorRoute> {
        if !primary.is_cloud() { return Vec::new(); }
        let mut routes = self.plan(preset, profile, |_| true, now);
        routes.retain(|&r| r != primary);
        routes
    }
}

/// Selects the ordered candidate route list for an `Auto` turn using the System One
/// Decision Engine when a prompt is supplied, falling back seamlessly to deterministic
/// preset ordering while strictly honoring `SecurityProfile`.
#[allow(clippy::too_many_arguments)]
pub async fn select_auto_routes(
    health: &ProviderHealth,
    decisions: &DecisionEngine,
    prompt: Option<&str>,
    preset: SmartPrivatePreset,
    profile: SecurityProfile,
    local_ready: bool,
    ready: impl Fn(DoorRoute) -> bool,
    now: Instant,
) -> (Vec<DoorRoute>, Option<SmartRouteDecision>) {
    let mut ordered = health.plan(preset, profile, &ready, now);
    if profile == SecurityProfile::LocalOnly {
        return (if local_ready { vec![DoorRoute::Local] } else { Vec::new() }, None);
    }
    if let Some(text) = prompt.filter(|s| !s.trim().is_empty()) {
        let decision = decisions.classify_smart_route(text, profile, preset, local_ready).await;
        let pick = decision.recommended_route;
        if profile.allows_route(pick) && (pick == DoorRoute::Local && local_ready || pick != DoorRoute::Local && ready(pick)) {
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

        health.record(DoorRoute::Near, Some("near_unauthorized"), now);
        health.record(DoorRoute::Tempo, Some("insufficient_funds"), now);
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
}
