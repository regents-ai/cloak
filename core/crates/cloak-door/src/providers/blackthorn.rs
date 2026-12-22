//! Arcium Blackthorn adapter: Direct CVM API (`https://bt-api.arcium.com/v1`) or local bridge.
use axum::http::StatusCode;
use cloak_core::{
    BLACKTHORN_DEFAULT_PORT, BLACKTHORN_DIRECT_CVM_BASE_URL, BLACKTHORN_PORTAL_URL,
    BlackthornConnectionMode, blackthorn_bridge_base_url, is_blackthorn_sealed_model,
    sanitize_blackthorn_chat_body_for_mode, validate_blackthorn_url_for_mode,
};
use serde_json::Value;
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

#[derive(Debug, Clone)]
pub struct BlackthornHooks {
    pub bridge_port: u16,
    pub connection_mode: BlackthornConnectionMode,
}
impl Default for BlackthornHooks {
    fn default() -> Self {
        Self { bridge_port: BLACKTHORN_DEFAULT_PORT, connection_mode: BlackthornConnectionMode::DirectCvm }
    }
}
impl BlackthornHooks {
    pub fn effective_port(&self) -> u16 { if self.bridge_port >= 1024 { self.bridge_port } else { BLACKTHORN_DEFAULT_PORT } }
}

impl OpenAiCompatHooks for BlackthornHooks {
    fn provider_id(&self) -> &'static str { "blackthorn" }
    fn base_url(&self) -> String {
        match self.connection_mode {
            BlackthornConnectionMode::DirectCvm => BLACKTHORN_DIRECT_CVM_BASE_URL.into(),
            BlackthornConnectionMode::LocalBridge => blackthorn_bridge_base_url(self.effective_port()),
        }
    }
    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> {
        validate_blackthorn_url_for_mode(url, self.connection_mode, self.effective_port())
            .map(|_| ()).map_err(|e| DoorFailure::forbidden("disallowed_provider_origin", e.to_string()))
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        sanitize_blackthorn_chat_body_for_mode(body, self.connection_mode)
            .map_err(|e| DoorFailure::bad_request(e.code(), e.to_string()))
    }
    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        if self.connection_mode != BlackthornConnectionMode::DirectCvm {
            return Ok(body);
        }
        let Ok(mut val) = serde_json::from_slice::<Value>(&body) else { return Ok(body); };
        if let Some(arr) = val.get_mut("data").and_then(Value::as_array_mut) {
            arr.retain(|m| {
                let cvm = m.get("modes").and_then(Value::as_array)
                    .is_some_and(|a| a.iter().any(|x| x.as_str() == Some("cvm")));
                let id = m.get("id").and_then(Value::as_str).unwrap_or_default();
                cvm || (!id.is_empty() && !is_blackthorn_sealed_model(id))
            });
            if let Ok(filtered) = serde_json::to_vec(&val) { return Ok(filtered); }
        }
        Ok(body)
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 200);
        let (suf, low, port) = (super::error_detail_suffix(&detail, 200), detail.to_ascii_lowercase(), self.effective_port());
        let direct = self.connection_mode == BlackthornConnectionMode::DirectCvm;
        let key_msg = || format!(
            "Blackthorn rejected your API key. Update your key from {BLACKTHORN_PORTAL_URL}.{suf}"
        );
        let (st, code, msg) = match status {
            400 => (StatusCode::BAD_REQUEST,
                if low.contains("too long") || low.contains("context") { "context_length_exceeded" } else { "blackthorn_invalid_request" },
                format!("Blackthorn rejected the request.{suf}")),
            401 => (StatusCode::UNAUTHORIZED, "blackthorn_key_refused", key_msg()),
            402 => (StatusCode::PAYMENT_REQUIRED, "blackthorn_credit_exhausted",
                format!("Arcium Blackthorn account credits are exhausted. Top up at {BLACKTHORN_PORTAL_URL}.{suf}")),
            404 => (StatusCode::NOT_FOUND, "blackthorn_route_not_found",
                format!("Blackthorn does not expose this route or model.{suf}")),
            411 | 413 | 431 => (StatusCode::PAYLOAD_TOO_LARGE, "request_too_large",
                format!("Request payload or headers exceed Blackthorn limits.{suf}")),
            502 if low.contains("unauthorized") || low.contains("key") || low.contains("token") => {
                (StatusCode::UNAUTHORIZED, "blackthorn_key_refused", key_msg())
            }
            502 => (StatusCode::BAD_GATEWAY, "blackthorn_upstream_error",
                if direct { format!("Arcium Blackthorn Direct CVM gateway error.{suf}") }
                else { format!("Blackthorn local bridge (127.0.0.1:{port}) could not reach the GPU engine.{suf}") }),
            503 => (StatusCode::SERVICE_UNAVAILABLE, "blackthorn_unavailable",
                if direct { format!("Arcium Blackthorn Direct CVM service is busy or unavailable.{suf}") }
                else { format!("Arcium Blackthorn bridge (127.0.0.1:{port}) is unavailable. Ensure `blackthorn serve` is running.{suf}") }),
            _ => (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), "blackthorn_upstream_error",
                format!("Blackthorn returned HTTP {status}.{suf}")),
        };
        DoorFailure::new(st, code, msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pins_loopback_and_rejects_external_origins() {
        let hooks = BlackthornHooks { bridge_port: 8000, connection_mode: BlackthornConnectionMode::LocalBridge };
        assert!(hooks.validate_url("http://127.0.0.1:8000/v1/models").is_ok());
        assert!(hooks.validate_url("http://127.0.0.1:8000/v1/chat/completions").is_ok());
        assert!(hooks.validate_url("https://bt-api.arcium.com/v1/chat/completions").is_err());
        assert!(hooks.validate_url("http://127.0.0.1:8001/v1/models").is_err());
    }

    #[test]
    fn enforces_text_only_and_maps_credit_and_overloaded_errors() {
        let hooks = BlackthornHooks { bridge_port: BLACKTHORN_DEFAULT_PORT, connection_mode: BlackthornConnectionMode::LocalBridge };
        let mut body = json!({
            "model": "qwen4-35b-a3b-bllm",
            "messages": [{"role": "user", "content": "hi"}],
            "logprobs": true,
            "stream": true
        });
        hooks.prepare_chat_body(&mut body).unwrap();
        assert!(body.get("logprobs").is_none());
        assert_eq!(body["stream"], json!(true));
        assert_eq!(hooks.map_http_error(402, br#"{"error":{"message":"out of credits"}}"#).code, "blackthorn_credit_exhausted");
        assert_eq!(hooks.map_http_error(503, b"engine busy").code, "blackthorn_unavailable");
        assert_eq!(hooks.map_http_error(502, br#"{"error":{"message":"API key refused"}}"#).code, "blackthorn_key_refused");
    }
}
