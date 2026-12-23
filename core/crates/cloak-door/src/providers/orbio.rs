//! Orbio Gateway (`https://api.orbio.so/api/v1`) and Orbio Incognito Door adapters.
use cloak_core::orbio::{
    DEFAULT_ORBIO_PHALA_MODEL, ORBIO_API_V1_BASE, OrbioServingProvider,
    policy::validate_incognito_openai_compat_request, qualified_incognito_model_id, split_incognito_model_id,
};
use serde_json::Value;
use crate::error::DoorFailure;

super::simple_compat_hooks!(OrbioGatewayHooks, "orbio_gateway", ORBIO_API_V1_BASE);

pub fn parse_incognito_door_request(openai_body: &[u8]) -> Result<(OrbioServingProvider, String, String, Option<u32>), DoorFailure> {
    let body: Value = serde_json::from_slice(openai_body)
        .map_err(|_| DoorFailure::unreadable_request("Orbio Incognito body must be valid JSON"))?;
    let (prompt, max_tokens) = validate_incognito_openai_compat_request(&body)
        .map_err(|e| DoorFailure::unprocessable(e.code(), e.to_string()))?;
    let default_model = qualified_incognito_model_id(OrbioServingProvider::Phala, DEFAULT_ORBIO_PHALA_MODEL);
    let raw_model = body.get("model").and_then(Value::as_str).map(str::trim)
        .filter(|s| !s.is_empty() && *s != "cloak-local").unwrap_or(default_model.as_str());
    let (provider, model) = split_incognito_model(raw_model);
    Ok((provider, model, prompt, max_tokens))
}
pub fn split_incognito_model(raw: &str) -> (OrbioServingProvider, String) { split_incognito_model_id(raw) }

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use serde_json::json;

    #[test]
    fn incognito_door_request_fails_closed_with_422_on_unsupported_features() {
        let streaming = serde_json::to_vec(&json!({
            "model": "near/deepseek-ai/DeepSeek-V3.1",
            "stream": true,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .unwrap();
        let err = parse_incognito_door_request(&streaming).unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.code, "capability_unsupported");

        let valid = serde_json::to_vec(&json!({
            "model": "orbio-private/orbio/deepseek-v4.1-flash-uncensored",
            "max_tokens": 256,
            "messages": [{"role": "user", "content": "Review this contract clause"}]
        }))
        .unwrap();
        let (prov, model, prompt, max_tok) = parse_incognito_door_request(&valid).unwrap();
        assert_eq!(prov, OrbioServingProvider::OrbioPrivate);
        assert_eq!(model, "orbio/deepseek-v4.1-flash-uncensored");
        assert_eq!(prompt, "Review this contract clause");
        assert_eq!(max_tok, Some(256));

        // Native single-slash phala/* model IDs MUST NOT lose their `phala/` prefix or be double-prefixed.
        let native_phala = serde_json::to_vec(&json!({
            "model": "phala/deepseek-v4.1-flash-1017-uncensored",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .unwrap();
        let (prov2, model2, _, _) = parse_incognito_door_request(&native_phala).unwrap();
        assert_eq!(prov2, OrbioServingProvider::Phala);
        assert_eq!(model2, "phala/deepseek-v4.1-flash-1017-uncensored");
        assert_eq!(
            qualified_incognito_model_id(OrbioServingProvider::Phala, "phala/deepseek-v4.1-flash-1017-uncensored"),
            "phala/deepseek-v4.1-flash-1017-uncensored"
        );
    }
}
