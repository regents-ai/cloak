//! Cloud & Credits route schemas resolved strictly by stable ID from the bundled registry.

use super::state::{BoundlessMethod, CloudUiState, OpenGradientTab, OrbioModeTab};
pub use cloak_core::blackthorn::BLACKTHORN_PINNED_MPC_PARTIES;
use cloak_core::hyperv_guest::zkapi_supported_on_platform;
use cloak_core::provider_catalog::{CatalogModelEntry, SignedCatalog};
use cloak_core::provider_registry::{
    AccountLinkage, CancellationSemantics, EvaluatedPrivacyTaxonomy, EvaluatedProviderMode,
    ExecutionLocation, ModelStyleTag, PlaintextAccess, PrivacyTagMeta, ProviderDefinition,
    ProviderRegistry, RuntimePrivacyContext, TorSupportPolicy, VerificationStatus,
};
use cloak_core::security_profile::{DoorRoute, PlatformKind, SecurityProfile};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloudTab {
    Overview,
    Wallets,
    Provider(CloudProviderKey),
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloudProviderKey {
    Zkapi,
    Near,
    Phala,
    Orbio,
    OpenGradient,
    Venice,
    Surplus,
    Pearl,
    Boundless,
    PrimeInference,
    OpenRouter,
    Engy,
    DeepInfra,
    AkashMl,
    Malibu,
    Antseed,
    Chutes,
    Blackthorn,
    Gray,
    Dolphin,
    Fireworks,
    Lutheos,
    Morph,
    Fluence,
    OffRouter,
}

const PROVIDER_META: &[(&str, &str, &str)] = &[
    (
        "zkapi",
        "zkAPI",
        "Unlinkable one-time ETH tickets over Tor via macOS Sealed VM.",
    ),
    (
        "near",
        "NEAR AI",
        "Whole-body E2EE v4 with hardware TDX/GPU attestation & Ed25519 receipts.",
    ),
    (
        "phala",
        "Phala",
        "Hardware-attested ACI gateway with signed per-reply receipts & ZDR.",
    ),
    (
        "orbio",
        "Orbio",
        "Rotating OAuth PKCE serving Attested Incognito TEE & 737-Model Gateway.",
    ),
    (
        "opengradient",
        "OpenGradient",
        "Oblivious HTTP relay (OHTTP) & Base $OPG Permit2 x402 with RSA-PSS.",
    ),
    (
        "venice",
        "Venice",
        "Venice Account DIEM/USD credits or Base USDC x402 with contract ZDR.",
    ),
    (
        "surplus",
        "Surplus",
        "Base USDC Permit2 x402 & strict :zdr multi-provider inference router.",
    ),
    ("pearl", "Pearl", crate::state::PEARL_DESCRIPTION),
    (
        "tempo",
        "Boundless",
        "Base USDC per request, Tempo USDC.e channel, or Boundless API key.",
    ),
    (
        "prime_inference",
        "Prime",
        "Direct Prime Hosted models and optional Prime Gateway routing.",
    ),
    (
        "openrouter",
        "OpenRouter",
        "Multi-model router with OAuth PKCE, pinned ZDR, & Tempo MPP credits.",
    ),
    (
        "engy",
        "Engy (SN53)",
        "Bittensor SN53 direct API with Certified ZDR (HTTP 503) & region pinning.",
    ),
    (
        "deepinfra",
        "DeepInfra",
        "Direct open-model API with transparent third-party retention notice.",
    ),
    (
        "akashml",
        "AkashML",
        "Managed AkashML credits with honest 30-day error-log notice.",
    ),
    (
        "malibu",
        "Malibu",
        "Apple Silicon MLX inference pool with coding-agent routing.",
    ),
    ("antseed", "Antseed", crate::state::ANTSEED_DESCRIPTION),
    (
        "chutes",
        "Chutes (SN64)",
        "Bittensor SN64 Standard HTTPS; ML-KEM-768 E2EE stops cleanly until wired.",
    ),
    (
        "blackthorn",
        "Blackthorn",
        "Direct CVM (Intel TDX + Blackwell B300) or local GPU-CC sealing bridge. Arcium bills your account.",
    ),
    (
        "gray",
        "Gray.ai",
        "Model hosts can read prompts and set their own retention terms. Receipt IDs are unverified.",
    ),
    (
        "dolphin",
        "Dolphin",
        "Decentralized Lighthouse GPU pool with server-side logprobs checks and OpenRouter ZDR fallback.",
    ),
    (
        "fireworks",
        "Fireworks",
        "Serverless open-weight inference with Trail of Bits ZDR assessment; third-party Nexus models blocked.",
    ),
    (
        "lutheos",
        "Lutheos",
        "Abliterated and standard open-weight models (DeepSeek, Qwen, GLM, Kimi) with contract ZDR.",
    ),
    (
        "morph",
        "Morph",
        "Fast open-weight coding models and organization-approved uncensored/abliterated models.",
    ),
    (
        "fluence",
        "Fluence",
        "Chat and coding with zero retention required.",
    ),
    (
        "offrouter",
        "OffRouter",
        "Prepaid chat. OffRouter can read your messages.",
    ),
];

impl CloudProviderKey {
    pub const ALL: &'static [Self] = &[
        Self::Zkapi,
        Self::Near,
        Self::Phala,
        Self::Orbio,
        Self::OpenGradient,
        Self::Venice,
        Self::Surplus,
        Self::Pearl,
        Self::Boundless,
        Self::PrimeInference,
        Self::OpenRouter,
        Self::Engy,
        Self::DeepInfra,
        Self::AkashMl,
        Self::Malibu,
        Self::Antseed,
        Self::Chutes,
        Self::Blackthorn,
        Self::Gray,
        Self::Dolphin,
        Self::Fireworks,
        Self::Lutheos,
        Self::Morph,
        Self::Fluence,
        Self::OffRouter,
    ];

    pub const fn id(self) -> &'static str {
        PROVIDER_META[self as usize].0
    }
    pub const fn short_label(self) -> &'static str {
        PROVIDER_META[self as usize].1
    }
    pub const fn subtitle(self) -> &'static str {
        PROVIDER_META[self as usize].2
    }
    pub const fn catalog_ids(self) -> &'static [&'static str] {
        match self {
            Self::Orbio => &["orbio_incognito", "orbio_gateway"],
            Self::OpenGradient => &["opengradient_private", "opengradient_verified"],
            Self::Boundless => &["tempo", "boundless_x402", "boundless_key"],
            _ => std::slice::from_ref(&PROVIDER_META[self as usize].0),
        }
    }
    /// Stable active catalog `route_id` for this provider group (never positional indexing).
    pub const fn active_route_id(self, ui: &CloudUiState) -> &'static str {
        match self {
            Self::Boundless => ui.boundless_method.route_id(),
            Self::Orbio => match ui.orbio_mode {
                OrbioModeTab::Incognito => "orbio_incognito",
                OrbioModeTab::Gateway => "orbio_gateway",
            },
            Self::OpenGradient => match ui.og_mode {
                OpenGradientTab::PrivateOhttp => "opengradient_private",
                OpenGradientTab::VerifiedX402 => "opengradient_verified",
            },
            _ => self.catalog_ids()[0],
        }
    }

    pub(super) fn value_card(self, ui: &CloudUiState) -> Option<cloak_ui_kit::IntegrationCard> {
        let id = match self {
            Self::Antseed => "antseed_buyer",
            _ => self.active_route_id(ui),
        };
        cloak_ui_kit::IntegrationCard::find(id)
    }

    pub const fn door_routes(self) -> &'static [DoorRoute] {
        match self {
            Self::Zkapi => &[DoorRoute::Zkapi],
            Self::Near => &[DoorRoute::Near],
            Self::Phala => &[DoorRoute::Phala],
            Self::Orbio => &[DoorRoute::OrbioIncognito, DoorRoute::OrbioGateway],
            Self::OpenGradient => &[
                DoorRoute::OpenGradientPrivate,
                DoorRoute::OpenGradientVerified,
            ],
            Self::Venice => &[DoorRoute::Venice],
            Self::Surplus => &[DoorRoute::Surplus],
            Self::Pearl => &[DoorRoute::Pearl],
            Self::Boundless => &[
                DoorRoute::BoundlessX402,
                DoorRoute::Tempo,
                DoorRoute::BoundlessKey,
            ],
            Self::PrimeInference => &[DoorRoute::PrimeInference],
            Self::OpenRouter => &[DoorRoute::OpenRouter],
            Self::Engy => &[DoorRoute::Engy],
            Self::DeepInfra => &[DoorRoute::DeepInfra],
            Self::AkashMl => &[DoorRoute::AkashMl],
            Self::Malibu => &[DoorRoute::Malibu],
            Self::Antseed => &[DoorRoute::Antseed],
            Self::Chutes => &[DoorRoute::Chutes],
            Self::Blackthorn => &[DoorRoute::Blackthorn],
            Self::Gray => &[DoorRoute::Gray],
            Self::Dolphin => &[DoorRoute::Dolphin],
            Self::Fireworks => &[DoorRoute::Fireworks],
            Self::Lutheos => &[DoorRoute::Lutheos],
            Self::Morph => &[DoorRoute::Morph],
            Self::Fluence => &[DoorRoute::Fluence],
            Self::OffRouter => &[DoorRoute::OffRouter],
        }
    }

    pub const fn active_door_route(self, ui: &CloudUiState) -> DoorRoute {
        match self {
            Self::Boundless => match ui.boundless_method {
                BoundlessMethod::Base => DoorRoute::BoundlessX402,
                BoundlessMethod::Tempo => DoorRoute::Tempo,
                BoundlessMethod::ApiKey => DoorRoute::BoundlessKey,
            },
            Self::Orbio => match ui.orbio_mode {
                OrbioModeTab::Incognito => DoorRoute::OrbioIncognito,
                OrbioModeTab::Gateway => DoorRoute::OrbioGateway,
            },
            Self::OpenGradient => match ui.og_mode {
                OpenGradientTab::PrivateOhttp => DoorRoute::OpenGradientPrivate,
                OpenGradientTab::VerifiedX402 => DoorRoute::OpenGradientVerified,
            },
            _ => self.door_routes()[0],
        }
    }
}

