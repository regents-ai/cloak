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
    #[serde(alias = "boundless_x402")]
    BoundlessX402,
    #[serde(alias = "boundless_key")]
    BoundlessKey,
    Zkapi,
    PrimeInference,
    OpenRouter,
    Engy,
    DeepInfra,
    AkashMl,
    Malibu,
    Antseed,
    Chutes,
    OrbioIncognito,
    OrbioGateway,
    OpenGradientPrivate,
    OpenGradientVerified,
    Phala,
    Pearl,
    Blackthorn,
    Gray,
    Dolphin,
    Fireworks,
    Lutheos,
    Morph,
    Fluence,
    #[serde(rename = "offrouter", alias = "offRouter", alias = "off_router")]
    OffRouter,
}

type RouteMeta = (
    &'static str, // as_str
    &'static str, // provider_name
    &'static str, // short_title
    &'static str, // title
    &'static str, // display_name
    &'static str, // destination_host
    bool,         // rewords
    &'static str, // spending label
    &'static str, // spending detail
);

const LOCAL_PROVIDER: (&str, &str) = match PlatformKind::current() {
    PlatformKind::Windows => ("On this PC", "On this PC (Local · $0)"),
    PlatformKind::Macos => ("On this Mac", "On this Mac (Local · $0)"),
    PlatformKind::Linux => ("On this device", "On this device (Local · $0)"),
};

impl DoorRoute {
    pub const ALL: [Self; 30] = [
        Self::Local, Self::Near, Self::Venice, Self::Tempo, Self::Surplus,
        Self::BoundlessX402, Self::BoundlessKey, Self::Zkapi,
        Self::PrimeInference, Self::OpenRouter, Self::Engy, Self::DeepInfra, Self::AkashMl, Self::Malibu, Self::Antseed, Self::Chutes,
        Self::OrbioIncognito, Self::OrbioGateway,
        Self::OpenGradientPrivate, Self::OpenGradientVerified, Self::Phala, Self::Pearl,
        Self::Blackthorn, Self::Gray, Self::Dolphin, Self::Fireworks, Self::Lutheos, Self::Morph,
        Self::Fluence, Self::OffRouter,
    ];

    /// Parses any canonical route slug (`as_str`) or documented CLI alias into a [`DoorRoute`].
    pub fn from_cli_slug(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('-', "_");
        if let Some(found) = Self::ALL.into_iter().find(|r| r.as_str() == norm) {
            return Some(found);
        }
        match norm.as_str() {
            "boundless" => Some(Self::Tempo),
            "boundlessx402" => Some(Self::BoundlessX402),
            "boundlesskey" => Some(Self::BoundlessKey),
            "prime" => Some(Self::PrimeInference),
            "open_router" => Some(Self::OpenRouter),
            "deep_infra" => Some(Self::DeepInfra),
            "akash" | "akash_ml" => Some(Self::AkashMl),
            "orbio" => Some(Self::OrbioIncognito),
            "opengradient" => Some(Self::OpenGradientPrivate),
            "arcium" | "arcium_blackthorn" => Some(Self::Blackthorn),
            "gray_ai" | "grayai" | "megaeth_gray" => Some(Self::Gray),
            "dphn" | "dolphin_network" | "dolphin_ai" => Some(Self::Dolphin),
            "fireworks_ai" | "fireworksai" => Some(Self::Fireworks),
            "lutheos_ai" | "lutheosai" => Some(Self::Lutheos),
            "morphllm" | "morph_llm" | "morph_ai" => Some(Self::Morph),
            "fluence_inference" | "fluence_ai" | "fluenceai" => Some(Self::Fluence),
            "off_router" => Some(Self::OffRouter),
            _ => None,
        }
    }

