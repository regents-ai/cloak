//! Smart Private Cloud failover for connected apps, as the Mac's
//! `SmartPrivateRouter.plan` (`CloakChat/SmartPrivateRouter.swift:304`) and
//! the door's `autoFailoverRoutes` and `onRailOutcome`
//! (`RegentsCloak/RegentsCloakApp.swift:779`, `:801`): after an app's own
//! routes, the other cloud providers the security profile allows, in the
//! Coding order, those resting after a recent failure last.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cloak_core::{DoorRoute, SecurityProfile};

/// The Mac door's order when no preset is picked, Coding: NEAR, Boundless,
/// Venice, zkAPI (`preferredOrder`).
const CODING_ORDER: [DoorRoute; 4] = [
    DoorRoute::Near,
    DoorRoute::Tempo,
    DoorRoute::Venice,
    DoorRoute::Zkapi,
];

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

    /// The cloud providers to try after `primary`: none unless `primary` is a
    /// cloud provider, then those `profile` allows, ready ones before resting
    /// ones, each in the Coding order.
    pub fn failover(
        &self,
        primary: DoorRoute,
        profile: SecurityProfile,
        now: Instant,
    ) -> Vec<DoorRoute> {
        if !primary.is_cloud() {
            return Vec::new();
        }
        let (ready, resting): (Vec<_>, Vec<_>) = CODING_ORDER
            .into_iter()
            .filter(|&route| profile.allows_route(route))
            .partition(|route| {
                self.resting_until
                    .get(route)
                    .is_none_or(|&until| until <= now)
            });
        ready
            .into_iter()
            .chain(resting)
            .filter(|&route| route != primary)
            .collect()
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
        assert_eq!(
            health.failover(DoorRoute::Venice, private, now),
            [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Zkapi]
        );
        assert_eq!(
            health.failover(DoorRoute::Venice, SecurityProfile::AnonCloud, now),
            [DoorRoute::Zkapi]
        );
        assert!(health.failover(DoorRoute::Local, private, now).is_empty());
        assert!(
            health
                .failover(DoorRoute::Venice, SecurityProfile::LocalOnly, now)
                .is_empty()
        );

        health.record(DoorRoute::Near, Some("near_unauthorized"), now);
        health.record(DoorRoute::Tempo, Some("insufficient_funds"), now);
        assert_eq!(
            health.failover(DoorRoute::Venice, private, now),
            [DoorRoute::Zkapi, DoorRoute::Near, DoorRoute::Tempo]
        );
        let outage_over = now + Duration::from_secs(120);
        assert_eq!(
            health.failover(DoorRoute::Venice, private, outage_over),
            [DoorRoute::Near, DoorRoute::Zkapi, DoorRoute::Tempo]
        );
        let funds_over = now + Duration::from_secs(300);
        health.record(DoorRoute::Tempo, Some("model_unavailable"), funds_over);
        health.record(DoorRoute::Zkapi, Some("zkapi_unreachable"), funds_over);
        assert_eq!(
            health.failover(DoorRoute::Venice, private, funds_over),
            [DoorRoute::Near, DoorRoute::Tempo, DoorRoute::Zkapi]
        );
        health.record(DoorRoute::Near, Some("near_timed_out"), now);
        health.record(DoorRoute::Near, None, now);
        assert_eq!(
            health.failover(DoorRoute::Venice, private, now)[0],
            DoorRoute::Near
        );
    }
}
