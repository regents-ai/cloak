//! Canonical cloud-provider registry, 6-axis `PrivacyFactMatrix`, origin allowlists,
//! and fail-closed `SignedCatalogOverlay` invariants shared across all 4 Cloak paths.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use crate::security_profile::{DoorRoute, SecurityProfile};

pub const BUNDLED_PROVIDER_CATALOG_JSON: &str = include_str!("../../../../reference/provider-catalog.v1.json");

/// Hard compiled origin allowlist — signed runtime overlays can NEVER widen this set.
pub const COMPILED_ALLOWED_ORIGINS: &[(&str, &[&str])] = &[
    ("local", &["http://127.0.0.1", "http://localhost"]), ("near", &["https://cloud-api.near.ai"]),
    ("venice", &["https://api.venice.ai"]), ("tempo", &["https://api.boundless.computer"]),
    ("surplus", &["https://api.surplusintelligence.ai"]), ("zkapi", &["https://zkapi.regents.sh"]),
    ("prime_inference", &["https://api.pinference.ai"]), ("openrouter", &["https://openrouter.ai"]),
    ("engy", &["https://api.engy.ai"]), ("deepinfra", &["https://api.deepinfra.com"]),
    ("akashml", &["https://api.akashml.com"]), ("chutes", &["https://llm.chutes.ai"]),
    ("orbio_incognito", &["https://api.orbio.so", "https://www.orbio.so"]),
    ("orbio_gateway", &["https://api.orbio.so", "https://www.orbio.so"]),
    ("opengradient_private", &["https://chat-api.memchat.io", "https://chat-api.opengradient.ai", "https://ogevmdevnet.opengradient.ai", "https://chat.opengradient.ai", "https://www.dreamfort.ai"]),
    ("opengradient_verified", &["https://ogevmdevnet.opengradient.ai", "https://base-rpc.publicnode.com", "https://llm.opengradient.ai"]),
];

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Local, Near, Venice, Tempo, Surplus, Zkapi,
    PrimeInference, OpenRouter, Engy, DeepInfra, AkashMl, Chutes,
    OrbioIncognito, OrbioGateway,
    OpenGradientPrivate, OpenGradientVerified,
    #[serde(untagged)] Custom(String),
}

impl ProviderId {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "local", Self::Near => "near", Self::Venice => "venice", Self::Tempo => "tempo",
            Self::Surplus => "surplus", Self::Zkapi => "zkapi", Self::PrimeInference => "prime_inference",
            Self::OpenRouter => "openrouter", Self::Engy => "engy", Self::DeepInfra => "deepinfra",
            Self::AkashMl => "akashml", Self::Chutes => "chutes",
            Self::OrbioIncognito => "orbio_incognito", Self::OrbioGateway => "orbio_gateway",
            Self::OpenGradientPrivate => "opengradient_private",
            Self::OpenGradientVerified => "opengradient_verified",
            Self::Custom(s) => s.as_str(),
        }
    }
    pub fn from_route(route: DoorRoute) -> Self {
        match route {
            DoorRoute::Local => Self::Local, DoorRoute::Near => Self::Near, DoorRoute::Venice => Self::Venice,
            DoorRoute::Tempo => Self::Tempo, DoorRoute::Surplus => Self::Surplus, DoorRoute::Zkapi => Self::Zkapi,
            DoorRoute::PrimeInference => Self::PrimeInference, DoorRoute::OpenRouter => Self::OpenRouter,
            DoorRoute::Engy => Self::Engy, DoorRoute::DeepInfra => Self::DeepInfra,
            DoorRoute::AkashMl => Self::AkashMl, DoorRoute::Chutes => Self::Chutes,
            DoorRoute::OrbioIncognito => Self::OrbioIncognito, DoorRoute::OrbioGateway => Self::OrbioGateway,
            DoorRoute::OpenGradientPrivate => Self::OpenGradientPrivate,
            DoorRoute::OpenGradientVerified => Self::OpenGradientVerified,
        }
    }
    pub fn door_route(&self) -> Option<DoorRoute> {
        Some(match self {
            Self::Local => DoorRoute::Local, Self::Near => DoorRoute::Near, Self::Venice => DoorRoute::Venice,
            Self::Tempo => DoorRoute::Tempo, Self::Surplus => DoorRoute::Surplus, Self::Zkapi => DoorRoute::Zkapi,
            Self::PrimeInference => DoorRoute::PrimeInference, Self::OpenRouter => DoorRoute::OpenRouter,
            Self::Engy => DoorRoute::Engy, Self::DeepInfra => DoorRoute::DeepInfra,
            Self::AkashMl => DoorRoute::AkashMl, Self::Chutes => DoorRoute::Chutes,
            Self::OrbioIncognito => DoorRoute::OrbioIncognito, Self::OrbioGateway => DoorRoute::OrbioGateway,
            Self::OpenGradientPrivate => DoorRoute::OpenGradientPrivate,
            Self::OpenGradientVerified => DoorRoute::OpenGradientVerified,
            Self::Custom(_) => return None,
        })
    }
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Self::Local, "near" => Self::Near, "venice" => Self::Venice, "tempo" | "boundless" => Self::Tempo,
            "surplus" => Self::Surplus, "zkapi" => Self::Zkapi, "prime" | "prime_inference" | "primeinference" => Self::PrimeInference,
            "openrouter" => Self::OpenRouter, "engy" => Self::Engy, "deepinfra" => Self::DeepInfra,
            "akashml" => Self::AkashMl, "chutes" => Self::Chutes,
            "orbio_incognito" | "orbioincognito" => Self::OrbioIncognito,
            "orbio_gateway" | "orbiogateway" | "orbio" => Self::OrbioGateway,
            "opengradient" | "opengradient_private" | "opengradientprivate" | "og_ohttp" => Self::OpenGradientPrivate,
            "opengradient_verified" | "opengradientverified" | "og_x402" => Self::OpenGradientVerified,
            other => Self::Custom(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ProtocolFamily { LocalLoopback, OpenAiCompat, NearTeeE2ee, VeniceX402, TempoMpp, SurplusX402, ZkapiUnlinkable, ChutesAttestedE2ee, OrbioIncognitoV1, OpenGradientOhttp, OpenGradientX402 }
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

#[derive(Debug, Clone)]
pub struct ProviderRegistry { providers: BTreeMap<String, ProviderDefinition> }

impl ProviderRegistry {
    pub fn bundled() -> &'static Self {
        static BUNDLED: OnceLock<ProviderRegistry> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            #[derive(Deserialize)] struct Raw { providers: Vec<ProviderDefinition> }
            let raw: Raw = serde_json::from_str(BUNDLED_PROVIDER_CATALOG_JSON).expect("bundled provider-catalog.v1.json valid");
            Self { providers: raw.providers.into_iter().map(|p| (p.id.clone(), p)).collect() }
        })
    }
    pub fn list(&self) -> Vec<&ProviderDefinition> { self.providers.values().collect() }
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
        let path_ok = def.allowed_path_prefixes.iter().any(|p| url.path() == p || url.path().starts_with(p));
        if origin_ok && path_ok { Ok(url) } else { Err(RegistryError::DisallowedUrl(raw_url.into())) }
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
        assert!(!reg.get("chutes").unwrap().supported_platforms.windows);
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