#[derive(Debug, Clone)]
pub struct CloudProviderSchema {
    pub key: CloudProviderKey,
    pub display_name: String,
    pub subtitle: &'static str,
    pub route_defs: Vec<ProviderDefinition>,
    pub modes: Vec<EvaluatedProviderMode>,
    pub model_styles: Vec<ModelStyleTag>,
    pub models: Vec<CatalogModelEntry>,
    pub tor_ready: bool,
    pub platform_supported: bool,
    pub platform_note: Option<String>,
}

impl CloudProviderSchema {
    pub fn route_def_by_id(&self, route_id: &str) -> Option<&ProviderDefinition> {
        self.route_defs.iter().find(|d| d.id == route_id)
    }
}

pub fn is_cloud_tab_allowed(tab: CloudTab, profile: SecurityProfile, offline: bool) -> bool {
    if offline || profile == SecurityProfile::LocalOnly {
        return tab == CloudTab::Wallets;
    }
    match tab {
        CloudTab::Overview | CloudTab::Activity | CloudTab::Wallets => true,
        CloudTab::Provider(key) => {
            profile == SecurityProfile::PrivateCloud
                || (profile == SecurityProfile::AnonCloud && key == CloudProviderKey::Zkapi)
        }
    }
}

pub fn visible_cloud_tabs(profile: SecurityProfile, offline: bool) -> Vec<CloudTab> {
    if offline || profile == SecurityProfile::LocalOnly {
        return Vec::new();
    }
    let mut tabs = vec![CloudTab::Overview];
    tabs.extend(
        CloudProviderKey::ALL
            .iter()
            .copied()
            .filter(|&k| is_cloud_tab_allowed(CloudTab::Provider(k), profile, offline))
            .map(CloudTab::Provider),
    );
    tabs.push(CloudTab::Wallets);
    tabs.push(CloudTab::Activity);
    tabs
}

