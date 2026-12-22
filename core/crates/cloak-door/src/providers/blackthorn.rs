//! Arcium Blackthorn (`http://127.0.0.1:<port>/v1` -> `https://bt-api.arcium.com`) adapter.
use axum::http::StatusCode;
use cloak_core::{
    BLACKTHORN_DEFAULT_PORT, BLACKTHORN_PORTAL_URL, blackthorn_bridge_base_url,
    sanitize_blackthorn_chat_body, validate_blackthorn_bridge_url,
};
use serde_json::Value;
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

#[derive(Debug, Clone)]
pub struct BlackthornHooks { pub bridge_port: u16 }
impl Default for BlackthornHooks { fn default() -> Self { Self { bridge_port: BLACKTHORN_DEFAULT_PORT } } }
impl BlackthornHooks {
    pub fn effective_port(&self) -> u16 { if self.bridge_port >= 1024 { self.bridge_port } else { BLACKTHORN_DEFAULT_PORT } }
}

impl OpenAiCompatHooks for BlackthornHooks {
    fn provider_id(&self) -> &'static str { "blackthorn" }
    fn base_url(&self) -> String { blackthorn_bridge_base_url(self.effective_port()) }
    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> {
        validate_blackthorn_bridge_url(url, self.effective_port())
            .map(|_| ()).map_err(|e| DoorFailure::forbidden("disallowed_provider_origin", e.to_string()))
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        sanitize_blackthorn_chat_body(body).map_err(|e| DoorFailure::bad_request(e.code(), e.to_string()))
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 200);
        let (suf, low, port) = (super::error_detail_suffix(&detail, 200), detail.to_ascii_lowercase(), self.effective_port());
        let key_msg = || format!(
            "Blackthorn rejected your API key. Run `blackthorn login` or update your key from {BLACKTHORN_PORTAL_URL}.{suf}"
        );
        let (st, code, msg) = match status {
            400 => (StatusCode::BAD_REQUEST,
                if low.contains("too long") || low.contains("context") { "context_length_exceeded" } else { "blackthorn_invalid_request" },
                format!("Blackthorn rejected the request.{suf}")),
            401 => (StatusCode::UNAUTHORIZED, "blackthorn_key_refused", key_msg()),
            402 => (StatusCode::PAYMENT_REQUIRED, "blackthorn_credit_exhausted",
                format!("Arcium Blackthorn account credits are exhausted. Top up at {BLACKTHORN_PORTAL_URL}.{suf}")),
            404 => (StatusCode::NOT_FOUND, "blackthorn_route_not_found",
                format!("Blackthorn local bridge does not expose this route or model.{suf}")),
            411 | 413 | 431 => (StatusCode::PAYLOAD_TOO_LARGE, "request_too_large",
                format!("Request payload or headers exceed Blackthorn limits.{suf}")),
            502 if low.contains("unauthorized") || low.contains("key") || low.contains("token") => {
                (StatusCode::UNAUTHORIZED, "blackthorn_key_refused", key_msg())
            }
            502 => (StatusCode::BAD_GATEWAY, "blackthorn_upstream_error",
                format!("Blackthorn local bridge (127.0.0.1:{port}) could not reach the GPU engine.{suf}")),
            503 => (StatusCode::SERVICE_UNAVAILABLE, "blackthorn_unavailable",
                format!(
                    "Arcium Blackthorn bridge (127.0.0.1:{port}) or GPU engine is busy/unavailable. {}",
                    format_args!("Ensure `blackthorn serve` is running.{suf}"),
                )),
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
        let hooks = BlackthornHooks { bridge_port: 8000 };
        assert!(
            hooks
                .validate_url("http://127.0.0.1:8000/v1/models")
                .is_ok()
        );
        assert!(
            hooks
                .validate_url("http://127.0.0.1:8000/v1/chat/completions")
                .is_ok()
        );
        assert!(
            hooks
                .validate_url("https://bt-api.arcium.com/v1/chat/completions")
                .is_err()
        );
        assert!(
            hooks
                .validate_url("http://127.0.0.1:8001/v1/models")
                .is_err()
        );
    }

    #[test]
    fn enforces_text_only_and_maps_credit_and_overloaded_errors() {
        let hooks = BlackthornHooks::default();
        let mut body = json!({
            "model": "qwen4-35b-a3b-bllm",
            "messages": [{"role": "user", "content": "hi"}],
            "logprobs": true,
            "stream": true
        });
        hooks.prepare_chat_body(&mut body).unwrap();
        assert!(body.get("logprobs").is_none());
        assert_eq!(body["stream"], json!(true));

        let e402 = hooks.map_http_error(402, br#"{"error":{"message":"out of credits"}}"#);
        assert_eq!(e402.code, "blackthorn_credit_exhausted");
        let e503 = hooks.map_http_error(503, b"engine busy");
        assert_eq!(e503.code, "blackthorn_unavailable");
        let e502_key = hooks.map_http_error(502, br#"{"error":{"message":"API key refused"}}"#);
        assert_eq!(e502_key.code, "blackthorn_key_refused");
    }
}
