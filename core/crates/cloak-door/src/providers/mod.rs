//! Concrete cloud provider adapters built on top of [`crate::openai_compat::OpenAiCompatAdapter`].

pub mod akashml;
pub mod antseed;
pub mod blackthorn;
pub mod boundless;
pub mod chutes;
pub mod deepinfra;
pub mod engy;
pub mod gray;
pub mod malibu;
pub mod opengradient;
pub mod openrouter;
pub mod orbio;
pub mod pearl;
pub mod prime;

use cloak_core::{DoorRoute, RedactionMap};
use tokio::sync::mpsc;
use crate::{
    cloud::CloudRouteSettings,
    error::DoorFailure,
    openai_compat::{CompatTransport, OpenAiCompatAdapter, OpenAiCompatHooks},
    provider_stream::StreamEvent,
};

pub use akashml::{AKASHML_API_BASE, AkashMlHooks};
pub use antseed::{ANTSEED_BUYER_API_BASE, AntseedHooks};
pub use blackthorn::BlackthornHooks;
pub use boundless::{
    BOUNDLESS_KEY_API_BASE, BoundlessKeyHooks, BoundlessX402Client, BoundlessX402Outcome,
    ReviewedBoundlessQuote, boundless_base_network, normalize_boundless_x402_body,
};
pub use chutes::{
    CHUTES_API_BASE, CHUTES_STANDARD_HTTPS_WARNING, CHUTES_WINDOWS_UNSUPPORTED_NOTE,
    ChutesStandardHttpsHooks,
};
pub use deepinfra::{DEEPINFRA_API_BASE, DeepInfraHooks};
pub use engy::{ENGY_API_BASE, EngyHooks, TOPLOC_UNVERIFIED_NOTE, extract_toploc_evidence};
pub use gray::{GrayHooks, extract_gray_receipt_evidence};
pub use malibu::{MALIBU_API_BASE, MALIBU_DEFAULT_MODEL, MalibuHooks};
pub use opengradient::{
    map_opengradient_error, opengradient_models_openai_json, shared_opengradient_service,
    shared_opengradient_service_existing_tor,
};
pub use openrouter::{
    OPENROUTER_API_BASE, OPENROUTER_AUTH_URL, OpenRouterHooks, OpenRouterPkceSession,
    OpenRouterZdrStatus, ensure_prompt_cache_prefix_stable, exchange_and_inspect_pkce_key,
    parse_openrouter_key_info,
};
pub use orbio::{OrbioGatewayHooks, parse_incognito_door_request, split_incognito_model};
pub use pearl::PearlHooks;
pub use prime::PrimeHooks;

struct BoundlessKeyHooks;

impl OpenAiCompatHooks for BoundlessKeyHooks {
    fn provider_id(&self) -> &'static str { "boundless_key" }
    fn base_url(&self) -> String { "https://api.inference.boundless.network/v1".into() }
    fn map_http_error(&self, status: u16, _body: &[u8]) -> DoorFailure {
        crate::openai_compat::default_http_error("Boundless", status, &[])
    }
}

enum CompatProviderHooks {
    BoundlessKey(BoundlessKeyHooks),
    Prime(PrimeHooks),
    OpenRouter(OpenRouterHooks),
    Engy(EngyHooks),
    DeepInfra(DeepInfraHooks),
    AkashMl(AkashMlHooks),
    Malibu(MalibuHooks),
    Antseed(AntseedHooks),
    Chutes(ChutesStandardHttpsHooks),
    OrbioGateway(OrbioGatewayHooks),
    Pearl(PearlHooks),
    Blackthorn(BlackthornHooks),
    BoundlessKey(BoundlessKeyHooks),
    Gray(GrayHooks),
}