/// Builds all provider schemas strictly from `ProviderRegistry::bundled()` +
/// `SignedCatalog::bundled()` with zero synthetic provider definitions or fallbacks.
pub fn build_provider_schemas(
    ctx: &RuntimePrivacyContext,
    tax: &EvaluatedPrivacyTaxonomy,
    ui: &CloudUiState,
) -> Vec<CloudProviderSchema> {
    let (reg, catalog, platform) = (
        ProviderRegistry::bundled(),
        SignedCatalog::bundled(),
        PlatformKind::current(),
    );
    CloudProviderKey::ALL
        .iter()
        .map(|&key| {
            let boundless_detail =
                key == CloudProviderKey::Boundless && ui.active_tab == CloudTab::Provider(key);
            let selected = [ui.boundless_method.route_id()];
            let cids = if boundless_detail {
                &selected[..]
            } else {
                key.catalog_ids()
            };
            let route_defs: Vec<_> = cids.iter().filter_map(|c| reg.get(c).cloned()).collect();
            let mut modes: Vec<_> = Vec::new();
            let mut model_styles: Vec<ModelStyleTag> = Vec::new();
            for p in tax.providers.iter().filter(|p| {
                p.provider_id == key.id()
                    || cids.contains(&p.provider_id.as_str())
                    || reg
                        .get(&p.provider_id)
                        .is_some_and(|d| key.catalog_ids().contains(&d.id.as_str()))
            }) {
                modes.extend(p.modes.iter().cloned());
                model_styles.extend(p.model_styles.iter().copied());
            }
            if model_styles.is_empty() {
                model_styles.push(ModelStyleTag::Normal);
            }
            model_styles.sort();
            model_styles.dedup();
            if modes.is_empty() && !route_defs.is_empty() {
                modes = reg.evaluated_modes_for(key.id(), ctx);
            }
            if boundless_detail {
                let mode = match ui.boundless_method {
                    BoundlessMethod::Base => "x402",
                    BoundlessMethod::Tempo => "mpp",
                    BoundlessMethod::ApiKey => "key",
                };
                modes.retain(|m| m.id == mode);
            }
            if key == CloudProviderKey::Boundless {
                for mode in &mut modes {
                    let caveat = match mode.id.as_str() {
                        "x402" => "Quotes share messages. Payments are public on Base.",
                        "mpp" => "Your Tempo wallet can link requests.",
                        "key" => "Requests are linked to your account.",
                        _ => continue,
                    };
                    mode.caveat = Some(format!("{caveat} Upstream retention varies by model."));
                }
            }
            let models = catalog
                .models
                .iter()
                .filter(|m| cids.contains(&m.provider_id.as_str()))
                .cloned()
                .collect();
            let caps = cloak_platform::PlatformCapabilities::current();
            let supported = !route_defs.is_empty()
                && if key == CloudProviderKey::Zkapi {
                    zkapi_supported_on_platform(platform) && caps.supports_zkapi_sealed_vm()
                } else {
                    route_defs
                        .iter()
                        .any(|d| d.supported_platforms.supports(platform))
                };
            let platform_note = if route_defs.is_empty() {
                Some(format!(
                    "Provider route '{}' is unconfigured or unavailable in the bundled registry.",
                    key.id()
                ))
            } else if key == CloudProviderKey::Zkapi {
                Some(if supported {
                    "macOS Sealed VM ready · Tor circuit required before dispatch.".into()
                } else {
                    "zkAPI Sealed VM currently requires macOS Apple Silicon \
                     (Windows Hyper-V / Linux KVM execution parity tracked separately)."
                        .into()
                })
            } else {
                None
            };
            let display_name = match key {
                CloudProviderKey::Orbio => "Orbio (Incognito + Gateway)".into(),
                CloudProviderKey::OpenGradient => "OpenGradient (OHTTP + $OPG x402)".into(),
                CloudProviderKey::Boundless => "Boundless (Tempo · Base x402 · API key)".into(),
                _ => route_defs
                    .first()
                    .map(|d| d.display_name.clone())
                    .unwrap_or_else(|| key.short_label().to_owned()),
            };
            CloudProviderSchema {
                tor_ready: ctx.tor_running,
                key,
                display_name,
                subtitle: key.subtitle(),
                route_defs,
                modes,
                model_styles,
                models,
                platform_supported: supported,
                platform_note,
            }
        })
        .collect()
}

