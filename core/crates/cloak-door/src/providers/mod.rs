//! Concrete cloud provider adapters built on top of [`crate::openai_compat::OpenAiCompatAdapter`].
pub mod akashml;
pub mod antseed;
pub mod blackthorn;
pub mod boundless;
pub mod chutes;
pub mod deepinfra;
pub mod dolphin;
pub mod engy;
pub mod fireworks;
mod fluence;
pub mod gray;
pub mod lutheos;
pub mod malibu;
pub mod morph;
mod offrouter;
pub mod opengradient;
pub mod openrouter;
pub mod orbio;
pub mod pearl;
pub mod prime;

use std::collections::BTreeMap;
use std::path::Path;
use cloak_core::{DoorRoute, RedactionMap, SecurityProfile};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use crate::{
    cloud::CloudRouteSettings, error::DoorFailure,
    openai_compat::{CompatTransport, OpenAiCompatAdapter, OpenAiCompatHooks}, provider_stream::StreamEvent,
};

macro_rules! simple_compat_hooks {
    ($name:ident, $id:expr, $base:expr) => {
        #[derive(Debug, Clone, Default)]
        pub struct $name;
        impl crate::openai_compat::OpenAiCompatHooks for $name {
            fn provider_id(&self) -> &'static str { $id }
            fn base_url(&self) -> String { $base.into() }
        }
    };
}
pub(crate) use simple_compat_hooks;

pub(crate) fn extract_error_detail(body: &[u8], max_chars: usize) -> String {
    serde_json::from_slice::<Value>(body).ok()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.get("message")).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(max_chars).collect())
}
pub(crate) fn error_detail_suffix(detail: &str, max_chars: usize) -> String {
    let short: String = detail.chars().take(max_chars).collect();
    if short.trim().is_empty() { String::new() } else { format!(" ({short})") }
}
pub(crate) fn require_json_object<'a>(body: &'a mut Value, msg: &str) -> Result<&'a mut Map<String, Value>, DoorFailure> {
    body.as_object_mut().ok_or_else(|| DoorFailure::unreadable_request(msg))
}
pub(crate) fn set_default_model_if_missing(obj: &mut Map<String, Value>, default_model: &str) {
    if obj.get("model").and_then(Value::as_str).map(str::trim).is_none_or(|m| m.is_empty() || m == "cloak-local") {
        obj.insert("model".into(), json!(default_model));
    }
}
fn prepare_keyed_chat(body: &mut Value) -> Result<&mut Map<String, Value>, DoorFailure> {
    let obj = require_json_object(body, "Expected a chat request.")?;
    if obj.get("model").and_then(Value::as_str).is_none_or(|m| m.trim().is_empty() || m == "cloak-local") {
        return Err(DoorFailure::bad_request("chat_model_required", "Choose a chat model first."));
    }
    if obj.get("store").is_some_and(|v| v != false) {
        return Err(DoorFailure::bad_request("chat_storage_disabled", "Message storage is off for this route."));
    }
    if obj.get("stream") == Some(&Value::Bool(false)) {
        obj.remove("stream_options");
    }
    obj.remove("store");
    Ok(obj)
}

fn keyed_chat_error(provider: &str, status: u16) -> DoorFailure {
    // Error bodies can repeat a user message or a credential.
    match status {
        400 | 422 => DoorFailure::bad_request(
            "chat_request_declined", format!("{provider} declined this request. Check the model and token limit."),
        ),
        _ => crate::openai_compat::default_http_error(provider, status, &[]),
    }
}

fn chat_models_only(body: &[u8], keep: impl Fn(&mut Value) -> bool) -> Result<Vec<u8>, DoorFailure> {
    let mut root: Value = serde_json::from_slice(body).map_err(|_| DoorFailure::invalid_upstream())?;
    let rows = root.get_mut("data").and_then(Value::as_array_mut).ok_or_else(DoorFailure::invalid_upstream)?;
    rows.retain_mut(|row| row["id"].as_str().is_some_and(|id| !id.trim().is_empty()) && keep(row));
    serde_json::to_vec(&root).map_err(|_| DoorFailure::invalid_upstream())
}

