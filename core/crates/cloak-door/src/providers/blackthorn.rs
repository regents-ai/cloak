//! Arcium Blackthorn OpenAI-compatible provider adapter supporting both:
//! - Direct CVM API (`https://bt-api.arcium.com/v1` — Intel TDX CVM + NVIDIA Blackwell B300 CC,
//!   default zero-setup mode, Tor-capable, CVM models such as DeepSeek V4.1 Flash 1214).
//! - Local CLI sealing bridge (`http://127.0.0.1:<port>/v1` via `blackthorn serve` —
//!   GPU-only CC + 3-party MPC Sealed mode and client-attested CVM mode).
//! - Hard-blocked under `SecurityProfile::LocalOnly`, `SecurityProfile::AnonCloud`,
//!   and `OfflineSession`, with zero silent failover to or from other providers.

use axum::http::StatusCode;
use cloak_core::{
    BLACKTHORN_DEFAULT_PORT, BLACKTHORN_DIRECT_CVM_BASE_URL, BLACKTHORN_PORTAL_URL,
    BlackthornConnectionMode, blackthorn_bridge_base_url, sanitize_blackthorn_chat_body_for_mode,
    validate_blackthorn_url_for_mode,
};
use serde_json::{Value, json};

use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

#[derive(Debug, Clone)]
pub struct BlackthornHooks {
    pub bridge_port: u16,
    pub connection_mode: BlackthornConnectionMode,
}

impl Default for BlackthornHooks {
    fn default() -> Self {
        Self {
            bridge_port: BLACKTHORN_DEFAULT_PORT,
            connection_mode: BlackthornConnectionMode::DirectCvm,
        }
    }
}

impl BlackthornHooks {
    pub fn effective_port(&self) -> u16 {
        if self.bridge_port >= 1024 {
            self.bridge_port
        } else {
            BLACKTHORN_DEFAULT_PORT
        }
    }
}

impl OpenAiCompatHooks for BlackthornHooks {
    fn provider_id(&self) -> &'static str {
        "blackthorn"
    }

    fn base_url(&self) -> String {
        match self.connection_mode {
            BlackthornConnectionMode::DirectCvm => BLACKTHORN_DIRECT_CVM_BASE_URL.into(),
            BlackthornConnectionMode::LocalBridge => {
                blackthorn_bridge_base_url(self.effective_port())
            }
        }
    }

    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> {
        validate_blackthorn_url_for_mode(url, self.connection_mode, self.effective_port())
            .map(|_| ())
            .map_err(|e| {
                DoorFailure::new(
                    StatusCode::FORBIDDEN,
                    "disallowed_provider_origin",
                    e.to_string(),
                )
            })
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        sanitize_blackthorn_chat_body_for_mode(body, self.connection_mode)
            .map_err(|e| DoorFailure::new(StatusCode::BAD_REQUEST, e.code(), e.to_string()))
    }

    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        if self.connection_mode != BlackthornConnectionMode::DirectCvm {
            return Ok(body);
        }
        let Ok(mut root) = serde_json::from_slice::<Value>(&body) else {
            return Ok(body);
        };
        if let Some(arr) = root.get_mut("data").and_then(Value::as_array_mut) {
            let filtered: Vec<Value> = arr
                .iter()
                .filter(|m| {
                    m.get("modes")
                        .and_then(Value::as_array)
                        .is_none_or(|modes| modes.iter().any(|x| x.as_str() == Some("cvm")))
                })
                .cloned()
                .collect();
            if !filtered.is_empty() {
                *arr = filtered;
            }
            if root.get("object").is_none() {
                root["object"] = json!("list");
            }
            if let Ok(encoded) = serde_json::to_vec(&root) {
                return Ok(encoded);
            }
        }
        Ok(body)
    }

    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .or_else(|| v.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(200).collect());
        let suffix = if detail.trim().is_empty() {
            String::new()
        } else {
            format!(" ({detail})")
        };
        let lower = detail.to_ascii_lowercase();
        let port = self.effective_port();
        match status {
            400 => {
                let code = if lower.contains("too long") || lower.contains("context") {
                    "context_length_exceeded"
                } else {
                    "blackthorn_invalid_request"
                };
                DoorFailure::new(
                    StatusCode::BAD_REQUEST,
                    code,
                    format!("Blackthorn rejected the request.{suffix}"),
                )
            }
            401 => DoorFailure::new(
                StatusCode::UNAUTHORIZED,
                "blackthorn_key_refused",
                format!(
                    "Blackthorn rejected your API key. Run `blackthorn login` or update \
                     your key from {BLACKTHORN_PORTAL_URL}.{suffix}"
                ),
            ),
            402 => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "blackthorn_credit_exhausted",
                format!(
                    "Arcium Blackthorn account credits are exhausted. Top up at {BLACKTHORN_PORTAL_URL}.{suffix}"
                ),
            ),
            404 => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "blackthorn_route_not_found",
                format!("Blackthorn local bridge does not expose this route or model.{suffix}"),
            ),
            411 | 413 | 431 => DoorFailure::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request_too_large",
                format!("Request payload or headers exceed Blackthorn limits.{suffix}"),
            ),
            502 => {
                let key_refused = lower.contains("unauthorized")
                    || lower.contains("key")
                    || lower.contains("token");
                DoorFailure::new(
                    if key_refused {
                        StatusCode::UNAUTHORIZED
                    } else {
                        StatusCode::BAD_GATEWAY
                    },
                    if key_refused {
                        "blackthorn_key_refused"
                    } else {
                        "blackthorn_upstream_error"
                    },
                    if key_refused {
                        format!(
                            "Blackthorn rejected your API key. Run `blackthorn login` or update \
                             your key from {BLACKTHORN_PORTAL_URL}.{suffix}"
                        )
                    } else {
                        format!(
                            "Blackthorn local bridge (127.0.0.1:{port}) could not reach the GPU engine.{suffix}"
                        )
                    },
                )
            }
            503 => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "blackthorn_unavailable",
                if self.connection_mode == BlackthornConnectionMode::DirectCvm {
                    format!(
                        "Arcium Blackthorn Direct CVM API (bt-api.arcium.com) is busy or \
                         unavailable.{suffix}"
                    )
                } else {
                    format!(
                        "Arcium Blackthorn bridge (127.0.0.1:{port}) or GPU engine is \
                         busy/unavailable. Ensure `blackthorn serve` is running.{suffix}"
                    )
                },
            ),
            _ => DoorFailure::new(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                "blackthorn_upstream_error",
                format!("Blackthorn returned HTTP {status}.{suffix}"),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pins_loopback_and_rejects_external_origins() {
        let hooks = BlackthornHooks {
            bridge_port: 8000,
            connection_mode: BlackthornConnectionMode::LocalBridge,
        };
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
        let hooks = BlackthornHooks {
            bridge_port: BLACKTHORN_DEFAULT_PORT,
            connection_mode: BlackthornConnectionMode::LocalBridge,
        };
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