pub fn tag_accent_hex(meta: &PrivacyTagMeta, dark: bool) -> u32 {
    let raw = if dark {
        &meta.dark_hex
    } else {
        &meta.light_hex
    };
    u32::from_str_radix(raw.trim_start_matches('#'), 16).unwrap_or(0x6B7280)
}

pub const fn execution_location_label(loc: ExecutionLocation) -> &'static str {
    match loc {
        ExecutionLocation::ThisDevice => "On this device",
        ExecutionLocation::ExternalLoopback => "Local loopback bridge / proxy",
        ExecutionLocation::DirectCloudHost => "Direct cloud model host",
        ExecutionLocation::RoutedGatewayAndHost => "Routed gateway + serving host",
    }
}

pub const fn account_linkage_label(acc: AccountLinkage) -> &'static str {
    match acc {
        AccountLinkage::None => "No account or wallet",
        AccountLinkage::UnlinkableZkTicket => "One-time unlinkable ZK ticket",
        AccountLinkage::SingleWallet => "Single self-custodial wallet",
        AccountLinkage::AccountApiKey => "Account-linked API key",
    }
}

pub const fn plaintext_access_label(pt: PlaintextAccess) -> &'static str {
    match pt {
        PlaintextAccess::DeviceOnly => "Device only",
        PlaintextAccess::EnclaveAfterAttestedE2ee => "Attested enclave / GPU CC after E2EE",
        PlaintextAccess::ServingHostOnly => "Serving model host over TLS",
        PlaintextAccess::GatewayAndServingHost => "Gateway / proxy and serving host",
        PlaintextAccess::RouterMemoryAndHost => "Router memory and serving host",
    }
}

