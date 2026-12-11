use serde::{Deserialize, Serialize};

/// Target operating system platform reported in state snapshots and platform copy.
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
        { Self::Windows }
        #[cfg(target_os = "macos")]
        { Self::Macos }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        { Self::Linux }
    }

    pub const fn device_noun(self) -> &'static str {
        match self {
            Self::Windows => "PC",
            Self::Macos => "Mac",
            Self::Linux => "device",
        }
    }
}

/// Destination rail for `CloakDoor` and Connected Apps (matches macOS `v0.6.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorRoute {
    Local,
    Near,
    Venice,
    Tempo,
    Surplus,
    Zkapi,
    PrimeInference,
    OpenRouter,
    Engy,
    DeepInfra,
    AkashMl,
    Chutes,
    OrbioIncognito,
    OrbioGateway,
    OpenGradientPrivate,
    OpenGradientVerified,
    Phala,
}

impl DoorRoute {
    pub const ALL: [Self; 17] = [
        Self::Local, Self::Near, Self::Venice, Self::Tempo, Self::Surplus, Self::Zkapi,
        Self::PrimeInference, Self::OpenRouter, Self::Engy, Self::DeepInfra, Self::AkashMl, Self::Chutes,
        Self::OrbioIncognito, Self::OrbioGateway,
        Self::OpenGradientPrivate, Self::OpenGradientVerified, Self::Phala,
    ];

