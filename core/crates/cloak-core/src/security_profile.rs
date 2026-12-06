use serde::{Deserialize, Serialize};

/// Target operating system platform reported in state snapshots and used for
/// platform-appropriate security profile copy (`Local PC only` vs `Local Mac only`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlatformKind {
    Windows,
    Macos,
    Linux,
}

impl PlatformKind {
    pub const fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Self::Linux
        }
    }

    pub const fn device_noun(self) -> &'static str {
        match self {
            Self::Windows => "PC",
            Self::Macos => "Mac",
            Self::Linux => "device",
        }
    }
}

/// Destination rail for `CloakDoor` and Connected Apps.
/// Raw JSON values match macOS `v0.6.3` (`Door.MacRoute`) and `docs/windows-plan.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorRoute {
    Local,
    Near,
    Venice,
    Tempo,
    Surplus,
    Zkapi,
}

impl DoorRoute {
    pub const ALL: [Self; 6] = [
        Self::Local,
        Self::Near,
        Self::Venice,
        Self::Tempo,
        Self::Surplus,
        Self::Zkapi,
    ];

    pub const fn is_cloud(self) -> bool {
        !matches!(self, Self::Local)
    }

    pub const fn provider_name(self) -> &'static str {
        match self {
            Self::Local => match PlatformKind::current() {
                PlatformKind::Windows => "On this PC",
                PlatformKind::Macos => "On this Mac",
                PlatformKind::Linux => "On this device",
            },
            Self::Near => "NEAR",
            Self::Venice => "Venice",
            Self::Tempo => "Boundless",
            Self::Surplus => "Surplus",
            Self::Zkapi => "zkAPI",
        }
    }

    pub const fn short_title(self) -> &'static str {
        match self {
            Self::Local => self.provider_name(),
            Self::Near => "NEAR (E2EE v3)",
            Self::Venice => "Venice",
            Self::Tempo => "Boundless",
            Self::Surplus => "Surplus",
            Self::Zkapi => "zkAPI",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Local => match PlatformKind::current() {
                PlatformKind::Windows => "On this PC (Local · $0)",
                PlatformKind::Macos => "On this Mac (Local · $0)",
                PlatformKind::Linux => "On this device (Local · $0)",
            },
            Self::Near => "NEAR · Hardware TEE (E2EE v3)",
            Self::Venice => "Venice · Base USDC / Key",
            Self::Tempo => "Boundless · Tempo USDC.e",
            Self::Surplus => "Surplus · x402 Base USDC",
            Self::Zkapi => "zkAPI · Unlinkable ETH",
        }
    }

    /// Whether a message to this route is reworded on this device before it leaves: zkAPI,
    /// Boundless, Surplus, and Venice. Local AI and NEAR take it as written (`Door.swift:1729`).
    pub const fn rewords(self) -> bool {
        matches!(self, Self::Venice | Self::Tempo | Self::Surplus | Self::Zkapi)
    }

    /// True for cloud routes governed by Cloak's local `SpendLedger` (wallet rails
    /// plus API-key account-credit routes like Venice key and NEAR AI).
    pub const fn uses_spend_ledger(self) -> bool {
        matches!(
            self,
            Self::Zkapi | Self::Tempo | Self::Venice | Self::Surplus | Self::Near
        )
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Near => "near",
            Self::Venice => "venice",
            Self::Tempo => "tempo",
            Self::Surplus => "surplus",
            Self::Zkapi => "zkapi",
        }
    }
}

/// Master app-wide Security & Privacy Profile governing which network modes,
/// Connected Apps rails, Inference Serving modes, and integrations are permitted.
/// Enforced both in UI (disabling disallowed controls) and fail-closed at routing seams.
///
/// Raw JSON values match macOS `v0.6.3` (`SecurityProfile.swift`) 1:1:
/// `"localOnly"`, `"anonCloud"`, `"privateCloud"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecurityProfile {
    /// Zero cloud AI traffic: local built-in + loopback `127.0.0.1` servers,
    /// Local Connected Apps ($0), and explicit model/offline-data downloads only.
    LocalOnly,
    /// Strictly anonymous cloud posture: Local AI + zkAPI Anon Inference ONLY.
    /// Forces Tor, Cover Traffic, and Local Prompt Rewriting ON; blocks account-linked
    /// or single-wallet cloud rails (NEAR, Venice, Boundless) and Network Serving.
    AnonCloud,
    /// Full Private Cloud AI posture: unlocks all local + cloud rails (Local, NEAR TEE,
    /// Venice Base, Boundless Tempo, zkAPI Anon), Connected Apps on all 5 rails, and serving.
    PrivateCloud,
}

