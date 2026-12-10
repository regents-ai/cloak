//! Concrete cloud provider adapters built on top of [`crate::openai_compat::OpenAiCompatAdapter`].

pub mod akashml;
pub mod chutes;
pub mod deepinfra;
pub mod engy;
pub mod opengradient;
pub mod openrouter;
pub mod orbio;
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
pub use chutes::{
    CHUTES_API_BASE, CHUTES_STANDARD_HTTPS_WARNING, CHUTES_WINDOWS_UNSUPPORTED_NOTE,
    ChutesAttestationBundle, ChutesAttestationPolicy, ChutesAttestedE2eeSession, ChutesE2eeError,
    ChutesStandardHttpsHooks, EncryptedE2eeChunk, EncryptedE2eeRequest, fresh_challenge_nonce,
};
pub use deepinfra::{DEEPINFRA_API_BASE, DeepInfraHooks};
pub use engy::{ENGY_API_BASE, EngyHooks, TOPLOC_UNVERIFIED_NOTE, extract_toploc_evidence};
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
pub use prime::PrimeHooks;

enum CompatProviderHooks {
    Prime(PrimeHooks),
    OpenRouter(OpenRouterHooks),
    Engy(EngyHooks),
    DeepInfra(DeepInfraHooks),
    AkashMl(AkashMlHooks),
    Chutes(ChutesStandardHttpsHooks),
    OrbioGateway(OrbioGatewayHooks),
}

impl CompatProviderHooks {
    fn for_route(route: DoorRoute, s: &CloudRouteSettings, for_inference: bool) -> Result<Self, DoorFailure> {
        Ok(match route {
            DoorRoute::PrimeInference => Self::Prime(PrimeHooks { team_id: s.prime_team_id.clone(), show_gateway_models: s.prime_show_gateway_models, ..Default::default() }),
            DoorRoute::OpenRouter => Self::OpenRouter(OpenRouterHooks { allowed_hosts: s.openrouter_allowed_hosts.clone(), require_zdr: s.openrouter_require_zdr, allow_plugins: false, attribution_opt_in: s.openrouter_attribution, security_profile: cloak_core::SecurityProfile::PrivateCloud }),
            DoorRoute::Engy => Self::Engy(EngyHooks { require_zdr: s.engy_require_zdr, allowed_regions: s.engy_allowed_regions.clone(), request_toploc: s.engy_request_toploc }),
            DoorRoute::DeepInfra => Self::DeepInfra(DeepInfraHooks),
            DoorRoute::AkashMl => Self::AkashMl(AkashMlHooks),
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
            _ => return Err(DoorFailure::invalid_upstream()),
        })
    }
}

impl OpenAiCompatHooks for CompatProviderHooks {
    fn provider_id(&self) -> &'static str {
        match self { Self::Prime(h) => h.provider_id(), Self::OpenRouter(h) => h.provider_id(), Self::Engy(h) => h.provider_id(), Self::DeepInfra(h) => h.provider_id(), Self::AkashMl(h) => h.provider_id(), Self::Chutes(h) => h.provider_id(), Self::OrbioGateway(h) => h.provider_id() }
    }
    fn base_url(&self) -> String {
        match self { Self::Prime(h) => h.base_url(), Self::OpenRouter(h) => h.base_url(), Self::Engy(h) => h.base_url(), Self::DeepInfra(h) => h.base_url(), Self::AkashMl(h) => h.base_url(), Self::Chutes(h) => h.base_url(), Self::OrbioGateway(h) => h.base_url() }
    }
    fn extra_headers(&self) -> std::collections::BTreeMap<String, String> {
        match self { Self::Prime(h) => h.extra_headers(), Self::OpenRouter(h) => h.extra_headers(), Self::Engy(h) => h.extra_headers(), Self::DeepInfra(h) => h.extra_headers(), Self::AkashMl(h) => h.extra_headers(), Self::Chutes(h) => h.extra_headers(), Self::OrbioGateway(h) => h.extra_headers() }
    }
    fn prepare_chat_body(&self, body: &mut serde_json::Value) -> Result<(), DoorFailure> {
        match self { Self::Prime(h) => h.prepare_chat_body(body), Self::OpenRouter(h) => h.prepare_chat_body(body), Self::Engy(h) => h.prepare_chat_body(body), Self::DeepInfra(h) => h.prepare_chat_body(body), Self::AkashMl(h) => h.prepare_chat_body(body), Self::Chutes(h) => h.prepare_chat_body(body), Self::OrbioGateway(h) => h.prepare_chat_body(body) }
    }
    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        match self { Self::Prime(h) => h.normalize_models(body), Self::OpenRouter(h) => h.normalize_models(body), Self::Engy(h) => h.normalize_models(body), Self::DeepInfra(h) => h.normalize_models(body), Self::AkashMl(h) => h.normalize_models(body), Self::Chutes(h) => h.normalize_models(body), Self::OrbioGateway(h) => h.normalize_models(body) }
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        match self { Self::Prime(h) => h.map_http_error(status, body), Self::OpenRouter(h) => h.map_http_error(status, body), Self::Engy(h) => h.map_http_error(status, body), Self::DeepInfra(h) => h.map_http_error(status, body), Self::AkashMl(h) => h.map_http_error(status, body), Self::Chutes(h) => h.map_http_error(status, body), Self::OrbioGateway(h) => h.map_http_error(status, body) }
    }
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
    cloak_core::ProviderRegistry::bundled().validate_url(hooks.provider_id(), &url)
        .map_err(|e| DoorFailure::new(axum::http::StatusCode::FORBIDDEN, "disallowed_url", e.to_string()))?;
    if is_inf && let Some(ref mut v) = body { hooks.prepare_chat_body(v)?; }
    Ok(PreparedCompatRequest { url, headers: hooks.extra_headers(), body })
}

/// Maps upstream HTTP errors (e.g., Engy fail-closed `503`) and normalizes `/models` responses
/// (e.g., Prime Hosted vs Gateway filtering) using the exact same Rust hooks as Windows/Linux.
pub fn compat_postprocess(
    route: DoorRoute, s: &CloudRouteSettings, status: u16, is_models: bool, resp_body: &[u8],
) -> Result<Vec<u8>, DoorFailure> {
    let hooks = CompatProviderHooks::for_route(route, s, !is_models)?;
    if !(200..300).contains(&status) { return Err(hooks.map_http_error(status, resp_body)); }
    if is_models { hooks.normalize_models(resp_body.to_vec()) } else { Ok(resp_body.to_vec()) }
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
        let _ = adapter.stream_completion(&key, &body, None, redaction_map, tx).await;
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