pub(crate) fn validate_models_json(body: Vec<u8>, provider: &str, require_data: bool) -> Result<Vec<u8>, DoorFailure> {
    let val: Value = serde_json::from_slice(&body)
        .map_err(|_| DoorFailure::bad_gateway("invalid_upstream_response", format!("{provider} returned unreadable /v1/models JSON.")))?;
    let valid = if require_data { val.get("data").and_then(Value::as_array).is_some() } else { val.is_object() };
    if !valid {
        let what = if require_data { "omitted the expected data[] array" } else { "must be a JSON object" };
        return Err(DoorFailure::bad_gateway("invalid_upstream_response", format!("{provider} /v1/models response {what}.")));
    }
    Ok(body)
}
pub(crate) fn is_valid_proof_token(raw: &str, max_len: Option<usize>) -> bool {
    let t = raw.trim();
    !t.is_empty() && max_len.is_none_or(|m| t.len() <= m) && !t.chars().any(char::is_control)
        && !matches!(t.to_ascii_lowercase().as_str(), "false" | "none" | "null" | "0")
}
pub(crate) fn attribution_headers(opt_in: bool, profile: SecurityProfile, extra: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    if opt_in && profile == SecurityProfile::PrivateCloud {
        h.insert("http-referer".into(), "https://regents.app".into());
        h.insert("x-title".into(), "Regents Cloak".into());
        for &(k, v) in extra { h.insert(k.into(), v.into()); }
    }
    h
}

pub use akashml::{AKASHML_API_BASE, AkashMlHooks};
pub use antseed::{ANTSEED_BUYER_API_BASE, AntseedHooks};
pub use blackthorn::BlackthornHooks;
pub use boundless::{
    BOUNDLESS_KEY_API_BASE, BoundlessKeyHooks, BoundlessX402Client, BoundlessX402Outcome,
    ReviewedBoundlessQuote, boundless_base_network, normalize_boundless_x402_body,
};
pub use chutes::{CHUTES_API_BASE, CHUTES_STANDARD_HTTPS_WARNING, CHUTES_WINDOWS_UNSUPPORTED_NOTE, ChutesStandardHttpsHooks};
pub use deepinfra::{DEEPINFRA_API_BASE, DeepInfraHooks};
pub use dolphin::{
    DOLPHIN_API_BASE, DOLPHIN_DEFAULT_MODEL, DOLPHIN_METRICS_MODELS_URL, DOLPHIN_METRICS_STATS_URL,
    DolphinHooks, DolphinModelMetric, DolphinPoolStats, parse_dolphin_models_metrics,
    parse_dolphin_pool_stats,
};
pub use engy::{ENGY_API_BASE, EngyHooks, TOPLOC_UNVERIFIED_NOTE, extract_toploc_evidence};
pub use fireworks::{
    FIREWORKS_CONSOLE_URL, FIREWORKS_DEFAULT_MODEL, FIREWORKS_DEFAULT_US_MODEL,
    FIREWORKS_GLOBAL_API_BASE, FIREWORKS_TRUST_CENTER_URL, FIREWORKS_US_API_BASE,
    FIREWORKS_ZDR_POLICY_URL, FireworksHooks, FireworksResidency, is_fireworks_first_party_model,
    resolve_fireworks_model_for_residency,
};
use fluence::FluenceHooks;
pub use gray::{GrayHooks, extract_gray_receipt_evidence, preflight_gray_chat_body};
pub use lutheos::{
    LUTHEOS_API_BASE, LUTHEOS_DEFAULT_MODEL, LUTHEOS_DOCS_URL, LUTHEOS_PRIVACY_URL,
    LUTHEOS_PUBLIC_MODELS_URL, LUTHEOS_SIGN_IN_URL, LutheosHooks,
};
pub use malibu::{MALIBU_API_BASE, MALIBU_DEFAULT_MODEL, MalibuHooks, preflight_malibu_chat_model};
pub use morph::{
    MORPH_API_BASE, MORPH_DASHBOARD_URL, MORPH_DEFAULT_MODEL, MORPH_DOCS_URL,
    MORPH_PRIVILEGED_ACCESS_URL, MORPH_PUBLIC_MODELS_URL, MorphHooks,
};
use offrouter::OffRouterHooks;
pub use opengradient::{
    map_opengradient_error, opengradient_models_openai_json, shared_opengradient_service, shared_opengradient_service_existing_tor,
};
pub use openrouter::{
    OPENROUTER_API_BASE, OPENROUTER_AUTH_URL, OpenRouterHooks, OpenRouterPkceSession, OpenRouterZdrStatus,
    ensure_prompt_cache_prefix_stable, exchange_and_inspect_pkce_key, parse_openrouter_key_info,
};
pub use orbio::{OrbioGatewayHooks, parse_incognito_door_request, split_incognito_model};
pub use pearl::PearlHooks;
pub use prime::PrimeHooks;