    pub const fn is_cloud(self) -> bool { !matches!(self, Self::Local) }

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
            Self::PrimeInference => "Prime Inference",
            Self::OpenRouter => "OpenRouter",
            Self::Engy => "Engy",
            Self::DeepInfra => "DeepInfra",
            Self::AkashMl => "AkashML",
            Self::Chutes => "Chutes",
            Self::OrbioIncognito => "Orbio Incognito",
            Self::OrbioGateway => "Orbio Gateway",
            Self::OpenGradientPrivate => "OpenGradient Private",
            Self::OpenGradientVerified => "OpenGradient Verified",
            Self::Phala => "Phala",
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
            Self::PrimeInference => "Prime",
            Self::OpenRouter => "OpenRouter",
            Self::Engy => "Engy (SN53)",
            Self::DeepInfra => "DeepInfra",
            Self::AkashMl => "AkashML",
            Self::Chutes => "Chutes (SN64)",
            Self::OrbioIncognito => "Orbio (Incognito)",
            Self::OrbioGateway => "Orbio",
            Self::OpenGradientPrivate => "OpenGradient (OHTTP)",
            Self::OpenGradientVerified => "OpenGradient ($OPG)",
            Self::Phala => "Phala",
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
            Self::PrimeInference => "Prime Inference · API Key",
            Self::OpenRouter => "OpenRouter · API Key / PKCE",
            Self::Engy => "Engy SN53 · Direct ZDR / TOPLOC",
            Self::DeepInfra => "DeepInfra · Direct Open-Model Key",
            Self::AkashMl => "AkashML · Managed Direct Key",
            Self::Chutes => "Chutes SN64 · Standard HTTPS",
            Self::OrbioIncognito => "Orbio Incognito · Attested Private Text",
            Self::OrbioGateway => "Orbio Gateway · Standard Cloud (OAuth)",
            Self::OpenGradientPrivate => "OpenGradient Private · Confidential OHTTP",
            Self::OpenGradientVerified => "OpenGradient Verified · Direct $OPG x402",
            Self::Phala => "Phala · Hardware TEE",
        }
    }

    pub const fn rewords(self) -> bool {
        matches!(self, Self::Venice | Self::Tempo | Self::Surplus | Self::Zkapi | Self::PrimeInference | Self::OpenRouter | Self::Engy | Self::DeepInfra | Self::AkashMl | Self::Chutes | Self::OrbioGateway | Self::OpenGradientVerified | Self::Phala)
    }

    pub const fn uses_spend_ledger(self) -> bool { !matches!(self, Self::Local) }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local", Self::Near => "near", Self::Venice => "venice",
            Self::Tempo => "tempo", Self::Surplus => "surplus", Self::Zkapi => "zkapi",
            Self::PrimeInference => "prime_inference", Self::OpenRouter => "openrouter",
            Self::Engy => "engy", Self::DeepInfra => "deepinfra",
            Self::AkashMl => "akashml", Self::Chutes => "chutes",
            Self::OrbioIncognito => "orbio_incognito", Self::OrbioGateway => "orbio_gateway",
            Self::OpenGradientPrivate => "opengradient_private",
            Self::OpenGradientVerified => "opengradient_verified", Self::Phala => "phala",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Local => "Local AI", Self::Near => "NEAR TEE", Self::Venice => "Direct Venice",
            Self::Tempo => "Boundless Tempo", Self::Surplus => "Surplus", Self::Zkapi => "zkAPI",
            Self::PrimeInference => "Prime Inference", Self::OpenRouter => "OpenRouter",
            Self::Engy => "Engy (SN53)", Self::DeepInfra => "DeepInfra",
            Self::AkashMl => "AkashML", Self::Chutes => "Chutes (SN64)",
            Self::OrbioIncognito => "Orbio Incognito", Self::OrbioGateway => "Orbio Gateway",
            Self::OpenGradientPrivate => "OpenGradient Private (OHTTP)",
            Self::OpenGradientVerified => "OpenGradient Verified ($OPG)", Self::Phala => "Phala",
        }
    }

    pub const fn destination_host(self) -> &'static str {
        match self {
            Self::Local => "This PC", Self::Near => "cloud-api.near.ai", Self::Venice => "api.venice.ai",
            Self::Tempo => "api.boundless.computer", Self::Surplus => "api.surplusintelligence.ai",
            Self::Zkapi => "zkapi.regents.sh", Self::PrimeInference => "api.pinference.ai",
            Self::OpenRouter => "openrouter.ai", Self::Engy => "api.engy.ai",
            Self::DeepInfra => "api.deepinfra.com", Self::AkashMl => "api.akashml.com",
            Self::Chutes => "llm.chutes.ai",
            Self::OrbioIncognito | Self::OrbioGateway => "api.orbio.so",
            Self::OpenGradientPrivate => "chat-api.memchat.io",
            Self::OpenGradientVerified => "ogevmdevnet.opengradient.ai (Registry TEE)",
            Self::Phala => "inference.phala.com",
        }
    }

    pub const fn spending(self, venice: crate::state::VenicePays) -> (&'static str, &'static str) {
        match self {
            Self::Local => ("None", "Answered on this PC."),
            Self::Near => ("NEAR key", "Billed to your NEAR AI account."),
            Self::Venice => match venice {
                crate::state::VenicePays::Key => ("Venice key", "Billed to your Venice key."),
                crate::state::VenicePays::Wallet => ("Venice wallet", "Paid per message in USDC from your Venice wallet on Base."),
            },
            Self::Tempo => ("Tempo wallet", "Paid per message in USDC.e from your Tempo wallet."),
            Self::Surplus => ("Surplus Base USDC", "Paid per message in USDC on Base from your isolated Surplus wallet (or Surplus API key)."),
            Self::Zkapi => ("zkAPI deposit", "Each message uses a fresh one-time key from your zkAPI deposit."),
            Self::PrimeInference => ("Prime API key", "Billed to your Prime Intellect account. Cloak-side local spending cap only."),
            Self::OpenRouter => ("OpenRouter key", "Billed to your OpenRouter account (Cloak-side cap + key cap inspection)."),
            Self::Engy => ("Engy API key", "Billed to your Engy account credits (no TAO wallet required)."),
            Self::DeepInfra => ("DeepInfra API key", "Billed directly to your DeepInfra account."),
            Self::AkashMl => ("AkashML API key", "Billed to your managed AkashML credits (no AKT wallet required)."),
            Self::Chutes => ("Chutes API key", "Billed to your Chutes account (gateway sees billing & routing metadata)."),
            Self::OrbioIncognito => ("Orbio account", "Billed to your Orbio balance (Cloak local cap; attested encrypted private text)."),
            Self::OrbioGateway => ("Orbio account", "Billed to your Orbio balance (standard gateway; plaintext seen by gateway & serving host)."),
            Self::OpenGradientPrivate => ("OpenGradient account", "Billed to your OpenGradient account via OHTTP relay (no user wallet)."),
            Self::OpenGradientVerified => ("OpenGradient Base $OPG", "Paid per message in $OPG on Base via Permit2 x402 from your isolated OpenGradient wallet."),
            Self::Phala => ("Phala key", "Billed to your Phala account balance."),
        }
    }
}

