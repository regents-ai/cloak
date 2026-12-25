//! Canonical cloud-provider registry, 6-axis `PrivacyFactMatrix`, origin allowlists,
//! and fail-closed `SignedCatalogOverlay` invariants shared across all 4 Cloak paths.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use crate::hyperv_guest::zkapi_supported_on_platform;
use crate::security_profile::{DoorRoute, PlatformKind, SecurityProfile};

pub const BUNDLED_PROVIDER_CATALOG_JSON: &str = include_str!("../../../../reference/provider-catalog.v1.json");

/// Hard compiled origin allowlist — signed runtime overlays can NEVER widen this set.
pub const COMPILED_ALLOWED_ORIGINS: &[(&str, &[&str])] = &[
    ("local", &["http://127.0.0.1", "http://localhost"]), ("near", &["https://cloud-api.near.ai"]),
    ("venice", &["https://api.venice.ai"]), ("tempo", &["https://api.boundless.computer"]),
    ("boundless_key", &["https://api.inference.boundless.network"]),
    ("boundless_x402", &["https://api.inference.boundless.network"]),
    ("surplus", &["https://api.surplusintelligence.ai"]),
    ("zkapi", &["https://zkapi.regents.sh"]),
    ("prime_inference", &["https://api.pinference.ai"]), ("openrouter", &["https://openrouter.ai"]),
    ("engy", &["https://api.engy.ai"]), ("deepinfra", &["https://api.deepinfra.com"]),
    ("akashml", &["https://api.akashml.com"]),
    ("malibu", &["https://api.malibu.tech"]),
    ("antseed", &["http://127.0.0.1:8377", "http://localhost:8377"]),
    ("chutes", &["https://llm.chutes.ai"]),
    ("orbio_incognito", &["https://api.orbio.so", "https://www.orbio.so"]),
    ("orbio_gateway", &["https://api.orbio.so", "https://www.orbio.so"]),
    ("opengradient_private", &["https://chat-api.memchat.io", "https://chat-api.opengradient.ai", "https://ogevmdevnet.opengradient.ai", "https://chat.opengradient.ai", "https://www.dreamfort.ai"]),
    ("opengradient_verified", &["https://ogevmdevnet.opengradient.ai", "https://base-rpc.publicnode.com", "https://llm.opengradient.ai"]),
    ("phala", &["https://inference.phala.com"]),
    ("pearl", &["https://inference.pearlresearch.ai", "https://inference-eu.pearlresearch.ai"]),
    (
        "blackthorn",
        &[
            "http://127.0.0.1:8000",
            "http://localhost:8000",
            "https://bt-api.arcium.com",
        ],
    ),
    ("gray", &["https://api.gray.ai", "https://gray.ai"]),
    ("dolphin", &["https://lighthouse.dphn.ai", "https://api.dphn.ai"]),
    ("fireworks", &["https://api.fireworks.ai", "https://us.api.fireworks.ai"]),
    ("lutheos", &["https://lutheos.com"]),
    ("morph", &["https://api.morphllm.com", "https://www.morphllm.com"]),
    ("fluence", &["https://api.fluence.cloud"]),
    ("offrouter", &["https://offrouter.org"]),
];

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Local, Near, Venice, Tempo, Surplus, BoundlessX402, BoundlessKey, Zkapi,
    PrimeInference, OpenRouter, Engy, DeepInfra, AkashMl, Malibu, Antseed, Chutes,
    OrbioIncognito, OrbioGateway,
    OpenGradientPrivate, OpenGradientVerified, Phala, Pearl, Blackthorn, Gray, Dolphin, Fireworks,
    Lutheos, Morph, Fluence,
    #[serde(rename = "offrouter", alias = "off_router", alias = "offRouter")]
    OffRouter,
    #[serde(untagged)] Custom(String),
}

