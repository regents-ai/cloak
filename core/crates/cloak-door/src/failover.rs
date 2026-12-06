//! Smart Private Cloud's order of cloud providers, as the Mac's
//! `SmartPrivateRouter.plan` (`CloakChat/SmartPrivateRouter.swift:285`) and
//! the door's `autoFailoverRoutes` and `onRailOutcome`
//! (`RegentsCloak/RegentsCloakApp.swift:779`, `:801`): the cloud providers
//! the security profile allows, in the preset's order, those resting after a
//! recent failure last. Chat suggests the first that can answer; connected
//! apps fail over to them after their own routes.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cloak_core::{DoorRoute, SecurityProfile, SmartPrivatePreset};

/// Each preset's order (`preferredOrder`): Quick NEAR, Venice, Boundless,
/// zkAPI; Coding NEAR, Boundless, Venice, zkAPI; Reasoning zkAPI, NEAR,
/// Boundless, Venice.
const fn preferred_order(preset: SmartPrivatePreset) -> [DoorRoute; 4] {
    match preset {
        SmartPrivatePreset::Fast => [
            DoorRoute::Near,
            DoorRoute::Venice,
            DoorRoute::Tempo,
            DoorRoute::Zkapi,
        ],
        SmartPrivatePreset::Coding => [
            DoorRoute::Near,
            DoorRoute::Tempo,
            DoorRoute::Venice,
            DoorRoute::Zkapi,
        ],
        SmartPrivatePreset::Reasoning => [
            DoorRoute::Zkapi,
            DoorRoute::Near,
            DoorRoute::Tempo,
            DoorRoute::Venice,
        ],
    }
}

/// How long a provider rests after a failure to send, as the Mac rests it
/// for the code its door gives the same failure (`onRailOutcome`,
/// `SmartRouterFailureKind.classify`, `cooldownSeconds`): no funds 300
/// seconds, an outage 120, anything else none. The Mac's door gives every
/// NEAR or Venice failure as `near_failed` or `venice_failed`, and no code
/// that reads as a rate limit.
fn rest_after(route: DoorRoute, code: &str) -> Option<Duration> {
    const NO_FUNDS: Duration = Duration::from_secs(300);
    const OUTAGE: Duration = Duration::from_secs(120);
    match (route, code) {
        (DoorRoute::Near | DoorRoute::Venice, _) => Some(OUTAGE),
        (DoorRoute::Surplus, "insufficient_funds" | "surplus_wallet_required" | "surplus_cap_exceeded") => {
            Some(NO_FUNDS)
        }
        (DoorRoute::Surplus, "surplus_unreachable" | "surplus_failed" | "tor_down") => Some(OUTAGE),
        // `insufficient_funds` (`RemoteStop.noFunds`), `no_deposit` (`PayStop.noDeposit`).
        (DoorRoute::Tempo, "insufficient_funds") | (DoorRoute::Zkapi, "funding_required") => {
            Some(NO_FUNDS)
        }
        // `tor_down`, `tor_exit_blocked` and `failed`: the sender's own stop, a
        // deposit change not kept, or an answer that does not read.
        (
            DoorRoute::Tempo,
            "tor_down"
            | "tor_exit_blocked"
            | "sender_failed"
            | "deposit_persist_failed"
            | "invalid_upstream_response",
        ) => Some(OUTAGE),
        // `model_budget_unavailable`, `tor_down`, `failed`, and `timed_out`: the
        // payer's frames failing or ending before the answer (`PayQueue.exchange`).
        (
            DoorRoute::Zkapi,
            "model_budget_unavailable"
            | "tor_down"
            | "provider_failed"
            | "zkapi_failed"
            | "zkapi_task_failed"
            | "pay_frame_too_large"
            | "pay_stream_closed"
            | "pay_frame_error"
            | "pay_invalid_held"
            | "pay_invalid_answer"
            | "pay_unknown_frame",
        ) => Some(OUTAGE),
        // The sender or payer not reached (`cloak_stopped`, `wallet_unreachable`),
        // a refused wallet or request, a model it can't use, a busy wallet, a
        // withdrawal, a stop, or no wallet yet.
        _ => None,
    }
}