/// Master app-wide Security & Privacy Profile (`"localOnly"`, `"anonCloud"`, `"privateCloud"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecurityProfile {
    LocalOnly,
    AnonCloud,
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

    pub const fn title(self) -> &'static str { self.title_for_platform(PlatformKind::current()) }
    pub const fn short_title(self) -> &'static str { self.title() }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::LocalOnly => "lock.laptopcomputer",
            Self::AnonCloud => "theatermasks",
            Self::PrivateCloud => "network",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::LocalOnly => "Permission policy: blocks all cloud AI traffic, cloud wallets, and network serving. Only models on this device (built-in or 127.0.0.1 local servers), local Connected Apps, and explicit model/data downloads are allowed.",
            Self::AnonCloud => "Advanced restriction: allows local models plus zkAPI only. Requires Tor, Cover Traffic, local prompt rewriting, and an ETH deposit for fresh one-time ZK keys. Blocks account-linked and single-wallet cloud providers and network serving.",
            Self::PrivateCloud => "Permission policy: allows local models plus cloud providers (NEAR, Venice, Boundless, zkAPI), Connected Apps on any route, and optional idle serving. Each provider has its own distinct privacy protections and payment method.",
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

    pub const fn allows_near(self) -> bool { matches!(self, Self::PrivateCloud) }
    pub const fn allows_token_inference(self) -> bool { matches!(self, Self::PrivateCloud) }
    pub const fn allows_zkapi(self) -> bool { matches!(self, Self::AnonCloud | Self::PrivateCloud) }
    pub const fn allows_any_cloud(self) -> bool { !matches!(self, Self::LocalOnly) }
    pub const fn allows_network_serving(self) -> bool { matches!(self, Self::PrivateCloud) }
    pub const fn enforces_tor_and_cover(self) -> bool { matches!(self, Self::AnonCloud) }
    pub const fn enforces_prompt_rewriting(self) -> bool { matches!(self, Self::AnonCloud) }
    pub const fn allows_cloud_integrations(self) -> bool { matches!(self, Self::PrivateCloud) }
    pub const fn allows_boundless_attribution(self) -> bool { matches!(self, Self::PrivateCloud) }

    pub const fn allows_route(self, route: DoorRoute) -> bool {
        match route {
            DoorRoute::Local => true,
            DoorRoute::Zkapi => self.allows_zkapi(),
            DoorRoute::Near => self.allows_near(),
            DoorRoute::Venice | DoorRoute::Tempo | DoorRoute::Surplus
            | DoorRoute::PrimeInference | DoorRoute::OpenRouter
            | DoorRoute::Engy | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes
            | DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway
            | DoorRoute::OpenGradientPrivate | DoorRoute::OpenGradientVerified | DoorRoute::Phala => {
                self.allows_token_inference()
            }
        }
    }

    pub fn route_refusal(self, route: DoorRoute) -> Option<String> {
        (!self.allows_route(route)).then(|| self.refusal_message(route.provider_name()))
    }

    pub fn refusal_message(self, feature: &str) -> String {
        format!(
            "{feature} is disabled with the '{}' security profile. Change Allowed connections to {} in Settings → General to enable it.",
            self.short_title(),
            Self::required_profile(feature).short_title()
        )
    }

    fn required_profile(feature: &str) -> Self {
        let lower = feature.to_ascii_lowercase();
        if lower.contains("zkapi") || lower.contains("anon") { Self::AnonCloud } else { Self::PrivateCloud }
    }
}