pub const fn verification_status_label(v: VerificationStatus) -> &'static str {
    match v {
        VerificationStatus::LocalRuntime => "Local on-device runtime",
        VerificationStatus::HardwareAttestedVerified => "Hardware attestation verified locally",
        VerificationStatus::SignatureVerified => "Registry cryptographic signature verified",
        VerificationStatus::ProofReceivedUnverified => "Evidence received, unverified",
        VerificationStatus::None => "Standard TLS / no hardware attestation",
    }
}

pub const fn tor_support_label(t: TorSupportPolicy) -> &'static str {
    match t {
        TorSupportPolicy::NotApplicable => "Not applicable (local)",
        TorSupportPolicy::Required => "Required (blocks without Tor)",
        TorSupportPolicy::TestedSupported => "Supported over Tor",
        TorSupportPolicy::OptInExperimental => "Optional Tor routing",
        TorSupportPolicy::BlockedByProvider => "Blocked by provider",
    }
}

pub const fn cancellation_label(c: CancellationSemantics) -> &'static str {
    match c {
        CancellationSemantics::LocalImmediate => "Immediate local stop",
        CancellationSemantics::StreamAbortBestEffort => "Best-effort stream abort",
        CancellationSemantics::ProviderDependent => "Provider-dependent",
        CancellationSemantics::NonCancellableOnceAccepted => "Non-cancellable once accepted",
    }
}