impl SecurityProfile {
    pub const ALL: [Self; 3] = [Self::LocalOnly, Self::AnonCloud, Self::PrivateCloud];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "localOnly",
            Self::AnonCloud => "anonCloud",
            Self::PrivateCloud => "privateCloud",
        }
    }

    pub const fn title_for_platform(self, platform: PlatformKind) -> &'static str {
        match self {
            Self::LocalOnly => match platform {
                PlatformKind::Windows => "Local PC only",
                PlatformKind::Macos => "Local Mac only",
                PlatformKind::Linux => "Local device only",
            },
            Self::AnonCloud => "zkAPI only",
            Self::PrivateCloud => "Cloud allowed",
        }
    }

    pub const fn title(self) -> &'static str {
        self.title_for_platform(PlatformKind::current())
    }

    pub const fn short_title(self) -> &'static str {
        self.title()
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::LocalOnly => "lock.laptopcomputer",
            Self::AnonCloud => "theatermasks",
            Self::PrivateCloud => "network",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::LocalOnly => {
                "Permission policy: blocks all cloud AI traffic, cloud wallets, and network serving. Only models on this device (built-in or 127.0.0.1 local servers), local Connected Apps, and explicit model/data downloads are allowed."
            }
            Self::AnonCloud => {
                "Advanced restriction: allows local models plus zkAPI only. Requires Tor, Cover Traffic, local prompt rewriting, and an ETH deposit for fresh one-time ZK keys. Blocks account-linked and single-wallet cloud providers and network serving."
            }
            Self::PrivateCloud => {
                "Permission policy: allows local models plus cloud providers (NEAR, Venice, Boundless, zkAPI), Connected Apps on any route, and optional idle serving. Each provider has its own distinct privacy protections and payment method."
            }
        }
    }

    pub fn allowed_items(self) -> Vec<&'static str> {
        match self {
            Self::LocalOnly => vec![
                "Chat locally (built-in models + 127.0.0.1 local servers)",
                "Connected Apps routed locally ($0) with Privacy Shield",
                "Local Access, Projects, Local Voice, and explicit Model / Offline Data downloads",
            ],
            Self::AnonCloud => vec![
                "Everything in Local only",
                "zkAPI (fresh one-time ZK keys over Tor + Cover Traffic + local rewriting locked ON)",
                "Connected Apps routed locally ($0) or zkAPI",
            ],
            Self::PrivateCloud => vec![
                "Local and Cloud providers (NEAR, Venice, Boundless, zkAPI) — each keeps its own distinct protections",
                "Connected Apps on every route (local or cloud)",
                "Optional background serving and cloud integrations",
            ],
        }
    }

    pub fn blocked_items(self) -> Vec<&'static str> {
        match self {
            Self::LocalOnly => vec![
                "NEAR, Venice, Boundless, and zkAPI cloud requests",
                "Cloud wallet RPC reads and cloud Connected Apps billing",
                "App-attribution headers, network serving while idle, and cloud integrations",
            ],
            Self::AnonCloud => vec![
                "Account-linked NEAR and single-wallet Venice / Boundless routes",
                "Direct non-Tor cloud traffic, turning off Cover Traffic, or turning off local rewriting",
                "App-attribution headers (e.g. Boundless User-Agent), account-linked network serving, and non-anonymous integrations",
            ],
            Self::PrivateCloud => vec![
                "No routes blocked — each cloud provider still enforces its own privacy, attestation, and spending rules",
            ],
        }
    }

    // --- Capability Predicates (1:1 parity with SecurityProfile.swift) ---

    /// Whether NEAR AI Gateway (TEE, account API key) is allowed.
    pub const fn allows_near(self) -> bool {
        matches!(self, Self::PrivateCloud)
    }

    /// Whether Token Inference (Venice Base USDC & Boundless Tempo USDC.e) is allowed.
    pub const fn allows_token_inference(self) -> bool {
        matches!(self, Self::PrivateCloud)
    }

    /// Whether zkAPI Anon Inference (Ethereum ETH deposit + one-time ZK keys over Tor) is allowed.
    pub const fn allows_zkapi(self) -> bool {
        matches!(self, Self::AnonCloud | Self::PrivateCloud)
    }

    /// Whether any remote cloud chat or cloud wallet network traffic is allowed.
    pub const fn allows_any_cloud(self) -> bool {
        !matches!(self, Self::LocalOnly)
    }

    /// Whether account-linked Network Inference Serving is allowed.
    pub const fn allows_network_serving(self) -> bool {
        matches!(self, Self::PrivateCloud)
    }

    /// Whether Tor routing and Cover Traffic are locked ON for all cloud traffic.
    pub const fn enforces_tor_and_cover(self) -> bool {
        matches!(self, Self::AnonCloud)
    }

    /// Whether Local Prompt Rewriting is locked ON for all cloud chat turns.
    pub const fn enforces_prompt_rewriting(self) -> bool {
        matches!(self, Self::AnonCloud)
    }

    /// Whether third-party cloud integrations are unlocked.
    pub const fn allows_cloud_integrations(self) -> bool {
        matches!(self, Self::PrivateCloud)
    }

    /// Whether optional Boundless app attribution (`User-Agent: Cloak`) can be opted into.
    pub const fn allows_boundless_attribution(self) -> bool {
        matches!(self, Self::PrivateCloud)
    }

    /// Fail-closed check for a specific `DoorRoute`.
    pub const fn allows_route(self, route: DoorRoute) -> bool {
        match route {
            DoorRoute::Local => true,
            DoorRoute::Near => self.allows_near(),
            DoorRoute::Venice | DoorRoute::Tempo | DoorRoute::Surplus => {
                self.allows_token_inference()
            }
            DoorRoute::Zkapi => self.allows_zkapi(),
        }
    }

    /// Returns `None` if `route` is allowed, or a plain-English refusal message if blocked.
    pub fn route_refusal(self, route: DoorRoute) -> Option<String> {
        if self.allows_route(route) {
            None
        } else {
            Some(self.refusal_message(route.provider_name()))
        }
    }

    /// Plain-English refusal reason when an action is blocked by Allowed connections.
    pub fn refusal_message(self, feature: &str) -> String {
        let required = Self::required_profile(feature);
        format!(
            "{feature} is disabled with the '{}' security profile. Change Allowed connections to {} in Settings → General to enable it.",
            self.short_title(),
            required.short_title()
        )
    }

    fn required_profile(feature: &str) -> Self {
        let lower = feature.to_ascii_lowercase();
        if lower.contains("zkapi") || lower.contains("anon") {
            Self::AnonCloud
        } else {
            Self::PrivateCloud
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_raw_values_match_macos_v063() {
        assert_eq!(
            serde_json::to_string(&SecurityProfile::LocalOnly).unwrap(),
            "\"localOnly\""
        );
        assert_eq!(
            serde_json::to_string(&SecurityProfile::AnonCloud).unwrap(),
            "\"anonCloud\""
        );
        assert_eq!(
            serde_json::to_string(&SecurityProfile::PrivateCloud).unwrap(),
            "\"privateCloud\""
        );

        assert_eq!(
            serde_json::to_string(&DoorRoute::Local).unwrap(),
            "\"local\""
        );
        assert_eq!(
            serde_json::to_string(&DoorRoute::Zkapi).unwrap(),
            "\"zkapi\""
        );
    }

    #[test]
    fn capability_predicates_match_swift_reference() {
        // LocalOnly blocks every cloud capability.
        let local = SecurityProfile::LocalOnly;
        assert!(!local.allows_near());
        assert!(!local.allows_token_inference());
        assert!(!local.allows_zkapi());
        assert!(!local.allows_any_cloud());
        assert!(!local.allows_network_serving());
        assert!(!local.enforces_tor_and_cover());
        assert!(!local.enforces_prompt_rewriting());
        assert!(!local.allows_cloud_integrations());
        assert!(!local.allows_boundless_attribution());
        assert!(local.allows_route(DoorRoute::Local));
        assert!(!local.allows_route(DoorRoute::Zkapi));
        assert!(local.route_refusal(DoorRoute::Near).is_some());

        // AnonCloud allows Local + zkAPI only, enforces Tor/Cover/Rewriting.
        let anon = SecurityProfile::AnonCloud;
        assert!(!anon.allows_near());
        assert!(!anon.allows_token_inference());
        assert!(anon.allows_zkapi());
        assert!(anon.allows_any_cloud());
        assert!(!anon.allows_network_serving());
        assert!(anon.enforces_tor_and_cover());
        assert!(anon.enforces_prompt_rewriting());
        assert!(!anon.allows_cloud_integrations());
        assert!(!anon.allows_boundless_attribution());
        assert!(anon.allows_route(DoorRoute::Local));
        assert!(anon.allows_route(DoorRoute::Zkapi));
        assert!(!anon.allows_route(DoorRoute::Near));
        assert!(!anon.allows_route(DoorRoute::Venice));
        assert!(!anon.allows_route(DoorRoute::Tempo));

        // PrivateCloud unlocks all rails.
        let cloud = SecurityProfile::PrivateCloud;
        assert!(cloud.allows_near());
        assert!(cloud.allows_token_inference());
        assert!(cloud.allows_zkapi());
        assert!(cloud.allows_any_cloud());
        assert!(cloud.allows_network_serving());
        assert!(!cloud.enforces_tor_and_cover());
        assert!(!cloud.enforces_prompt_rewriting());
        assert!(cloud.allows_cloud_integrations());
        assert!(cloud.allows_boundless_attribution());
        for route in DoorRoute::ALL {
            assert!(cloud.allows_route(route));
            assert!(cloud.route_refusal(route).is_none());
        }
    }

    #[test]
    fn platform_titles_follow_contract() {
        assert_eq!(
            SecurityProfile::LocalOnly.title_for_platform(PlatformKind::Windows),
            "Local PC only"
        );
        assert_eq!(
            SecurityProfile::LocalOnly.title_for_platform(PlatformKind::Macos),
            "Local Mac only"
        );
        assert_eq!(
            SecurityProfile::AnonCloud.title_for_platform(PlatformKind::Windows),
            "zkAPI only"
        );
        assert_eq!(
            SecurityProfile::PrivateCloud.title_for_platform(PlatformKind::Windows),
            "Cloud allowed"
        );
    }
}