/// Normalized network-watcher verdict separating inference policy, active user-initiated
/// provisioning downloads, and strict offline-session enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NetworkPolicyVerdict {
    Quiet,
    TorActive,
    DirectActive,
    AuthorizedProvisioning,
    AuthorizedP2pTransfer,
    AuthorizedModelSharing,
    TorOnlyDirectLeak,
    LocalOnlyLeak,
    OfflineSessionLeak,
}

impl NetworkPolicyVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::TorActive => "torActive",
            Self::DirectActive => "directActive",
            Self::AuthorizedProvisioning => "authorizedProvisioning",
            Self::AuthorizedP2pTransfer => "authorizedP2pTransfer",
            Self::AuthorizedModelSharing => "authorizedModelSharing",
            Self::TorOnlyDirectLeak => "torOnlyDirectLeak",
            Self::LocalOnlyLeak => "localOnlyLeak",
            Self::OfflineSessionLeak => "offlineSessionLeak",
        }
    }

    pub const fn is_anomaly(self) -> bool {
        matches!(self, Self::TorOnlyDirectLeak | Self::LocalOnlyLeak | Self::OfflineSessionLeak)
    }
}

/// Authoritative model-transfer source classes governed by `AUTH-01`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelTransferSource { LocalImport, HttpsProvisioning, P2pDownload, P2pSeeding }

/// Checks whether a model transfer or sharing action is permitted under the active `SecurityProfile`
/// and `OfflineSession` override (`AUTH-01`).
pub fn check_model_transfer_allowed(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    source: ModelTransferSource,
    action: &str,
) -> Result<(), String> {
    match source {
        ModelTransferSource::LocalImport => Ok(()),
        ModelTransferSource::HttpsProvisioning => check_provisioning_allowed(profile, offline_session_enforced, action),
        ModelTransferSource::P2pDownload | ModelTransferSource::P2pSeeding => {
            if offline_session_enforced {
                return Err(format!("{action} is blocked while Offline Session is enabled."));
            }
            if !matches!(profile, SecurityProfile::PrivateCloud) {
                return Err(format!(
                    "{action} uses public peer-to-peer networking and is only available when Allowed connections is set to All modes (blocked in '{}').",
                    profile.short_title()
                ));
            }
            Ok(())
        }
    }
}

/// Checks whether a user-initiated online provisioning action (model/dataset lookup or download)
/// is permitted under the active inference profile and strict offline-session state.
///
/// Preserves existing `LocalOnly` semantics (blocks cloud inference/wallets/serving while allowing
/// explicit model/data downloads), while enforcing strict offline sessions when enabled.
pub fn check_provisioning_allowed(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    action: &str,
) -> Result<(), String> {
    if offline_session_enforced {
        return Err(format!(
            "{action} is disabled while Offline Session is enabled. Turn off Offline Session to access Hugging Face, or import a local GGUF file instead."
        ));
    }
    if matches!(profile, SecurityProfile::AnonCloud) {
        return Err(format!(
            "{action} connects directly over HTTPS and is paused under zkAPI only. Use Local Mac/PC only or Cloud allowed for explicit model downloads, or import a local GGUF file."
        ));
    }
    Ok(())
}