    const fn meta(self) -> RouteMeta {
        match self {
            Self::Local => (
                "local", LOCAL_PROVIDER.0, LOCAL_PROVIDER.0, LOCAL_PROVIDER.1, "Local AI", "This PC", false,
                "None", "Answered on this PC.",
            ),
            Self::Near => (
                "near", "NEAR", "NEAR (E2EE v4)", "NEAR · Hardware TEE (E2EE v4)", "NEAR TEE", "cloud-api.near.ai", false,
                "NEAR key", "Billed to your NEAR AI account.",
            ),
            Self::Venice => (
                "venice", "Venice", "Venice", "Venice · Base USDC / Key", "Direct Venice", "api.venice.ai", true,
                "Venice key", "Billed to your Venice key.",
            ),
            Self::Tempo => (
                "tempo", "Boundless", "Boundless", "Boundless · Tempo USDC.e", "Boundless Tempo", "api.boundless.computer", true,
                "Tempo wallet", "Paid per message in USDC.e from your Tempo wallet.",
            ),
            Self::Surplus => (
                "surplus", "Surplus", "Surplus", "Surplus · x402 Base USDC", "Surplus", "api.surplusintelligence.ai", true,
                "Surplus Base USDC", "Paid per message in USDC on Base from your isolated Surplus wallet (or Surplus API key).",
            ),
            Self::BoundlessX402 => (
                "boundless_x402", "Boundless", "Boundless x402", "Boundless · x402 Base USDC", "Boundless x402",
                "api.inference.boundless.network", true,
                "Boundless Base USDC",
                "Paid per request from your dedicated Boundless Base wallet. Payments are public on Base.",
            ),
            Self::BoundlessKey => (
                "boundless_key", "Boundless", "Boundless API key", "Boundless · API key", "Boundless API",
                "api.inference.boundless.network", true,
                "Boundless API key",
                "Uses prepaid Boundless credits. Boundless can link requests to your account.",
            ),
            Self::Zkapi => (
                "zkapi", "zkAPI", "zkAPI", "zkAPI · Unlinkable ETH", "zkAPI", "zkapi.regents.sh", true,
                "zkAPI deposit", "Each message uses a fresh one-time key from your zkAPI deposit.",
            ),
            Self::PrimeInference => (
                "prime_inference", "Prime Inference", "Prime", "Prime Inference · API Key", "Prime Inference", "api.pinference.ai", true,
                "Prime API key", "Billed to your Prime Intellect account. Cloak-side local spending cap only.",
            ),
            Self::OpenRouter => (
                "openrouter", "OpenRouter", "OpenRouter", "OpenRouter · API Key / PKCE", "OpenRouter", "openrouter.ai", true,
                "OpenRouter key", "Billed to your OpenRouter account (Cloak-side cap + key cap inspection).",
            ),
            Self::Engy => (
                "engy", "Engy", "Engy (SN53)", "Engy SN53 · Direct ZDR / TOPLOC", "Engy (SN53)", "api.engy.ai", true,
                "Engy API key", "Billed to your Engy account credits (no TAO wallet required).",
            ),
            Self::DeepInfra => (
                "deepinfra", "DeepInfra", "DeepInfra", "DeepInfra · Direct Open-Model Key", "DeepInfra", "api.deepinfra.com", true,
                "DeepInfra API key", "Billed directly to your DeepInfra account.",
            ),
            Self::AkashMl => (
                "akashml", "AkashML", "AkashML", "AkashML · Managed Direct Key", "AkashML", "api.akashml.com", true,
                "AkashML API key", "Billed to your managed AkashML credits (no AKT wallet required).",
            ),
            Self::Dolphin => (
                "dolphin", "Dolphin", "Dolphin", "Dolphin · Decentralized Inference Pool", "Dolphin", "lighthouse.dphn.ai", true,
                "Dolphin API key", "Prepaid Dolphin USD credits at app.dphn.ai (HTTP 402 when exhausted).",
            ),
            Self::Fireworks => (
                "fireworks", "Fireworks", "Fireworks", "Fireworks · Audited Serverless ZDR", "Fireworks", "api.fireworks.ai", true,
                "Fireworks API key", "Prepaid Fireworks USD credits at app.fireworks.ai (default serverless ZDR; Trail of Bits assessed).",
            ),
            Self::Lutheos => (
                "lutheos", "Lutheos", "Lutheos", "Lutheos · Normal & Abliterated ZDR",
                "Lutheos", "lutheos.com", true,
                "Lutheos API key",
                "Prepaid Lutheos USD credits (crypto top-ups from $1 or 30-day plans; contract ZDR across GPU partners).",
            ),
            Self::Morph => (
                "morph", "Morph", "Morph", "Morph · Fast Open Models & Uncensored",
                "Morph", "api.morphllm.com", true,
                "Morph API key",
                "Prepaid Morph USD credits, Ultra plan, or Base USDC top-ups at morphllm.com.",
            ),
            Self::Fluence => (
                "fluence", "Fluence Inference", "Fluence", "Fluence Inference · Required ZDR",
                "Fluence Inference", "api.fluence.cloud", true,
                "Fluence API key",
                "Fluence charges your account. Zero retention is required.",
            ),
            Self::OffRouter => (
                "offrouter", "OffRouter", "OffRouter", "OffRouter · Prepaid Chat Key",
                "OffRouter", "offrouter.org", true,
                "OffRouter prepaid key",
                "OffRouter charges your prepaid key. Retention varies by host.",
            ),
            Self::Malibu => (
                "malibu", "Malibu", "Malibu", "Malibu · Apple Silicon Pool", "Malibu", "api.malibu.tech", true,
                "Malibu API key", "1M free tokens/day on GLM 5.3 Flash Uncensored via Malibu API key (no wallet required).",
            ),
            Self::Antseed => (
                "antseed",
                "Antseed",
                "Antseed (P2P)",
                "Antseed · Local P2P Buyer (127.0.0.1:8377)",
                "Antseed P2P",
                "127.0.0.1:8377",
                true,
                "Antseed Base USDC deposit",
                concat!(
                    "Paid per token from your Antseed Base USDC buyer deposit via local proxy (127.0.0.1:8377). ",
                    "Serving peer reads prompt plaintext."
                ),
            ),
            Self::Chutes => (
                "chutes", "Chutes", "Chutes (SN64)", "Chutes SN64 · Standard HTTPS", "Chutes (SN64)", "llm.chutes.ai", true,
                "Chutes API key", "Billed to your Chutes account (gateway sees billing & routing metadata).",
            ),
            Self::OrbioIncognito => (
                "orbio_incognito", "Orbio Incognito", "Orbio (Incognito)", "Orbio Incognito · Attested Private Text",
                "Orbio Incognito", "api.orbio.so", false,
                "Orbio account", "Billed to your Orbio balance (Cloak local cap; attested encrypted private text).",
            ),
            Self::OrbioGateway => (
                "orbio_gateway", "Orbio Gateway", "Orbio", "Orbio Gateway · Standard Cloud (OAuth)",
                "Orbio Gateway", "api.orbio.so", true,
                "Orbio account", "Billed to your Orbio balance (standard gateway; plaintext seen by gateway & serving host).",
            ),
            Self::OpenGradientPrivate => (
                "opengradient_private", "OpenGradient Private", "OpenGradient (OHTTP)", "OpenGradient Private · Confidential OHTTP",
                "OpenGradient Private (OHTTP)", "chat-api.memchat.io", true,
                "OpenGradient account", "Billed to your OpenGradient account via OHTTP relay (no user wallet).",
            ),
            Self::OpenGradientVerified => (
                "opengradient_verified", "OpenGradient Verified", "OpenGradient ($OPG)", "OpenGradient Verified · Direct $OPG x402",
                "OpenGradient Verified ($OPG)", "ogevmdevnet.opengradient.ai (Registry TEE)", true,
                "OpenGradient Base $OPG", "Paid per message in $OPG on Base via Permit2 x402 from your isolated OpenGradient wallet.",
            ),
            Self::Phala => (
                "phala", "Phala", "Phala", "Phala · Hardware TEE", "Phala", "inference.phala.com", true,
                "Phala key", "Billed to your Phala account balance.",
            ),
            Self::Pearl => (
                "pearl", "Pearl", "Pearl", "Pearl Inference Platform · Prepaid USD Key", "Pearl Inference", "inference.pearlresearch.ai", true,
                "Pearl prepaid USD key", "Billed to your Pearl prepaid USD credit balance (hard 402 when exhausted; Cloak local spend cap).",
            ),
            Self::Blackthorn => (
                "blackthorn", "Arcium Blackthorn", "Blackthorn",
                "Arcium Blackthorn · Direct CVM & GPU-CC", "Arcium Blackthorn", "bt-api.arcium.com", false,
                "Blackthorn API key",
                "Billed to Arcium Blackthorn credits via Direct CVM API or local sealing bridge (hard HTTP 402).",
            ),
            Self::Gray => (
                "gray",
                "MegaETH Gray.ai",
                "Gray.ai",
                "MegaETH Gray.ai · Confidential TEE Market",
                "MegaETH Gray.ai",
                "api.gray.ai",
                true,
                "Gray API key (gCREDIT)",
                "Prepaid gCREDIT on MegaETH chain 4326 (1 gCREDIT = $1.00 USD; failed turns never charged).",
            ),
        }
    }

