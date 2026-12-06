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

/// How long a provider rests after a failure, by its error code
/// (`SmartRouterFailureKind.classify`, `cooldownSeconds`): a rate limit 90
/// seconds, no funds 300, an outage 120; other failures none.
fn rest_after(code: &str) -> Option<Duration> {
    let code = code.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| code.contains(word));
    if has(&["429", "rate_limit", "too_many"]) {
        Some(Duration::from_secs(90))
    } else if has(&["no_funds", "no_deposit", "no_wallet", "insufficient", "402"]) {
        Some(Duration::from_secs(300))
    } else if has(&[
        "unavailable",
        "timed_out",
        "tor_down",
        "tor_exit_blocked",
        "failed",
        "502",
        "503",
    ]) {
        Some(Duration::from_secs(120))
    } else {
        None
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
                if let Some(rest) = rest_after(code) {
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

        health.record(DoorRoute::Near, Some("rate_limited"), now);
        health.record(DoorRoute::Tempo, Some("model_not_found"), now);
        assert_eq!(
            health.failover(DoorRoute::Venice, private, now),
            [DoorRoute::Tempo, DoorRoute::Zkapi, DoorRoute::Near]
        );
        let later = now + Duration::from_secs(90);
        assert_eq!(
            health.failover(DoorRoute::Venice, private, later),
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