/// Evaluates observed process-tree traffic against inference profile, explicit active provisioning,
/// and strict offline-session enforcement.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_network_policy_verdict(
    profile: SecurityProfile,
    tor_state: &str,
    tor_bps: u64,
    direct_bps: u64,
    has_external_socket: bool,
    has_direct_socket: bool,
    first_socket_label: Option<&str>,
    first_direct_socket_label: Option<&str>,
    provisioning_active: bool,
    offline_session_enforced: bool,
) -> (NetworkPolicyVerdict, Option<String>) {
    evaluate_network_policy_verdict_with_grants(
        profile, tor_state, tor_bps, direct_bps, has_external_socket, has_direct_socket,
        first_socket_label, first_direct_socket_label, provisioning_active, false, false, offline_session_enforced,
    )
}

/// Evaluates observed process-tree traffic against inference profile, explicit active provisioning,
/// coordinator-granted P2P download/seeding leases, and strict offline-session enforcement.
/// P2P traffic is NEVER authorized under `LocalOnly`, `AnonCloud`, or `OfflineSession`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_network_policy_verdict_with_grants(
    profile: SecurityProfile,
    tor_state: &str,
    tor_bps: u64,
    direct_bps: u64,
    has_external_socket: bool,
    has_direct_socket: bool,
    first_socket_label: Option<&str>,
    first_direct_socket_label: Option<&str>,
    provisioning_active: bool,
    p2p_download_grant_active: bool,
    p2p_sharing_grant_active: bool,
    offline_session_enforced: bool,
) -> (NetworkPolicyVerdict, Option<String>) {
    let any_external = tor_bps > 0 || direct_bps > 0 || has_external_socket;
    let any_direct = direct_bps > 0 || has_direct_socket;
    let tor_active = tor_state == "on" || tor_bps > 0 || has_external_socket;
    let target = first_socket_label.unwrap_or("Cloak process tree");
    let direct_target = first_direct_socket_label.unwrap_or("non-Tor Cloak process");

    if offline_session_enforced {
        if any_external {
            return (
                NetworkPolicyVerdict::OfflineSessionLeak,
                Some(format!("External network activity observed while Offline Session is enabled ({target}).")),
            );
        }
        return (NetworkPolicyVerdict::Quiet, None);
    }

    match profile {
        SecurityProfile::LocalOnly if any_external && provisioning_active && !p2p_download_grant_active && !p2p_sharing_grant_active => {
            (NetworkPolicyVerdict::AuthorizedProvisioning, None)
        }
        SecurityProfile::LocalOnly if any_external => (
            NetworkPolicyVerdict::LocalOnlyLeak,
            Some(format!("Unexpected external network activity observed while Local Only is enabled ({target}).")),
        ),
        SecurityProfile::LocalOnly => (NetworkPolicyVerdict::Quiet, None),
        SecurityProfile::AnonCloud if any_direct => (
            NetworkPolicyVerdict::TorOnlyDirectLeak,
            Some(format!("Non-Tor external traffic observed while Tor Only (zkAPI) is active ({direct_target}).")),
        ),
        SecurityProfile::AnonCloud => (
            if tor_active { NetworkPolicyVerdict::TorActive } else { NetworkPolicyVerdict::Quiet },
            None,
        ),
        SecurityProfile::PrivateCloud => {
            if any_direct && p2p_sharing_grant_active {
                (NetworkPolicyVerdict::AuthorizedModelSharing, None)
            } else if any_direct && p2p_download_grant_active {
                (NetworkPolicyVerdict::AuthorizedP2pTransfer, None)
            } else if any_direct {
                (NetworkPolicyVerdict::DirectActive, None)
            } else if tor_active {
                (NetworkPolicyVerdict::TorActive, None)
            } else {
                (NetworkPolicyVerdict::Quiet, None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_policy_verdict_separates_local_only_provisioning_and_offline_session() {
        // LocalOnly quiet when idle
        assert_eq!(evaluate_network_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 0, false, false, None, None, false, false).0, NetworkPolicyVerdict::Quiet);
        // LocalOnly flags unexpected external activity when no download is active
        let (v, msg) = evaluate_network_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 512, true, true, Some("cloak -> 1.1.1.1:443"), Some("cloak -> 1.1.1.1:443"), false, false);
        assert_eq!(v, NetworkPolicyVerdict::LocalOnlyLeak);
        assert!(v.is_anomaly() && msg.is_some());
        // LocalOnly permits explicit user-initiated model/data provisioning without false leak alert
        let (v, msg) = evaluate_network_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 4096, true, true, Some("cloak -> huggingface.co:443"), Some("cloak -> huggingface.co:443"), true, false);
        assert_eq!(v, NetworkPolicyVerdict::AuthorizedProvisioning);
        assert!(!v.is_anomaly() && msg.is_none());
        // Strict Offline Session flags ANY external traffic even if provisioning_active is true
        let (v, msg) = evaluate_network_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 128, true, true, Some("cloak -> 1.1.1.1:443"), Some("cloak -> 1.1.1.1:443"), true, true);
        assert_eq!(v, NetworkPolicyVerdict::OfflineSessionLeak);
        assert!(v.is_anomaly() && msg.is_some());
        // Offline session blocks online HF actions; LocalOnly allows explicit provisioning when online
        assert!(check_provisioning_allowed(SecurityProfile::LocalOnly, false, "Hugging Face lookup").is_ok());
        assert!(check_provisioning_allowed(SecurityProfile::LocalOnly, true, "Hugging Face lookup").is_err());
        assert!(check_provisioning_allowed(SecurityProfile::PrivateCloud, true, "Hugging Face lookup").is_err());
        assert!(check_provisioning_allowed(SecurityProfile::AnonCloud, false, "Hugging Face lookup").is_err());
        // AUTH-01 model transfer policy matrix
        assert!(check_model_transfer_allowed(SecurityProfile::LocalOnly, true, ModelTransferSource::LocalImport, "Inspect").is_ok());
        assert!(check_model_transfer_allowed(SecurityProfile::LocalOnly, false, ModelTransferSource::HttpsProvisioning, "Download").is_ok());
        assert!(check_model_transfer_allowed(SecurityProfile::LocalOnly, false, ModelTransferSource::P2pDownload, "P2P").is_err());
        assert!(check_model_transfer_allowed(SecurityProfile::AnonCloud, false, ModelTransferSource::P2pDownload, "P2P").is_err());
        assert!(check_model_transfer_allowed(SecurityProfile::PrivateCloud, false, ModelTransferSource::P2pDownload, "P2P").is_ok());
        assert!(check_model_transfer_allowed(SecurityProfile::PrivateCloud, true, ModelTransferSource::P2pDownload, "P2P").is_err());
        assert!(check_model_transfer_allowed(SecurityProfile::PrivateCloud, true, ModelTransferSource::P2pSeeding, "Share").is_err());
        // P2P telemetry verdicts are strictly PrivateCloud-only and NEVER AuthorizedProvisioning under LocalOnly
        assert_eq!(evaluate_network_policy_verdict_with_grants(SecurityProfile::LocalOnly, "off", 0, 512, true, true, None, None, true, true, false, false).0, NetworkPolicyVerdict::LocalOnlyLeak);
        assert_eq!(evaluate_network_policy_verdict_with_grants(SecurityProfile::PrivateCloud, "off", 0, 512, true, true, None, None, false, true, false, false).0, NetworkPolicyVerdict::AuthorizedP2pTransfer);
        assert_eq!(evaluate_network_policy_verdict_with_grants(SecurityProfile::PrivateCloud, "off", 0, 512, true, true, None, None, false, false, true, false).0, NetworkPolicyVerdict::AuthorizedModelSharing);
        assert_eq!(evaluate_network_policy_verdict_with_grants(SecurityProfile::PrivateCloud, "off", 0, 512, true, true, None, None, false, false, true, true).0, NetworkPolicyVerdict::OfflineSessionLeak);
    }

    #[test]
    fn serde_raw_values_match_macos_v063() {
        assert_eq!(serde_json::to_string(&SecurityProfile::LocalOnly).unwrap(), "\"localOnly\"");
        assert_eq!(serde_json::to_string(&SecurityProfile::AnonCloud).unwrap(), "\"anonCloud\"");
        assert_eq!(serde_json::to_string(&SecurityProfile::PrivateCloud).unwrap(), "\"privateCloud\"");
        assert_eq!(serde_json::to_string(&DoorRoute::Local).unwrap(), "\"local\"");
        assert_eq!(serde_json::to_string(&DoorRoute::Zkapi).unwrap(), "\"zkapi\"");
        assert_eq!(serde_json::to_string(&DoorRoute::Phala).unwrap(), "\"phala\"");
    }

    #[test]
    fn capability_predicates_match_swift_reference() {
        let local = SecurityProfile::LocalOnly;
        assert!(!local.allows_near() && !local.allows_token_inference() && !local.allows_zkapi()
            && !local.allows_any_cloud() && !local.allows_network_serving()
            && !local.enforces_tor_and_cover() && !local.enforces_prompt_rewriting()
            && !local.allows_cloud_integrations() && !local.allows_boundless_attribution());
        assert!(local.allows_route(DoorRoute::Local) && !local.allows_route(DoorRoute::Zkapi) && local.route_refusal(DoorRoute::Near).is_some());

        let anon = SecurityProfile::AnonCloud;
        assert!(!anon.allows_near() && !anon.allows_token_inference() && anon.allows_zkapi()
            && anon.allows_any_cloud() && !anon.allows_network_serving()
            && anon.enforces_tor_and_cover() && anon.enforces_prompt_rewriting()
            && !anon.allows_cloud_integrations() && !anon.allows_boundless_attribution());
        assert!(anon.allows_route(DoorRoute::Local) && anon.allows_route(DoorRoute::Zkapi));
        for blocked in [
            DoorRoute::Near, DoorRoute::Venice, DoorRoute::Tempo, DoorRoute::Surplus,
            DoorRoute::PrimeInference, DoorRoute::OpenRouter, DoorRoute::Engy,
            DoorRoute::DeepInfra, DoorRoute::AkashMl, DoorRoute::Chutes,
            DoorRoute::OrbioIncognito, DoorRoute::OrbioGateway,
            DoorRoute::OpenGradientPrivate, DoorRoute::OpenGradientVerified, DoorRoute::Phala,
        ] {
            assert!(!local.allows_route(blocked) && local.route_refusal(blocked).is_some(), "LocalOnly must block {blocked:?}");
            assert!(!anon.allows_route(blocked) && anon.route_refusal(blocked).is_some(), "AnonCloud must block {blocked:?}");
        }
        assert!(!DoorRoute::OrbioIncognito.rewords() && DoorRoute::OrbioGateway.rewords() && DoorRoute::Phala.rewords());

        let cloud = SecurityProfile::PrivateCloud;
        assert!(cloud.allows_near() && cloud.allows_token_inference() && cloud.allows_zkapi()
            && cloud.allows_any_cloud() && cloud.allows_network_serving()
            && !cloud.enforces_tor_and_cover() && !cloud.enforces_prompt_rewriting()
            && cloud.allows_cloud_integrations() && cloud.allows_boundless_attribution());
        for route in DoorRoute::ALL {
            assert!(cloud.allows_route(route) && cloud.route_refusal(route).is_none());
        }
    }

    #[test]
    fn platform_titles_follow_contract() {
        assert_eq!(SecurityProfile::LocalOnly.title_for_platform(PlatformKind::Windows), "Local PC only");
        assert_eq!(SecurityProfile::LocalOnly.title_for_platform(PlatformKind::Macos), "Local Mac only");
        assert_eq!(SecurityProfile::AnonCloud.title_for_platform(PlatformKind::Windows), "zkAPI only");
        assert_eq!(SecurityProfile::PrivateCloud.title_for_platform(PlatformKind::Windows), "Cloud allowed");
    }
}