/// Which cloud providers are resting, and until when
/// (`SmartRouterHealthTracker`).
#[derive(Debug, Default)]
pub(crate) struct ProviderHealth {
    resting_until: HashMap<DoorRoute, Instant>,
}

impl ProviderHealth {
    /// A request's outcome on `route`: an answer ends its rest, and a
    /// failure with a code that calls for one starts it.
    pub fn record(&mut self, route: DoorRoute, failure: Option<&str>, now: Instant) {
        if !route.is_cloud() {
            return;
        }
        match failure {
            None => {
                self.resting_until.remove(&route);
            }
            Some(code) => {
                if let Some(rest) = rest_after(route, code) {
                    self.resting_until.insert(route, now + rest);
                }
            }
        }
    }

    /// The cloud providers `preset` sends to, in its order: those `profile`
    /// allows and `ready` takes, healthy ones before resting ones.
    pub fn plan(
        &self,
        preset: SmartPrivatePreset,
        profile: SecurityProfile,
        ready: impl Fn(DoorRoute) -> bool,
        now: Instant,
    ) -> Vec<DoorRoute> {
        let (healthy, resting): (Vec<_>, Vec<_>) = preferred_order(preset)
            .into_iter()
            .filter(|&route| profile.allows_route(route) && ready(route))
            .partition(|route| {
                self.resting_until
                    .get(route)
                    .is_none_or(|&until| until <= now)
            });
        healthy.into_iter().chain(resting).collect()
    }

    /// The cloud providers to try after `primary`: none unless `primary` is a
    /// cloud provider, then `preset`'s plan, every provider taken as ready.
    pub fn failover(
        &self,
        primary: DoorRoute,
        preset: SmartPrivatePreset,
        profile: SecurityProfile,
        now: Instant,
    ) -> Vec<DoorRoute> {
        if !primary.is_cloud() {
            return Vec::new();
        }
        let mut routes = self.plan(preset, profile, |_| true, now);
        routes.retain(|&route| route != primary);
        routes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failover_stays_inside_the_profile_and_tries_resting_providers_last() {
        let mut health = ProviderHealth::default();
        let now = Instant::now();
        let private = SecurityProfile::PrivateCloud;
        let coding = SmartPrivatePreset::Coding;
        assert_eq!(
            health.failover(DoorRoute::Venice, coding, private, now),
            [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Zkapi]
        );
        assert_eq!(
            health.failover(DoorRoute::Venice, coding, SecurityProfile::AnonCloud, now),
            [DoorRoute::Zkapi]
        );
        assert!(
            health
                .failover(DoorRoute::Local, coding, private, now)
                .is_empty()
        );
        assert!(
            health
                .failover(DoorRoute::Venice, coding, SecurityProfile::LocalOnly, now)
                .is_empty()
        );

        health.record(DoorRoute::Near, Some("near_unauthorized"), now);
        health.record(DoorRoute::Tempo, Some("insufficient_funds"), now);
        assert_eq!(
            health.failover(DoorRoute::Venice, coding, private, now),
            [DoorRoute::Zkapi, DoorRoute::Near, DoorRoute::Tempo]
        );
        let outage_over = now + Duration::from_secs(120);
        assert_eq!(
            health.failover(DoorRoute::Venice, coding, private, outage_over),
            [DoorRoute::Near, DoorRoute::Zkapi, DoorRoute::Tempo]
        );
        let funds_over = now + Duration::from_secs(300);
        health.record(DoorRoute::Tempo, Some("model_unavailable"), funds_over);
        health.record(DoorRoute::Zkapi, Some("zkapi_unreachable"), funds_over);
        assert_eq!(
            health.failover(DoorRoute::Venice, coding, private, funds_over),
            [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Zkapi]
        );
        health.record(DoorRoute::Near, Some("near_timed_out"), now);
        health.record(DoorRoute::Near, None, now);
        assert_eq!(
            health.failover(DoorRoute::Venice, coding, private, now)[0],
            DoorRoute::Near
        );
    }
}