impl CompatProviderHooks {
    fn for_route(route: DoorRoute, s: &CloudRouteSettings, for_inference: bool) -> Result<Self, DoorFailure> {
        Ok(match route {
            DoorRoute::PrimeInference => Self::Prime(PrimeHooks { team_id: s.prime_team_id.clone(), show_gateway_models: s.prime_show_gateway_models, ..Default::default() }),
            DoorRoute::OpenRouter => Self::OpenRouter(OpenRouterHooks { allowed_hosts: s.openrouter_allowed_hosts.clone(), require_zdr: s.openrouter_require_zdr, allow_plugins: false, attribution_opt_in: s.openrouter_attribution, security_profile: s.security_profile }),
            DoorRoute::Engy => Self::Engy(EngyHooks { require_zdr: s.engy_require_zdr, allowed_regions: s.engy_allowed_regions.clone(), request_toploc: s.engy_request_toploc }),
            DoorRoute::BoundlessKey => Self::BoundlessKey(BoundlessKeyHooks),
            DoorRoute::DeepInfra => Self::DeepInfra(DeepInfraHooks),
            DoorRoute::AkashMl => Self::AkashMl(AkashMlHooks),
            DoorRoute::Malibu => Self::Malibu(MalibuHooks {
                attribution_opt_in: s.malibu_attribution,
                security_profile: s.security_profile,
                conversation_id: None,
            }),
            DoorRoute::Antseed => Self::Antseed(AntseedHooks),
            DoorRoute::Chutes => {
                if for_inference && s.chutes_e2ee_enabled {
                    return Err(DoorFailure::new(
                        axum::http::StatusCode::NOT_IMPLEMENTED,
                        "chutes_e2ee_not_configured",
                        "Chutes Attested E2EE requires an attested session; refusing to silently downgrade to standard HTTPS.",
                    ));
                }
                Self::Chutes(ChutesStandardHttpsHooks)
            }
            DoorRoute::OrbioGateway => Self::OrbioGateway(OrbioGatewayHooks),
            DoorRoute::Pearl => Self::Pearl(PearlHooks { residency: s.pearl_residency, custom_base_url: s.pearl_custom_base_url.clone() }),
            DoorRoute::Blackthorn => Self::Blackthorn(BlackthornHooks { bridge_port: s.blackthorn_port }),
            DoorRoute::BoundlessKey => Self::BoundlessKey(BoundlessKeyHooks),
            DoorRoute::Gray => Self::Gray(GrayHooks {
                routing_mode: s.gray_routing_mode,
                trusted_hosts: s.gray_trusted_hosts,
                exclude_relay_changes: s.gray_exclude_relay_changes,
                pin_ref: s.gray_pin_ref.clone(),
            }),
            _ => return Err(DoorFailure::invalid_upstream()),
        })
    }
}

macro_rules! delegate_compat_hooks {
    ($self:expr, $method:ident $(, $arg:expr)*) => {
        match $self {
            Self::Prime(h) => h.$method($($arg),*), Self::OpenRouter(h) => h.$method($($arg),*),
            Self::BoundlessKey(h) => h.$method($($arg),*),
            Self::Engy(h) => h.$method($($arg),*), Self::DeepInfra(h) => h.$method($($arg),*),
            Self::AkashMl(h) => h.$method($($arg),*),
            Self::Malibu(h) => h.$method($($arg),*),
            Self::Antseed(h) => h.$method($($arg),*),
            Self::Chutes(h) => h.$method($($arg),*),
            Self::OrbioGateway(h) => h.$method($($arg),*), Self::Pearl(h) => h.$method($($arg),*),
            Self::Blackthorn(h) => h.$method($($arg),*),
            Self::BoundlessKey(h) => h.$method($($arg),*),
            Self::Gray(h) => h.$method($($arg),*),
        }
    };
}

impl OpenAiCompatHooks for CompatProviderHooks {
    fn provider_id(&self) -> &'static str { delegate_compat_hooks!(self, provider_id) }
    fn base_url(&self) -> String { delegate_compat_hooks!(self, base_url) }
    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> { delegate_compat_hooks!(self, validate_url, url) }
    fn extra_headers(&self) -> std::collections::BTreeMap<String, String> { delegate_compat_hooks!(self, extra_headers) }
    fn prepare_chat_body(&self, body: &mut serde_json::Value) -> Result<(), DoorFailure> { delegate_compat_hooks!(self, prepare_chat_body, body) }
    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> { delegate_compat_hooks!(self, normalize_models, body) }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure { delegate_compat_hooks!(self, map_http_error, status, body) }
}

#[derive(Debug, Clone, serde::Serialize)] #[serde(rename_all = "camelCase")]
pub struct PreparedCompatRequest {
    pub url: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: Option<serde_json::Value>,
}

/// Validates origin allowlist and applies provider-specific request hooks (`PrimeHooks`,
/// `OpenRouterHooks`, `EngyHooks`, fail-closed `Chutes` E2EE gate) for callers outside `cloak-door`
/// (such as macOS Swift via `cloak-ffi`).
pub fn compat_prepare_request(
    route: DoorRoute, s: &CloudRouteSettings, suffix: &str, method: &str, mut body: Option<serde_json::Value>,
) -> Result<PreparedCompatRequest, DoorFailure> {
    let is_inf = method.eq_ignore_ascii_case("POST");
    let hooks = CompatProviderHooks::for_route(route, s, is_inf)?;
    let url = format!("{}{suffix}", hooks.base_url());
    hooks.validate_url(&url)?;
    if is_inf && let Some(ref mut v) = body { hooks.prepare_chat_body(v)?; }
    Ok(PreparedCompatRequest { url, headers: hooks.extra_headers(), body })
}