impl ProviderId {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "local", Self::Near => "near", Self::Venice => "venice", Self::Tempo => "tempo",
            Self::Surplus => "surplus",
            Self::BoundlessX402 => "boundless_x402",
            Self::BoundlessKey => "boundless_key",
            Self::Zkapi => "zkapi",
            Self::PrimeInference => "prime_inference",
            Self::OpenRouter => "openrouter", Self::Engy => "engy", Self::DeepInfra => "deepinfra",
            Self::AkashMl => "akashml", Self::Malibu => "malibu", Self::Antseed => "antseed", Self::Chutes => "chutes",
            Self::OrbioIncognito => "orbio_incognito", Self::OrbioGateway => "orbio_gateway",
            Self::OpenGradientPrivate => "opengradient_private",
            Self::OpenGradientVerified => "opengradient_verified", Self::Phala => "phala", Self::Pearl => "pearl",
            Self::Blackthorn => "blackthorn",
            Self::Gray => "gray",
            Self::Dolphin => "dolphin",
            Self::Fireworks => "fireworks",
            Self::Lutheos => "lutheos",
            Self::Morph => "morph",
            Self::Fluence => "fluence",
            Self::OffRouter => "offrouter",
            Self::Custom(s) => s.as_str(),
        }
    }
    pub fn from_route(route: DoorRoute) -> Self {
        match route {
            DoorRoute::Local => Self::Local, DoorRoute::Near => Self::Near, DoorRoute::Venice => Self::Venice,
            DoorRoute::Tempo => Self::Tempo, DoorRoute::Surplus => Self::Surplus,
            DoorRoute::BoundlessX402 => Self::BoundlessX402,
            DoorRoute::BoundlessKey => Self::BoundlessKey,
            DoorRoute::Zkapi => Self::Zkapi,
            DoorRoute::PrimeInference => Self::PrimeInference, DoorRoute::OpenRouter => Self::OpenRouter,
            DoorRoute::Engy => Self::Engy, DoorRoute::DeepInfra => Self::DeepInfra,
            DoorRoute::AkashMl => Self::AkashMl,
            DoorRoute::Malibu => Self::Malibu,
            DoorRoute::Antseed => Self::Antseed,
            DoorRoute::Chutes => Self::Chutes,
            DoorRoute::OrbioIncognito => Self::OrbioIncognito, DoorRoute::OrbioGateway => Self::OrbioGateway,
            DoorRoute::OpenGradientPrivate => Self::OpenGradientPrivate,
            DoorRoute::OpenGradientVerified => Self::OpenGradientVerified, DoorRoute::Phala => Self::Phala, DoorRoute::Pearl => Self::Pearl,
            DoorRoute::Blackthorn => Self::Blackthorn,
            DoorRoute::Gray => Self::Gray,
            DoorRoute::Dolphin => Self::Dolphin,
            DoorRoute::Fireworks => Self::Fireworks,
            DoorRoute::Lutheos => Self::Lutheos,
            DoorRoute::Morph => Self::Morph,
            DoorRoute::Fluence => Self::Fluence,
            DoorRoute::OffRouter => Self::OffRouter,
        }
    }
    pub fn door_route(&self) -> Option<DoorRoute> {
        Some(match self {
            Self::Local => DoorRoute::Local, Self::Near => DoorRoute::Near, Self::Venice => DoorRoute::Venice,
            Self::Tempo => DoorRoute::Tempo, Self::Surplus => DoorRoute::Surplus,
            Self::BoundlessX402 => DoorRoute::BoundlessX402,
            Self::BoundlessKey => DoorRoute::BoundlessKey,
            Self::Zkapi => DoorRoute::Zkapi,
            Self::PrimeInference => DoorRoute::PrimeInference, Self::OpenRouter => DoorRoute::OpenRouter,
            Self::Engy => DoorRoute::Engy, Self::DeepInfra => DoorRoute::DeepInfra,
            Self::AkashMl => DoorRoute::AkashMl,
            Self::Malibu => DoorRoute::Malibu,
            Self::Antseed => DoorRoute::Antseed,
            Self::Chutes => DoorRoute::Chutes,
            Self::OrbioIncognito => DoorRoute::OrbioIncognito, Self::OrbioGateway => DoorRoute::OrbioGateway,
            Self::OpenGradientPrivate => DoorRoute::OpenGradientPrivate,
            Self::OpenGradientVerified => DoorRoute::OpenGradientVerified, Self::Phala => DoorRoute::Phala, Self::Pearl => DoorRoute::Pearl,
            Self::Blackthorn => DoorRoute::Blackthorn,
            Self::Gray => DoorRoute::Gray,
            Self::Dolphin => DoorRoute::Dolphin,
            Self::Fireworks => DoorRoute::Fireworks,
            Self::Lutheos => DoorRoute::Lutheos,
            Self::Morph => DoorRoute::Morph,
            Self::Fluence => DoorRoute::Fluence,
            Self::OffRouter => DoorRoute::OffRouter,
            Self::Custom(_) => return None,
        })
    }
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Self::Local, "near" => Self::Near, "venice" => Self::Venice, "tempo" | "boundless" => Self::Tempo,
            "surplus" => Self::Surplus,
            "boundless_x402" | "boundless-x402" | "boundlessx402" => Self::BoundlessX402,
            "boundless_key" | "boundless-key" | "boundlesskey" => Self::BoundlessKey,
            "zkapi" => Self::Zkapi,
            "prime" | "prime_inference" | "primeinference" => Self::PrimeInference,
            "openrouter" => Self::OpenRouter, "engy" => Self::Engy, "deepinfra" => Self::DeepInfra,
            "akashml" => Self::AkashMl, "malibu" => Self::Malibu, "antseed" => Self::Antseed, "chutes" => Self::Chutes,
            "orbio_incognito" | "orbioincognito" => Self::OrbioIncognito,
            "orbio_gateway" | "orbiogateway" | "orbio" => Self::OrbioGateway,
            "opengradient" | "opengradient_private" | "opengradientprivate" | "og_ohttp" => Self::OpenGradientPrivate,
            "opengradient_verified" | "opengradientverified" | "og_x402" => Self::OpenGradientVerified, "phala" => Self::Phala,
            "pearl" | "pearl_inference" => Self::Pearl,
            "blackthorn" | "arcium" | "arcium_blackthorn" => Self::Blackthorn,
            "gray" | "gray_ai" | "grayai" | "megaeth_gray" => Self::Gray,
            "dolphin" | "dphn" | "dolphin_network" | "dolphin_ai" => Self::Dolphin,
            "fireworks" | "fireworks_ai" | "fireworks-ai" | "fireworksai" => Self::Fireworks,
            "lutheos" | "lutheos_ai" | "lutheos-ai" | "lutheosai" => Self::Lutheos,
            "morph" | "morphllm" | "morph-llm" | "morph_llm" | "morph_ai" => Self::Morph,
            "fluence" | "fluence_inference" | "fluence-inference" | "fluence_ai" | "fluenceai" => {
                Self::Fluence
            }
            "offrouter" | "off_router" | "off-router" => Self::OffRouter,
            other => Self::Custom(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProtocolFamily {
    LocalLoopback,
    OpenAiCompat,
    NearTeeE2ee,
    VeniceX402,
    TempoMpp,
    SurplusX402,
    BoundlessX402,
    ZkapiUnlinkable,
    ChutesAttestedE2ee,
    OrbioIncognitoV1,
    OpenGradientOhttp,
    OpenGradientX402,
    PhalaAciAttested,
    BlackthornGpuMpcE2ee,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ProviderAuthType { None, BearerApiKey, Wallet, KeyOrWallet, ZkTicket, OAuthPkceRotating }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum DiscoveryMode { Static, LiveOpenAiModels, OpenRouterCatalog, SignedCatalogOverlay, OrbioIncognitoCatalog }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum TorSupportPolicy { NotApplicable, Required, TestedSupported, OptInExperimental, BlockedByProvider }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum CancellationSemantics { LocalImmediate, StreamAbortBestEffort, ProviderDependent, NonCancellableOnceAccepted }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EndpointCapabilities {
    pub streaming: bool, pub tools: bool, pub structured_outputs: bool, pub vision: bool,
    pub prompt_caching: bool, pub zdr_parameter: bool, pub region_filter: bool, pub proof_parameter: bool, pub upstream_cancellation: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PlatformSupport { pub macos: bool, pub linux: bool, pub windows: bool }
impl PlatformSupport {
    pub const fn supports(self, platform: PlatformKind) -> bool {
        match platform { PlatformKind::Macos => self.macos, PlatformKind::Linux => self.linux, PlatformKind::Windows => self.windows }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ExecutionLocation { ThisDevice, ExternalLoopback, DirectCloudHost, RoutedGatewayAndHost }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum AccountLinkage { None, UnlinkableZkTicket, SingleWallet, AccountApiKey }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum RetentionPolicyKind {
    LocalOnly, ZeroRetentionVerified, ZeroRetentionContract,
    TransientWithErrorLogException { days: u16 }, SafetyRetentionPossible, ProviderStandard, Unknown,
}
impl RetentionPolicyKind {
    pub const fn strength_rank(self) -> u8 {
        match self { Self::LocalOnly => 6, Self::ZeroRetentionVerified => 5, Self::ZeroRetentionContract => 4,
            Self::TransientWithErrorLogException { .. } => 3, Self::SafetyRetentionPossible => 2, Self::ProviderStandard => 1, Self::Unknown => 0 }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RetentionPolicyRecord { pub kind: RetentionPolicyKind, pub policy_source: String, pub checked_at: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum PlaintextAccess { DeviceOnly, EnclaveAfterAttestedE2ee, ServingHostOnly, GatewayAndServingHost, RouterMemoryAndHost }
impl PlaintextAccess {
    pub const fn privacy_rank(self) -> u8 {
        match self { Self::DeviceOnly => 4, Self::EnclaveAfterAttestedE2ee => 3, Self::ServingHostOnly => 2, Self::GatewayAndServingHost => 1, Self::RouterMemoryAndHost => 0 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum VerificationStatus { LocalRuntime, HardwareAttestedVerified, SignatureVerified, ProofReceivedUnverified, None }
impl VerificationStatus {
    pub const fn assurance_rank(self) -> u8 {
        match self { Self::LocalRuntime => 4, Self::HardwareAttestedVerified => 3, Self::SignatureVerified => 2, Self::ProofReceivedUnverified => 1, Self::None => 0 }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum PaymentVisibility {
    FreeLocal, UnlinkableEthDeposit, OnchainWallet,
    AccountBilled { #[serde(default)] metering_delay_note: Option<String> },
}
/// 6 independent, dated, source-attributed privacy facts (never collapsed into one green pill).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrivacyFactMatrix {
    pub execution_location: ExecutionLocation, pub account_linkage: AccountLinkage,
    pub retention_policy: RetentionPolicyRecord, pub plaintext_access: PlaintextAccess,
    pub verification_status: VerificationStatus, pub payment_visibility: PaymentVisibility,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProviderDefinition {
    pub id: String, pub display_name: String, pub door_route: Option<DoorRoute>, pub protocol: ProtocolFamily,
    pub base_url: String, pub allowed_origins: Vec<String>, pub allowed_path_prefixes: Vec<String>,
    pub auth_type: ProviderAuthType, #[serde(default)] pub optional_headers: Vec<String>,
    pub model_discovery: DiscoveryMode, pub required_profile: SecurityProfile, pub tor_support: TorSupportPolicy,
    pub supports_live_models: bool, pub capabilities: EndpointCapabilities,
    pub cancellation_semantics: CancellationSemantics, pub supported_platforms: PlatformSupport,
    pub privacy_matrix: PrivacyFactMatrix,
}
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegistryError {
    #[error("unknown provider '{0}'")] UnknownProvider(String),
    #[error("URL '{0}' violates provider origin/path allowlist")] DisallowedUrl(String),
    #[error("catalog overlay attempted to widen origin allowlist for '{0}': '{1}'")] OriginWideningRejected(String, String),
    #[error("catalog overlay attempted to weaken privacy/security boundary for '{0}': {1}")] BoundaryWeakeningRejected(String, String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProviderOverlayEntry {
    pub id: String, pub display_name: Option<String>, pub allowed_origins: Option<Vec<String>>,
    pub required_profile: Option<SecurityProfile>, pub capabilities: Option<EndpointCapabilities>,
    pub privacy_matrix: Option<PrivacyFactMatrix>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SignedCatalogOverlay { pub catalog_revision: String, pub providers: Vec<ProviderOverlayEntry> }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum CloudPrivacyTag { Unlinkable, AnonNet, E2ee, Attested, Zdr, Standard }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrivacyTagMeta { pub id: CloudPrivacyTag, pub label: String, pub tooltip: String, pub light_hex: String, pub dark_hex: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProviderPrivacyModeSpec {
    pub id: String, pub label: String, #[serde(default)] pub base_enforced_tags: Vec<CloudPrivacyTag>, #[serde(default)] pub upstream_tags: Vec<CloudPrivacyTag>,
    #[serde(default)] pub tor_gate: String, #[serde(default)] pub toggle_gate: Option<String>, #[serde(default = "default_true_flag")] pub runnable_by_default: bool,
    #[serde(default)] pub non_privacy_badge: Option<String>, #[serde(default)] pub caveat: Option<String>,
}
const fn default_true_flag() -> bool { true }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelStyleTag {
    #[default]
    Normal,
    Abliterated,
}

impl ModelStyleTag {
    pub const ALL: [Self; 2] = [Self::Normal, Self::Abliterated];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Abliterated => "Abliterated",
        }
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Normal => "Standard open-weight or commercial models as published by their labs.",
            Self::Abliterated => {
                "Serves abliterated or uncensored model variants with reduced refusal directions."
            }
        }
    }

    pub const fn accent_hex(self, dark: bool) -> u32 {
        match (self, dark) {
            (Self::Normal, false) => 0x3B82F6,
            (Self::Normal, true) => 0x60A5FA,
            (Self::Abliterated, false) => 0xC026D3,
            (Self::Abliterated, true) => 0xE879F9,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ProviderTaxonomySpec {
    pub provider_id: String,
    #[serde(default)] pub catalog_ids: Vec<String>,
    #[serde(default)] pub model_styles: Vec<ModelStyleTag>,
    #[serde(default)] pub modes: Vec<ProviderPrivacyModeSpec>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct BundledPrivacyTaxonomy { #[serde(default)] pub tags: Vec<PrivacyTagMeta>, #[serde(default)] pub providers: Vec<ProviderTaxonomySpec> }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase", default)]
pub struct RuntimePrivacyContext {
    pub tor_running: bool, pub token_tor: bool, pub near_tor: bool, pub orbio_tor: bool, pub prime_tor: bool,
    pub surplus_require_zdr: bool, pub venice_all_tiers: bool, pub openrouter_require_zdr: bool, pub engy_require_zdr: bool, pub prime_show_gateway: bool, pub chutes_e2ee_enabled: bool,
    pub gray_tor: bool,
    pub gray_trusted_hosts: bool,
    pub blackthorn_direct_cvm: bool,
    pub blackthorn_tor: bool,
    pub fireworks_us_only: bool,
}
impl Default for RuntimePrivacyContext {
    fn default() -> Self {
        Self {
            tor_running: false,
            token_tor: true,
            near_tor: false,
            orbio_tor: false,
            prime_tor: false,
            surplus_require_zdr: true,
            venice_all_tiers: false,
            openrouter_require_zdr: false,
            engy_require_zdr: true,
            prime_show_gateway: true,
            chutes_e2ee_enabled: false,
            gray_tor: false,
            gray_trusted_hosts: true,
            blackthorn_direct_cvm: true,
            blackthorn_tor: false,
            fireworks_us_only: false,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EvaluatedProviderMode {
    pub id: String, pub label: String, pub runnable: bool, pub enforced_tags: Vec<CloudPrivacyTag>, pub upstream_tags: Vec<CloudPrivacyTag>,
    #[serde(skip_serializing_if = "Option::is_none")] pub non_privacy_badge: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] pub caveat: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EvaluatedProviderTaxonomy {
    pub provider_id: String,
    #[serde(default)] pub model_styles: Vec<ModelStyleTag>,
    pub modes: Vec<EvaluatedProviderMode>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EvaluatedPrivacyTaxonomy { pub tags: Vec<PrivacyTagMeta>, pub providers: Vec<EvaluatedProviderTaxonomy> }
/// Existential per-mode AND filter: matches ONLY if >=1 runnable mode enforces every selected tag.
pub fn provider_matches_tags(modes: &[EvaluatedProviderMode], selected: &[CloudPrivacyTag]) -> bool {
    selected.is_empty() || modes.iter().any(|m| m.runnable && selected.iter().all(|t| m.enforced_tags.contains(t)))
}
/// Multi-axis gallery filter: OR within `selected_privacy`, OR within `selected_styles`,
/// and AND across both filter groups.
pub fn provider_matches_gallery_filters(
    modes: &[EvaluatedProviderMode],
    model_styles: &[ModelStyleTag],
    selected_privacy: &[CloudPrivacyTag],
    selected_styles: &[ModelStyleTag],
) -> bool {
    let privacy_ok = selected_privacy.is_empty()
        || modes.iter().any(|m| {
            m.runnable && selected_privacy.iter().any(|t| m.enforced_tags.contains(t))
        });
    let style_ok = selected_styles.is_empty()
        || selected_styles.iter().any(|s| model_styles.contains(s));
    privacy_ok && style_ok
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationSphere {
    Local,
    Cloud,
    Private,
    Work,
}

/// Canonical cross-sphere descriptor exposed via FFI so macOS, Windows, Linux, and CLI
/// share one catalog without duplicating metadata across per-screen enums.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationDescriptor {
    pub id: String,
    pub sphere: IntegrationSphere,
    pub category: String,
    pub display_name: String,
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website_url: Option<String>,
    pub requires_cloud_profile: bool,
    pub supports_tor: bool,
    pub supported_platforms: PlatformSupport,
    pub keywords: Vec<String>,
}

const ALL_PLATFORMS: PlatformSupport = PlatformSupport {
    macos: true,
    linux: true,
    windows: true,
};

const MACOS_ONLY: PlatformSupport = PlatformSupport {
    macos: true,
    linux: false,
    windows: false,
};

#[derive(Debug, Clone)]
pub struct ProviderRegistry { providers: BTreeMap<String, ProviderDefinition>, taxonomy: BundledPrivacyTaxonomy }

impl ProviderRegistry {
    pub fn bundled() -> &'static Self {
        static BUNDLED: OnceLock<ProviderRegistry> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            #[derive(Deserialize)] #[serde(rename_all = "camelCase")]
            struct Raw { providers: Vec<ProviderDefinition>, #[serde(default)] privacy_taxonomy: BundledPrivacyTaxonomy }
            let raw: Raw = serde_json::from_str(BUNDLED_PROVIDER_CATALOG_JSON).expect("bundled provider-catalog.v1.json valid");
            Self { providers: raw.providers.into_iter().map(|p| (p.id.clone(), p)).collect(), taxonomy: raw.privacy_taxonomy }
        })
    }
    pub fn evaluate_taxonomy(&self, ctx: &RuntimePrivacyContext) -> EvaluatedPrivacyTaxonomy {
        let platform = PlatformKind::current();
        let providers = self.taxonomy.providers.iter().map(|spec| {
            let catalog_platform_ok = spec.catalog_ids.is_empty()
                || spec.catalog_ids.iter().any(|cid| self.providers.get(cid).is_none_or(|d| d.supported_platforms.supports(platform)));
            let modes = spec.modes.iter().map(|m| {
                let platform_ok = if spec.provider_id == "zkapi" {
                    zkapi_supported_on_platform(platform)
                } else if spec.provider_id == "boundless" && matches!(m.id.as_str(), "x402" | "key") {
                    let pid = if m.id == "key" { "boundless_key" } else { "boundless_x402" };
                    self.providers.get(pid).is_some_and(|d| d.supported_platforms.supports(platform))
                } else if spec.provider_id == "chutes" && m.id == "https" {
                    true
                } else {
                    catalog_platform_ok
                };
                let mut runnable = platform_ok && match m.toggle_gate.as_deref() {
                    Some("veniceAllTiers") => ctx.venice_all_tiers, Some("surplusRequireZdr") => ctx.surplus_require_zdr,
                    Some("notSurplusRequireZdr") => !ctx.surplus_require_zdr, Some("engyRequireZdr") => ctx.engy_require_zdr,
                    Some("notEngyRequireZdr") => !ctx.engy_require_zdr, Some("openrouterRequireZdr") => ctx.openrouter_require_zdr,
                    Some("notOpenrouterRequireZdr") => !ctx.openrouter_require_zdr, Some("primeShowGateway") => ctx.prime_show_gateway,
                    Some("grayTrustedHosts") => ctx.gray_trusted_hosts, Some("notGrayTrustedHosts") => !ctx.gray_trusted_hosts,
                    Some("blackthornDirectCvm") => ctx.blackthorn_direct_cvm,
                    Some("notBlackthornDirectCvm") => !ctx.blackthorn_direct_cvm,
                    Some("fireworksUsOnly") => ctx.fireworks_us_only,
                    Some("notFireworksUsOnly") => !ctx.fireworks_us_only,
                    _ => m.runnable_by_default,
                };
                if spec.provider_id == "chutes" && m.id == "https" && ctx.chutes_e2ee_enabled { runnable = false; }
                let tor_active = match m.tor_gate.as_str() {
                    "required" => { if !ctx.tor_running { runnable = false; } ctx.tor_running }
                    "tokenTor" => ctx.token_tor && ctx.tor_running, "nearTor" => ctx.near_tor && ctx.tor_running,
                    "orbioTor" => ctx.orbio_tor && ctx.tor_running, "primeTor" => ctx.prime_tor && ctx.tor_running,
                    "grayTor" => ctx.gray_tor && ctx.tor_running,
                    "blackthornTor" => ctx.blackthorn_tor && ctx.tor_running,
                    _ => false,
                };
                let enforced: Vec<CloudPrivacyTag> = if runnable {
                    let mut s: Vec<CloudPrivacyTag> = m.base_enforced_tags.iter().copied().filter(|t| *t != CloudPrivacyTag::Standard).collect();
                    if tor_active && !s.contains(&CloudPrivacyTag::AnonNet) { s.push(CloudPrivacyTag::AnonNet); }
                    s.sort(); s.dedup();
                    if s.is_empty() { s.push(CloudPrivacyTag::Standard); }
                    s
                } else { Vec::new() };
                let upstream: Vec<CloudPrivacyTag> = m.upstream_tags.iter().copied().filter(|t| !enforced.contains(t)).collect();
                EvaluatedProviderMode { id: m.id.clone(), label: m.label.clone(), runnable, enforced_tags: enforced, upstream_tags: upstream, non_privacy_badge: m.non_privacy_badge.clone(), caveat: m.caveat.clone() }
            }).collect();
            let mut model_styles = spec.model_styles.clone();
            if model_styles.is_empty() {
                model_styles.push(ModelStyleTag::Normal);
            }
            model_styles.sort();
            model_styles.dedup();
            EvaluatedProviderTaxonomy { provider_id: spec.provider_id.clone(), model_styles, modes }
        }).collect();
        EvaluatedPrivacyTaxonomy { tags: self.taxonomy.tags.clone(), providers }
    }
    pub fn evaluated_modes_for(&self, id: &str, ctx: &RuntimePrivacyContext) -> Vec<EvaluatedProviderMode> {
        let key = id.trim().to_ascii_lowercase();
        let target = self.taxonomy.providers.iter().find(|p| p.provider_id == key || p.catalog_ids.iter().any(|c| c == &key)).map(|p| p.provider_id.as_str());
        target.and_then(|t| self.evaluate_taxonomy(ctx).providers.into_iter().find(|p| p.provider_id == t).map(|p| p.modes)).unwrap_or_default()
    }
    pub fn list(&self) -> Vec<&ProviderDefinition> { self.providers.values().collect() }
    pub fn integration_catalog(&self, sphere_filter: Option<IntegrationSphere>) -> Vec<IntegrationDescriptor> {
        let mut items = Vec::with_capacity(self.providers.len() + 17);
        let entry = |id: &str, sphere: IntegrationSphere, category: &str, name: &str, sub: &str, url: Option<&str>, cloud: bool, tor: bool, plat: PlatformSupport, kw: &[&str]| {
            IntegrationDescriptor {
                id: id.into(),
                sphere,
                category: category.into(),
                display_name: name.into(),
                subtitle: sub.into(),
                website_url: url.map(str::to_string),
                requires_cloud_profile: cloud,
                supports_tor: tor,
                supported_platforms: plat,
                keywords: kw.iter().map(|s| (*s).to_string()).collect(),
            }
        };

        items.push(entry("local_models", IntegrationSphere::Local, "Inference", "Local Models", "Offline GGUF and Apple Silicon MLX inference on device.", None, false, false, ALL_PLATFORMS, &["llama", "mlx", "gguf", "offline"]));
        items.push(entry("local_swarm", IntegrationSphere::Local, "Distribution", "Model Swarm (OpenFace + Pirate Face)", "Verified decentralized Hugging Face browsing, Tor .onion snapshots, selective quants, and confined P2P seeding.", Some("https://openface.co"), false, true, ALL_PLATFORMS, &["swarm", "openface", "pirateface", "torrent", "p2p", "seed", "huggingface", "onion", "quant"]));
        items.push(entry("local_library", IntegrationSphere::Local, "Knowledge", "Local Library & RAG", "Private local folder indexing and retrieval without cloud upload.", None, false, false, ALL_PLATFORMS, &["rag", "folders", "notes", "documents"]));
        items.push(entry("local_voice", IntegrationSphere::Local, "Audio", "Voice & Transcription", "Offline Whisper speech-to-text and Kokoro/Supertonic voice synthesis.", None, false, false, ALL_PLATFORMS, &["whisper", "kokoro", "tts", "voice"]));
        items.push(entry("secrets_broker", IntegrationSphere::Local, "Connected Tools", "1Password · Secrets & SSH Broker", "Touch ID / owner-approved 1Password secrets, hostbound SSH keys, and Git signing via nearai/op-broker.", Some("https://github.com/nearai/op-broker"), false, false, ALL_PLATFORMS, &["1password", "op-broker", "ssh", "git", "secrets", "broker"]));
        items.push(entry("marimo_notebooks", IntegrationSphere::Local, "Research", "marimo Notebooks",
            "Local-first reactive Python notebooks (.py + PEP 723) with SourceOnly default and BioEmu2-MLX support.",
            Some("https://marimo.io"), false, false, ALL_PLATFORMS,
            &["marimo", "notebooks", "python", "bioemu2", "mlx", "jupyter", "ipynb"]));

        for def in self.providers.values().filter(|d| d.id != "local") {
            let category = match def.protocol {
                ProtocolFamily::ZkapiUnlinkable => "Anonymous & Unlinkable",
                ProtocolFamily::NearTeeE2ee
                | ProtocolFamily::PhalaAciAttested
                | ProtocolFamily::OrbioIncognitoV1
                | ProtocolFamily::ChutesAttestedE2ee
                | ProtocolFamily::BlackthornGpuMpcE2ee => "Encrypted & Attested",
                ProtocolFamily::OpenGradientOhttp | ProtocolFamily::VeniceX402 | ProtocolFamily::SurplusX402 => "Zero-Retention & Oblivious",
                _ => "Direct & Gateway",
            };
            let supports_tor = !matches!(def.tor_support, TorSupportPolicy::NotApplicable | TorSupportPolicy::BlockedByProvider);
            let url = def.allowed_origins.first().cloned();
            let catalog_id = if def.id == "antseed" {
                "antseed_buyer".to_string()
            } else {
                def.id.clone()
            };
            let mut keywords = Vec::new();
            for kw in [
                catalog_id.clone(),
                def.id.clone(),
                def.display_name.to_ascii_lowercase(),
                category.to_ascii_lowercase(),
            ] {
                if !keywords.contains(&kw) {
                    keywords.push(kw);
                }
            }
            items.push(IntegrationDescriptor {
                id: catalog_id,
                sphere: IntegrationSphere::Cloud,
                category: category.into(),
                display_name: def.display_name.clone(),
                subtitle: format!("{category} cloud inference provider."),
                website_url: url,
                requires_cloud_profile: def.required_profile == SecurityProfile::PrivateCloud,
                supports_tor,
                supported_platforms: def.supported_platforms,
                keywords,
            });
        }

        items.push(entry("privacy_pools_v2", IntegrationSphere::Private, "Shielded Pools", "Privacy Pools v2", "Association-set zero-knowledge ETH and ERC-20 shielding over Tor.", Some("https://privacypools.com"), false, true, ALL_PLATFORMS, &["ppv2", "0xbow", "eth", "asp", "shield"]));
        items.push(entry("railgun", IntegrationSphere::Private, "Shielded Pools", "RAILGUN (Kohaku)", "Private ERC-20 and ETH balances with local Kohaku ZK proof generation.", Some("https://railgun.org"), false, true, ALL_PLATFORMS, &["railgun", "kohaku", "0zk", "erc20", "zk"]));
        items.push(entry("zcash_orchard", IntegrationSphere::Private, "Shielded Chains", "Zcash Shielded", "Orchard shielded ZEC wallet with lightwalletd sync over Tor.", Some("https://z.cash"), false, true, MACOS_ONLY, &["zcash", "zec", "orchard", "shielded"]));
        items.push(entry("hardware_custody", IntegrationSphere::Private, "Hardware Custody", "Ledger & Trezor (USB)", "USB-only hardware-derived shielded wallet custody with firmware gates.", None, false, false, ALL_PLATFORMS, &["ledger", "trezor", "hardware", "usb", "hid", "custody"]));
        items.push(entry("chainlink_oracles", IntegrationSphere::Private, "Oracle Verification", "Chainlink Price Feeds", "On-chain quorum ETH/USD and USDC/USD oracle checks for swap & fee safety.", Some("https://chain.link"), false, true, ALL_PLATFORMS, &["chainlink", "oracle", "price", "feed", "quorum"]));
        items.push(entry("stealth_erc5564", IntegrationSphere::Private, "Stealth Transfers", "ERC-5564 Stealth", "One-time stealth addresses for unlinkable EVM payouts.", None, false, true, ALL_PLATFORMS, &["stealth", "erc5564", "fluidkey", "receive"]));
        items.push(entry("ens_tor", IntegrationSphere::Private, "Private Naming", "ENS (.eth over Tor)", "Mainnet ENS and ERC-3668 CCIP-Read lookup routed strictly over isolated Tor.", Some("https://ens.domains"), false, true, ALL_PLATFORMS, &["ens", "eth", "ccip", "naming", "tor"]));
        items.push(entry(
            "pqai_ethereum",
            IntegrationSphere::Private,
            "Post-Quantum Ethereum",
            "PQAI Ethereum",
            "Devnet Preview: Daisugi devnet-0 (EIP-8141/8250 Frames & LeanSPHINCS), leanPCS WHIR lab, and BN254 posture.",
            Some("https://daisugi.fyi"),
            false,
            false,
            MACOS_ONLY,
            &[
                "pqai",
                "ethereum",
                "daisugi",
                "eip8141",
                "eip8250",
                "frames",
                "leansphincs",
                "leanpcs",
                "whir",
                "bn254",
                "quantum",
            ],
        ));
        items.push(entry(
            "tacit",
            IntegrationSphere::Private,
            "Post-Quantum Privacy Pools",
            "Tacit",
            "Testnet Preview: Starfish V2 dual-leg archive verifier, Swarm prover, and ERC-8810 PQ recovery.",
            Some("https://tacit.finance/"),
            false,
            true,
            MACOS_ONLY,
            &["tacit", "starfish", "ziren", "sp1", "pq", "erc8810", "swarm"],
        ));
        items.push(entry(
            "seal_pool",
            IntegrationSphere::Private,
            "Post-Quantum Privacy Pools",
            "SEAL Pool (Sepolia)",
            concat!(
                "Sepolia Testnet Preview (Mainnet locked): Hash-based SNARK private balances, ",
                "Aave V3 earn, reclaimable/final payments, and private RFQ quotes over Tor.",
            ),
            Some("https://sealpool.app"),
            false,
            true,
            MACOS_ONLY,
            &["seal", "sealpool", "sepolia", "aave", "rfq", "pq", "xwing"],
        ));

        items.push(entry("darkbloom", IntegrationSphere::Work, "Earn & Compute", "Darkbloom", "Serve idle Apple Silicon compute privately and earn rewards.", Some("https://darkbloom.dev"), true, false, MACOS_ONLY, &["earn", "idle", "compute", "gpu"]));
        items.push(entry("antseed", IntegrationSphere::Work, "Earn & Compute", "Antseed", "Peer-to-peer Colony inference marketplace for buying and selling compute.", Some("https://antseed.ai"), true, false, ALL_PLATFORMS, &["colony", "p2p", "seller", "compute"]));
        items.push(entry("malibu_host", IntegrationSphere::Work, "Earn & Compute", "Malibu", "Host Apple Silicon MLX inference on Malibu and monitor live pool capacity.", Some("https://malibu.tech/host"), true, false, MACOS_ONLY, &["malibu", "macprovider", "mlx", "host", "earn", "compute", "glm"]));
        items.push(entry(
            "gray_provider",
            IntegrationSphere::Work,
            "Earn & Compute",
            "MegaETH Gray.ai",
            "Connect an HTTPS Direct API (Standard v2.9) or BYOC enclave to supply inference on Gray and earn gCREDIT on MegaETH.",
            Some("https://gray.ai/docs/api-provider-guide"),
            true,
            true,
            ALL_PLATFORMS,
            &["gray", "megaeth", "usdm", "gcredit", "direct-api", "byoc", "bedrock", "provide", "earn"],
        ));
        items.push(entry(
            "visa",
            IntegrationSphere::Work,
            "Markets & Bounties",
            "Visa",
            "Connect Visa CLI, review screened Tempo tasks, save local drafts, and supervise free submissions.",
            Some("https://app.visacli.sh/docs/client-integrations"),
            true,
            false,
            ALL_PLATFORMS,
            &["visa", "cli", "taskmarket", "ousd", "tempo", "earn", "receipts"],
        ));
        items.push(entry("taskmarket", IntegrationSphere::Work, "Markets & Bounties", "Taskmarket", "Claim, execute, and post verifiable USDC agent tasks via Daydreams.", Some("https://daydreams.systems"), true, true, ALL_PLATFORMS, &["daydreams", "bounties", "usdc", "agents"]));
        items.push(entry("poidh", IntegrationSphere::Work, "Markets & Bounties", "POIDH", "Pics or it didn't happen on-chain bounties with isolated chat drafting.", Some("https://poidh.xyz"), true, true, MACOS_ONLY, &["bounty", "bounties", "proof", "poidh"]));
        items.push(entry("arkhai", IntegrationSphere::Work, "Markets & Bounties", "Arkhai SCM", "Rent dedicated GPUs with verifiable Alkahest escrow, hardware checks, and agent tools.", Some("https://arkhai.io"), true, false, ALL_PLATFORMS, &["escrow", "contracts", "scm", "arkhai"]));
        items.push(entry("bio_molecule", IntegrationSphere::Work, "Science & Bio", "Bio & Molecule",
            "Literature-only Bio Protocol, honest non-ZK Molecule Labs data rooms, and local BioEmu2-MLX.",
            Some("https://bio.xyz"), false, true, ALL_PLATFORMS,
            &["bio", "molecule", "openlabs", "bioemu2", "mlx", "protein", "science", "marimo"]));
        items.push(entry("yukon", IntegrationSphere::Work, "Markets & Bounties", "Yukon", "Browse public benchmarks, inspect local checkouts with Privacy Shield pre-flight, and track Frontier & Pareto progress.", Some("https://www.yukon.org"), true, true, ALL_PLATFORMS, &["yukon", "benchmarks", "challenges", "labinius", "mlx", "leaderboard", "research"]));
        items.push(entry(
            "pearl_workspace",
            IntegrationSphere::Work,
            "Earn & Compute",
            "Pearl",
            "Prepaid USD inference workspace with Global/EU residency, JSON Schema builder, and local tool approvals.",
            Some("https://platform.pearlresearch.ai"),
            true,
            true,
            ALL_PLATFORMS,
            &["pearl", "inference", "prepaid", "usd", "eu", "residency", "json schema", "openai"],
        ));
        items.push(entry("imd", IntegrationSphere::Work, "Monitoring & Quotes", "IMD", "Inspect public IMD swarm workers, jobs, goals, and disclosure-checked request briefs.", Some("https://explorer.imd.fun"), true, true, MACOS_ONLY, &["imd", "swarm", "workers", "jobs", "goals", "seats", "request"]));

        match sphere_filter {
            Some(sphere) => items.into_iter().filter(|d| d.sphere == sphere).collect(),
            None => items,
        }
    }
    pub fn get(&self, id: &str) -> Option<&ProviderDefinition> { self.providers.get(ProviderId::parse(id).as_str()) }
    pub fn for_route(&self, route: DoorRoute) -> Option<&ProviderDefinition> { self.providers.get(ProviderId::from_route(route).as_str()) }
    pub fn compiled_origins_for(provider_id: &str) -> Option<&'static [&'static str]> {
        COMPILED_ALLOWED_ORIGINS.iter().find(|(id, _)| *id == provider_id).map(|(_, o)| *o)
    }
    pub fn validate_url(&self, provider_id: &str, raw_url: &str) -> Result<Url, RegistryError> {
        let def = self.get(provider_id).ok_or_else(|| RegistryError::UnknownProvider(provider_id.into()))?;
        let lower = raw_url.to_ascii_lowercase();
        if lower.contains("..") || lower.contains("%2e") || lower.contains("%2f") || lower.contains('\\') {
            return Err(RegistryError::DisallowedUrl(raw_url.into()));
        }
        let url = Url::parse(raw_url).map_err(|_| RegistryError::DisallowedUrl(raw_url.into()))?;
        if !url.username().is_empty() || url.password().is_some() { return Err(RegistryError::DisallowedUrl(raw_url.into())); }
        let compiled = Self::compiled_origins_for(&def.id).unwrap_or(&[]);
        let origin_ok = def.allowed_origins.iter().any(|o| compiled.contains(&o.as_str()) && Url::parse(o).ok().is_some_and(|exp| exp.origin() == url.origin()));
        let path_ok = def.allowed_path_prefixes.iter().any(|p| {
            if p == "/" { return url.path() == "/"; }
            if p.ends_with('/') { url.path().starts_with(p) } else { url.path() == p || url.path().strip_prefix(p).is_some_and(|r| r.starts_with('/')) }
        });
        let endpoint_ok = match def.id.as_str() {
            "fluence" => matches!(
                (url.path(), url.query()), ("/v1/models", Some("zdr=true")) | ("/v1/chat/completions", None)
            ),
            "offrouter" => matches!(url.path(), "/v1/models" | "/v1/chat/completions") && url.query().is_none(),
            _ => true,
        };
        if origin_ok && path_ok && endpoint_ok { Ok(url) } else { Err(RegistryError::DisallowedUrl(raw_url.into())) }
    }
    pub fn apply_overlay(&mut self, overlay: &SignedCatalogOverlay) -> Result<(), RegistryError> {
        for entry in &overlay.providers {
            let Some(existing) = self.providers.get(&entry.id) else {
                return Err(RegistryError::OriginWideningRejected(entry.id.clone(), "unknown provider".into()));
            };
            let compiled = Self::compiled_origins_for(&existing.id).unwrap_or(&[]);
            if let Some(ref origins) = entry.allowed_origins {
                for o in origins {
                    if !compiled.contains(&o.as_str()) || !existing.allowed_origins.contains(o) {
                        return Err(RegistryError::OriginWideningRejected(existing.id.clone(), o.clone()));
                    }
                }
            }
            if let Some(req) = entry.required_profile && req < existing.required_profile {
                return Err(RegistryError::BoundaryWeakeningRejected(existing.id.clone(), "cannot lower required SecurityProfile".into()));
            }
            if let Some(ref pm) = entry.privacy_matrix {
                let cur = &existing.privacy_matrix;
                if pm.retention_policy.kind.strength_rank() > cur.retention_policy.kind.strength_rank()
                    || pm.verification_status.assurance_rank() > cur.verification_status.assurance_rank()
                    || pm.plaintext_access.privacy_rank() > cur.plaintext_access.privacy_rank()
                {
                    return Err(RegistryError::BoundaryWeakeningRejected(existing.id.clone(), "overlay cannot overstate privacy/verification".into()));
                }
            }
        }
        for entry in &overlay.providers {
            if let Some(def) = self.providers.get_mut(&entry.id) {
                if let Some(ref name) = entry.display_name { def.display_name = name.clone(); }
                if let Some(ref origins) = entry.allowed_origins { def.allowed_origins = origins.clone(); }
                if let Some(req) = entry.required_profile { def.required_profile = req; }
                if let Some(caps) = entry.capabilities { def.capabilities = caps; }
                if let Some(ref pm) = entry.privacy_matrix { def.privacy_matrix = pm.clone(); }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_registry_covers_all_routes_and_enforces_honesty_matrices() {
        let reg = ProviderRegistry::bundled();
        for route in DoorRoute::ALL { assert!(reg.for_route(route).is_some(), "missing {route:?}"); }
        assert_eq!(reg.get("akashml").unwrap().privacy_matrix.retention_policy.kind, RetentionPolicyKind::TransientWithErrorLogException { days: 30 });
        assert_eq!(reg.get("akashml").unwrap().privacy_matrix.verification_status, VerificationStatus::None);
        assert_eq!(reg.get("openrouter").unwrap().privacy_matrix.retention_policy.kind, RetentionPolicyKind::SafetyRetentionPossible);
        assert_eq!(reg.get("engy").unwrap().privacy_matrix.verification_status, VerificationStatus::ProofReceivedUnverified);
        assert!(reg.get("chutes").unwrap().supported_platforms.windows);
        assert!(reg.get("zkapi").unwrap().supported_platforms.macos && !reg.get("zkapi").unwrap().supported_platforms.windows && !reg.get("zkapi").unwrap().supported_platforms.linux);
        assert!(reg.get("near").unwrap().capabilities.streaming);
        assert!(reg.get("surplus").unwrap().capabilities.streaming);
        let inc = reg.get("orbio_incognito").unwrap();
        assert_eq!(inc.protocol, ProtocolFamily::OrbioIncognitoV1);
        assert_eq!(inc.auth_type, ProviderAuthType::OAuthPkceRotating);
        assert!(!inc.capabilities.streaming && !inc.capabilities.tools && !inc.capabilities.vision && inc.capabilities.proof_parameter);
        assert_eq!(inc.privacy_matrix.verification_status, VerificationStatus::HardwareAttestedVerified);
        let gw = reg.get("orbio_gateway").unwrap();
        assert_eq!(gw.protocol, ProtocolFamily::OpenAiCompat);
        assert!(gw.capabilities.streaming && gw.capabilities.tools);
        assert_eq!(gw.privacy_matrix.verification_status, VerificationStatus::None);
        assert_eq!(gw.privacy_matrix.plaintext_access, PlaintextAccess::GatewayAndServingHost);
        let phala = reg.for_route(DoorRoute::Phala).unwrap();
        assert_eq!((phala.protocol, phala.auth_type, phala.door_route), (ProtocolFamily::PhalaAciAttested, ProviderAuthType::BearerApiKey, Some(DoorRoute::Phala)));
        assert_eq!(phala.privacy_matrix.verification_status, VerificationStatus::HardwareAttestedVerified);
        assert_eq!(phala.privacy_matrix.retention_policy.kind, RetentionPolicyKind::ZeroRetentionContract);
        assert!(!phala.capabilities.streaming && ProviderId::parse("phala").door_route() == Some(DoorRoute::Phala));
        assert!(reg.validate_url("phala", "https://inference.phala.com/v1/chat/completions").is_ok() && reg.validate_url("phala", "https://inference.phala.com/v2/keys").is_err());
    }
    #[test]
    fn origin_validation_and_overlay_guards_fail_closed() {
        let mut reg = ProviderRegistry::bundled().clone();
        assert!(reg.validate_url("prime_inference", "https://api.pinference.ai/api/v1/chat/completions").is_ok());
        for bad in ["http://api.pinference.ai/api/v1/models", "https://api.pinference.ai.evil.example/api/v1/models",
            "https://user@api.pinference.ai/api/v1/models", "https://api.pinference.ai/api/v1/../admin", "https://api.pinference.ai/api/v1/%2e%2e/models"] {
            assert!(reg.validate_url("prime_inference", bad).is_err(), "should reject {bad}");
        }
        let widen = SignedCatalogOverlay { catalog_revision: "2026-12-10.1".into(), providers: vec![ProviderOverlayEntry {
            id: "openrouter".into(), display_name: None, allowed_origins: Some(vec!["https://evil.example".into()]),
            required_profile: None, capabilities: None, privacy_matrix: None }] };
        assert!(matches!(reg.apply_overlay(&widen), Err(RegistryError::OriginWideningRejected(..))));
        let mut overstated = reg.get("openrouter").unwrap().privacy_matrix.clone();
        overstated.retention_policy.kind = RetentionPolicyKind::ZeroRetentionVerified;
        let fake = SignedCatalogOverlay { catalog_revision: "2026-12-10.1".into(), providers: vec![ProviderOverlayEntry {
            id: "openrouter".into(), display_name: None, allowed_origins: None, required_profile: None, capabilities: None, privacy_matrix: Some(overstated) }] };
        assert!(matches!(reg.apply_overlay(&fake), Err(RegistryError::BoundaryWeakeningRejected(..))));
    }

}