    pub const fn is_cloud(self) -> bool { !matches!(self, Self::Local) }
    pub const fn provider_name(self) -> &'static str { self.meta().1 }
    pub const fn short_title(self) -> &'static str { self.meta().2 }
    pub const fn title(self) -> &'static str { self.meta().3 }
    pub const fn rewords(self) -> bool { self.meta().6 }
    pub const fn uses_spend_ledger(self) -> bool { !matches!(self, Self::Local) }
    pub const fn as_str(self) -> &'static str { self.meta().0 }
    pub const fn display_name(self) -> &'static str { self.meta().4 }
    pub const fn destination_host(self) -> &'static str { self.meta().5 }

    pub const fn spending(self, venice: crate::state::VenicePays) -> (&'static str, &'static str) {
        if matches!(self, Self::Venice) && matches!(venice, crate::state::VenicePays::Wallet) {
            return ("Venice wallet", "Paid per message in USDC from your Venice wallet on Base.");
        }
        let m = self.meta();
        (m.7, m.8)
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
            | DoorRoute::BoundlessX402 | DoorRoute::BoundlessKey
            | DoorRoute::PrimeInference | DoorRoute::OpenRouter
            | DoorRoute::Engy | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Malibu | DoorRoute::Antseed | DoorRoute::Chutes
            | DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway
            | DoorRoute::OpenGradientPrivate
            | DoorRoute::OpenGradientVerified
            | DoorRoute::Phala
            | DoorRoute::Pearl
            | DoorRoute::Blackthorn
            | DoorRoute::Gray
            | DoorRoute::Dolphin
            | DoorRoute::Fireworks
            | DoorRoute::Lutheos
            | DoorRoute::Morph
            | DoorRoute::Fluence
            | DoorRoute::OffRouter => {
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
        if lower.contains("zkapi") || lower.contains("anon inference") || lower.contains("anon-only") { Self::AnonCloud } else { Self::PrivateCloud }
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
                    "{action} uses peer-to-peer networking and requires Connections set to Normal Web (blocked in '{}').",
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
/// `LocalOnly` enforces strict zero external egress everywhere (local imports remain allowed),
/// and `AnonCloud` blocks direct HTTPS egress so traffic stays Tor-only. Only `PrivateCloud`
/// (`Normal Web`) with `offline_session_enforced == false` allows direct HTTPS provisioning.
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
    if matches!(profile, SecurityProfile::LocalOnly) {
        return Err(format!(
            "{action} isn't available in Local only mode. Switch Connections to Normal Web to download, or import a local file instead."
        ));
    }
    if matches!(profile, SecurityProfile::AnonCloud) {
        return Err(format!(
            "{action} is paused in Anon only mode. Switch Connections to Normal Web to download, or import a local file."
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
            } else if any_direct && provisioning_active {
                (NetworkPolicyVerdict::AuthorizedProvisioning, None)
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
        // LocalOnly strictly flags ANY external activity even if provisioning_active is true
        let (v, msg) = evaluate_network_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 4096, true, true, Some("cloak -> huggingface.co:443"), Some("cloak -> huggingface.co:443"), true, false);
        assert_eq!(v, NetworkPolicyVerdict::LocalOnlyLeak);
        assert!(v.is_anomaly() && msg.is_some());
        // PrivateCloud permits explicit user-initiated model/data provisioning cleanly
        let (v, msg) = evaluate_network_policy_verdict(SecurityProfile::PrivateCloud, "off", 0, 4096, true, true, Some("cloak -> huggingface.co:443"), Some("cloak -> huggingface.co:443"), true, false);
        assert_eq!(v, NetworkPolicyVerdict::AuthorizedProvisioning);
        assert!(!v.is_anomaly() && msg.is_none());
        // Strict Offline Session flags ANY external traffic even if provisioning_active is true
        let (v, msg) = evaluate_network_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 128, true, true, Some("cloak -> 1.1.1.1:443"), Some("cloak -> 1.1.1.1:443"), true, true);
        assert_eq!(v, NetworkPolicyVerdict::OfflineSessionLeak);
        assert!(v.is_anomaly() && msg.is_some());
        // LocalOnly, AnonCloud, and Offline Session all block direct HTTPS provisioning; PrivateCloud allows it
        assert!(check_provisioning_allowed(SecurityProfile::LocalOnly, false, "Hugging Face lookup").is_err());
        assert!(check_provisioning_allowed(SecurityProfile::LocalOnly, true, "Hugging Face lookup").is_err());
        assert!(check_provisioning_allowed(SecurityProfile::PrivateCloud, false, "Hugging Face lookup").is_ok());
        assert!(check_provisioning_allowed(SecurityProfile::PrivateCloud, true, "Hugging Face lookup").is_err());
        assert!(check_provisioning_allowed(SecurityProfile::AnonCloud, false, "Hugging Face lookup").is_err());
        // AUTH-01 model transfer policy matrix
        assert!(check_model_transfer_allowed(SecurityProfile::LocalOnly, true, ModelTransferSource::LocalImport, "Inspect").is_ok());
        assert!(check_model_transfer_allowed(SecurityProfile::LocalOnly, false, ModelTransferSource::HttpsProvisioning, "Download").is_err());
        assert!(check_model_transfer_allowed(SecurityProfile::PrivateCloud, false, ModelTransferSource::HttpsProvisioning, "Download").is_ok());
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
            DoorRoute::Near, DoorRoute::Venice, DoorRoute::Tempo, DoorRoute::Surplus, DoorRoute::BoundlessX402,
            DoorRoute::PrimeInference, DoorRoute::OpenRouter, DoorRoute::Engy,
            DoorRoute::DeepInfra, DoorRoute::AkashMl, DoorRoute::Malibu, DoorRoute::Antseed, DoorRoute::Chutes,
            DoorRoute::OrbioIncognito, DoorRoute::OrbioGateway,
            DoorRoute::OpenGradientPrivate, DoorRoute::OpenGradientVerified, DoorRoute::Phala,
            DoorRoute::Pearl, DoorRoute::Blackthorn, DoorRoute::Gray,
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

    #[test]
    fn from_cli_slug_covers_all_routes_and_aliases() {
        for route in DoorRoute::ALL {
            assert_eq!(DoorRoute::from_cli_slug(route.as_str()), Some(route), "missing canonical slug {}", route.as_str());
            assert_eq!(DoorRoute::from_cli_slug(&route.as_str().replace('_', "-")), Some(route), "missing hyphenated slug for {:?}", route);
        }
        assert_eq!(DoorRoute::from_cli_slug("boundless"), Some(DoorRoute::Tempo));
        assert_eq!(DoorRoute::from_cli_slug("SURPLUS"), Some(DoorRoute::Surplus));
        assert_eq!(DoorRoute::from_cli_slug("boundless-x402"), Some(DoorRoute::BoundlessX402));
        assert_eq!(serde_json::to_string(&DoorRoute::BoundlessX402).unwrap(), "\"boundlessX402\"");
        assert_eq!(DoorRoute::from_cli_slug("prime"), Some(DoorRoute::PrimeInference));
        assert_eq!(DoorRoute::from_cli_slug("akash"), Some(DoorRoute::AkashMl));
        assert_eq!(DoorRoute::from_cli_slug("openrouter"), Some(DoorRoute::OpenRouter));
        assert_eq!(DoorRoute::from_cli_slug("orbio"), Some(DoorRoute::OrbioIncognito));
        assert_eq!(DoorRoute::from_cli_slug("opengradient"), Some(DoorRoute::OpenGradientPrivate));
        assert_eq!(DoorRoute::from_cli_slug("not-a-route"), None);
    }
}