/// Maps upstream HTTP errors (e.g., Engy fail-closed `503`) and normalizes `/models` responses
/// (e.g., Prime Hosted vs Gateway filtering) using the exact same Rust hooks as Windows/Linux.
pub fn compat_postprocess(
    route: DoorRoute, s: &CloudRouteSettings, status: u16, is_models: bool, resp_body: &[u8],
) -> Result<Vec<u8>, DoorFailure> {
    compat_postprocess_with_evidence(route, s, status, is_models, &std::collections::BTreeMap::new(), resp_body).map(|(b, _)| b)
}

/// Variant of [`compat_postprocess`] that also extracts provider proof metadata (such as Engy
/// TOPLOC proofs, always tagged `EvidenceStatus::ProofReceivedUnverified`) from response headers/body.
pub fn compat_postprocess_with_evidence(
    route: DoorRoute, s: &CloudRouteSettings, status: u16, is_models: bool,
    resp_headers: &std::collections::BTreeMap<String, String>, resp_body: &[u8],
) -> Result<(Vec<u8>, cloak_core::EvidenceStatus), DoorFailure> {
    let hooks = CompatProviderHooks::for_route(route, s, !is_models)?;
    if (300..400).contains(&status) {
        if route == DoorRoute::Pearl { return Err(hooks.map_http_error(status, resp_body)); }
        return Err(DoorFailure::new(axum::http::StatusCode::BAD_GATEWAY, "redirect_refused", "Provider HTTP redirect refused (origin-pinned transport)."));
    }
    if !(200..300).contains(&status) { return Err(hooks.map_http_error(status, resp_body)); }
    let out = if is_models {
        hooks.normalize_models(resp_body.to_vec())?
    } else {
        resp_body.to_vec()
    };
    let evidence = if !is_models && route == DoorRoute::Engy {
        extract_toploc_evidence(resp_headers, &out)
    } else if !is_models && route == DoorRoute::Gray {
        extract_gray_receipt_evidence(resp_headers)
    } else {
        cloak_core::EvidenceStatus::None
    };
    Ok((out, evidence))
}

pub async fn compat_list_models(route: DoorRoute, s: &CloudRouteSettings, api_key: Option<&str>, transport: CompatTransport) -> Result<Vec<u8>, DoorFailure> {
    let hooks = CompatProviderHooks::for_route(route, s, false)?;
    OpenAiCompatAdapter::new(hooks, transport).discover_models(api_key).await.map_err(DoorFailure::from)
}

pub async fn compat_complete(route: DoorRoute, s: &CloudRouteSettings, api_key: &str, body: &[u8], transport: CompatTransport) -> Result<Vec<u8>, DoorFailure> {
    let hooks = CompatProviderHooks::for_route(route, s, true)?;
    OpenAiCompatAdapter::new(hooks, transport).complete_once(api_key, body).await.map_err(DoorFailure::from)
}

pub async fn compat_stream(
    route: DoorRoute, s: &CloudRouteSettings, api_key: &str, body: Vec<u8>, redaction_map: Option<RedactionMap>, transport: CompatTransport,
) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
    let hooks = CompatProviderHooks::for_route(route, s, true)?;
    let (tx, rx) = mpsc::channel(32);
    let key = api_key.to_string();
    tokio::spawn(async move {
        let adapter = OpenAiCompatAdapter::new(hooks, transport);
        tokio::select! {
            biased;
            () = tx.closed() => {}
            _ = adapter.stream_completion(&key, &body, None, redaction_map, tx.clone()) => {}
        }
    });
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn chutes_e2ee_enabled_fails_closed_without_plaintext_fallback() {
        let s = CloudRouteSettings { chutes_e2ee_enabled: true, ..Default::default() };
        let err = compat_complete(DoorRoute::Chutes, &s, "sk-test", b"{}", CompatTransport::direct_for_tests()).await.unwrap_err();
        assert_eq!(err.code, "chutes_e2ee_not_configured");
        let stream_err = compat_stream(DoorRoute::Chutes, &s, "sk-test", b"{}".to_vec(), None, CompatTransport::direct_for_tests()).await.unwrap_err();
        assert_eq!(stream_err.code, "chutes_e2ee_not_configured");
    }
}