fn hooks_for_route(route: DoorRoute, s: &CloudRouteSettings, for_inference: bool) -> Result<Box<dyn OpenAiCompatHooks>, DoorFailure> {
    Ok(match route {
        DoorRoute::PrimeInference => Box::new(PrimeHooks {
            team_id: s.prime_team_id.clone(), show_gateway_models: s.prime_show_gateway_models, ..Default::default()
        }),
        DoorRoute::OpenRouter => Box::new(OpenRouterHooks {
            allowed_hosts: s.openrouter_allowed_hosts.clone(), require_zdr: s.openrouter_require_zdr,
            allow_plugins: false, attribution_opt_in: s.openrouter_attribution, security_profile: s.security_profile,
        }),
        DoorRoute::Engy => Box::new(EngyHooks {
            require_zdr: s.engy_require_zdr, allowed_regions: s.engy_allowed_regions.clone(), request_toploc: s.engy_request_toploc,
        }),
        DoorRoute::BoundlessKey => Box::new(BoundlessKeyHooks),
        DoorRoute::DeepInfra => Box::new(DeepInfraHooks),
        DoorRoute::AkashMl => Box::new(AkashMlHooks),
        DoorRoute::Dolphin => Box::new(DolphinHooks),
        DoorRoute::Fireworks => Box::new(FireworksHooks {
            residency: s.fireworks_residency,
        }),
        DoorRoute::Fluence => Box::new(FluenceHooks),
        DoorRoute::Lutheos => Box::new(LutheosHooks),
        DoorRoute::Morph => Box::new(MorphHooks),
        DoorRoute::OffRouter => Box::new(OffRouterHooks),
        DoorRoute::Malibu => Box::new(MalibuHooks {
            attribution_opt_in: s.malibu_attribution, security_profile: s.security_profile, conversation_id: None,
        }),
        DoorRoute::Antseed => Box::new(AntseedHooks),
        DoorRoute::Chutes if for_inference && s.chutes_e2ee_enabled => return Err(DoorFailure::new(
            axum::http::StatusCode::NOT_IMPLEMENTED, "chutes_e2ee_not_configured",
            "Chutes Attested E2EE requires an attested session; refusing to silently downgrade to standard HTTPS.",
        )),
        DoorRoute::Chutes => Box::new(ChutesStandardHttpsHooks),
        DoorRoute::OrbioGateway => Box::new(OrbioGatewayHooks),
        DoorRoute::Pearl => Box::new(PearlHooks { residency: s.pearl_residency, custom_base_url: s.pearl_custom_base_url.clone() }),
        DoorRoute::Blackthorn => Box::new(BlackthornHooks {
            bridge_port: s.blackthorn_port,
            connection_mode: s.blackthorn_connection_mode,
        }),
        DoorRoute::Gray => Box::new(GrayHooks {
            routing_mode: s.gray_routing_mode, trusted_hosts: s.gray_trusted_hosts,
            exclude_relay_changes: s.gray_exclude_relay_changes, pin_ref: s.gray_pin_ref.clone(),
        }),
        _ => return Err(DoorFailure::invalid_upstream()),
    })
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedCompatRequest {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Value>,
}

/// Validates origin allowlist and applies provider-specific request hooks for callers outside `cloak-door`.
pub fn compat_prepare_request(
    route: DoorRoute, s: &CloudRouteSettings, suffix: &str, method: &str, mut body: Option<Value>,
) -> Result<PreparedCompatRequest, DoorFailure> {
    let is_inf = method.eq_ignore_ascii_case("POST");
    let hooks = hooks_for_route(route, s, is_inf)?;
    let eff_suffix = if !is_inf && suffix == "/models" {
        hooks.models_path()
    } else {
        suffix
    };
    let url = format!("{}{eff_suffix}", hooks.base_url().trim_end_matches('/'));
    hooks.validate_url(&url)?;
    if is_inf && let Some(ref mut v) = body { hooks.prepare_chat_body(v)?; }
    Ok(PreparedCompatRequest { url, headers: hooks.extra_headers(), body })
}

pub fn compat_postprocess(
    route: DoorRoute, s: &CloudRouteSettings, status: u16, is_models: bool, resp_body: &[u8],
) -> Result<Vec<u8>, DoorFailure> {
    compat_postprocess_with_evidence(route, s, status, is_models, &BTreeMap::new(), resp_body).map(|(b, _)| b)
}

pub fn compat_postprocess_with_evidence(
    route: DoorRoute, s: &CloudRouteSettings, status: u16, is_models: bool,
    resp_headers: &BTreeMap<String, String>, resp_body: &[u8],
) -> Result<(Vec<u8>, cloak_core::EvidenceStatus), DoorFailure> {
    let hooks = hooks_for_route(route, s, !is_models)?;
    if (300..400).contains(&status) {
        if route == DoorRoute::Pearl { return Err(hooks.map_http_error(status, resp_body)); }
        return Err(DoorFailure::bad_gateway("redirect_refused", "Provider HTTP redirect refused (origin-pinned transport)."));
    }
    if !(200..300).contains(&status) { return Err(hooks.map_http_error(status, resp_body)); }
    let out = if is_models {
        hooks.normalize_models(resp_body.to_vec())?
    } else {
        hooks.inspect_completion(status, resp_headers, resp_body.to_vec())?
    };
    let evidence = match (!is_models, route) {
        (true, DoorRoute::Engy) => extract_toploc_evidence(resp_headers, &out),
        (true, DoorRoute::Gray) => extract_gray_receipt_evidence(resp_headers),
        _ => cloak_core::EvidenceStatus::None,
    };
    Ok((out, evidence))
}

pub async fn compat_list_models(
    route: DoorRoute, s: &CloudRouteSettings, api_key: Option<&str>, transport: CompatTransport,
) -> Result<Vec<u8>, DoorFailure> {
    OpenAiCompatAdapter::new(hooks_for_route(route, s, false)?, transport).discover_models(api_key).await.map_err(DoorFailure::from)
}
// Only these catalog routes promise a concrete model ID on each call.
fn requested_model(route: DoorRoute, body: &[u8]) -> Option<String> {
    if !matches!(route, DoorRoute::Fluence | DoorRoute::OffRouter) { return None; }
    let request = serde_json::from_slice::<Value>(body).ok()?;
    request["model"].as_str().map(str::to_owned)
}

pub async fn compat_complete(
    route: DoorRoute, s: &CloudRouteSettings, api_key: &str, body: &[u8], transport: CompatTransport,
) -> Result<Vec<u8>, DoorFailure> {
    let adapter = OpenAiCompatAdapter::new(hooks_for_route(route, s, true)?, transport);
    let reply = adapter.complete_once(api_key, body).await?;
    if let Some(model) = requested_model(route, body) {
        let envelope = serde_json::from_slice(&reply).map_err(|_| DoorFailure::invalid_upstream())?;
        crate::chat_stream::check_envelope(&envelope, Some(&model)).map_err(|e| match e {
            crate::ChatStreamError::OtherModel => DoorFailure::bad_gateway("other_model", e.to_string()),
            _ => DoorFailure::invalid_upstream(),
        })?;
    }
    Ok(reply)
}
pub async fn compat_stream(
    route: DoorRoute, s: &CloudRouteSettings, api_key: &str, body: Vec<u8>,
    redaction_map: Option<RedactionMap>, transport: CompatTransport,
) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
    compat_stream_preflighted(route, None, s, api_key, body, redaction_map, transport).await
}

/// Runs provider-specific pre-dispatch gates before opening an upstream chat stream:
/// - Gray: blocks non-chat, unavailable, client-restricted, and missing per-offer capability routes.
/// - Malibu: enforces explicit model ID and blocks unavailable/removed/zero-slot models.
/// - OrbioGateway: refreshes live `/models` to verify exact model context/parameter/modality limits
///   and checks conservative maximum scheduled pricing against `SpendPolicy` before any POST.
pub async fn compat_stream_preflighted(
    route: DoorRoute,
    data_dir: Option<&Path>,
    s: &CloudRouteSettings,
    api_key: &str,
    body: Vec<u8>,
    redaction_map: Option<RedactionMap>,
    transport: CompatTransport,
) -> Result<mpsc::Receiver<StreamEvent>, DoorFailure> {
    let hooks = hooks_for_route(route, s, true)?;
    if let Ok(req_val) = serde_json::from_slice::<Value>(&body) {
        if route == DoorRoute::Gray {
            preflight_gray_chat_body(data_dir, &req_val, s.gray_pin_ref.as_deref(), false)?;
        } else if route == DoorRoute::Malibu {
            preflight_malibu_chat_model(data_dir, &req_val)?;
        }
    }
    let adapter = OpenAiCompatAdapter::new(hooks, transport);
    if route == DoorRoute::OrbioGateway {
        let req_val: Value = serde_json::from_slice(&body)
            .map_err(|e| DoorFailure::invalid(format!("Invalid Orbio Gateway request JSON: {e}")))?;
        let model_id = req_val
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty() && *m != "cloak-local")
            .ok_or_else(|| DoorFailure::bad_request("chat_model_required", "Choose an explicit Orbio Gateway model first."))?;
        let listed = adapter
            .discover_models((!api_key.trim().is_empty()).then_some(api_key))
            .await
            .map_err(DoorFailure::from)?;
        let models = cloak_core::parse_gateway_models(&listed)
            .map_err(|e| DoorFailure::bad_gateway("invalid_upstream_response", e.to_string()))?;
        let rec = models
            .iter()
            .find(|m| m.id == model_id)
            .ok_or_else(|| {
                DoorFailure::not_found(
                    "model_not_found",
                    format!("Orbio Gateway does not list model '{model_id}' right now."),
                )
            })?;
        cloak_core::validate_gateway_request_against_model(rec, &req_val)
            .map_err(|e| DoorFailure::unprocessable("orbio_gateway_invalid_request", e.to_string()))?;
        if s.spend_policy.enabled {
            let est_in = (body.len() as u64).div_ceil(3).max(1);
            let est_out = req_val
                .get("max_completion_tokens")
                .or_else(|| req_val.get("max_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(4_096);
            let Some(max_micro) = cloak_core::estimate_gateway_max_cost_micro_usd(rec, est_in, est_out) else {
                return Err(DoorFailure::new(
                    axum::http::StatusCode::PAYMENT_REQUIRED,
                    "budget_limit_exceeded",
                    format!("Orbio Gateway pricing for '{model_id}' is missing or unknown; blocked before sending."),
                ));
            };
            if max_micro > s.spend_policy.per_call_limit_micro_usd {
                return Err(DoorFailure::new(
                    axum::http::StatusCode::PAYMENT_REQUIRED,
                    "budget_limit_exceeded",
                    format!(
                        "Orbio Gateway worst-case quote (${:.4}) for '{model_id}' exceeds per-call cap (${:.4}).",
                        (max_micro as f64) / 1_000_000.0,
                        (s.spend_policy.per_call_limit_micro_usd as f64) / 1_000_000.0
                    ),
                ));
            }
        }
    }
    let ((tx, rx), key) = (mpsc::channel(32), api_key.to_string());
    tokio::spawn(async move {
        let model = requested_model(route, &body);
        tokio::select! {
            biased;
            () = tx.closed() => {}
            _ = adapter.stream_completion(&key, &body, model, redaction_map, tx.clone()) => {}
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
