//! Antseed local P2P buyer (`http://127.0.0.1:8377/v1`) OpenAI-compatible adapter.
//!
//! Honest disclosures & security boundaries:
//! - Traffic is dispatched ONLY to the local loopback Antseed buyer (`127.0.0.1:8377`), never
//!   redirected, and never routed through Tor SOCKS to loopback.
//! - The Antseed buyer forwards requests over P2P to remote serving peers who read prompt
//!   plaintext (`PlaintextAccess::GatewayAndServingHost`, `VerificationStatus::None`).
//! - Strictly gated to `SecurityProfile::PrivateCloud` (blocked under `LocalOnly` and `AnonCloud`)
//!   with zero silent auto-failover to or from other cloud providers.

use axum::http::StatusCode;
use reqwest::Url;
use serde_json::Value;

use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

pub const ANTSEED_BUYER_API_BASE: &str = "http://127.0.0.1:8377/v1";

#[derive(Debug, Clone, Default)]
pub struct AntseedHooks;

impl OpenAiCompatHooks for AntseedHooks {
    fn provider_id(&self) -> &'static str {
        "antseed"
    }

    fn base_url(&self) -> String {
        ANTSEED_BUYER_API_BASE.into()
    }

    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> {
        let parsed = Url::parse(url).map_err(|_| {
            DoorFailure::new(
                StatusCode::FORBIDDEN,
                "disallowed_provider_origin",
                "Antseed buyer URL is invalid.",
            )
        })?;
        let is_loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
        let port_ok = parsed.port() == Some(8377);
        let scheme_ok = parsed.scheme() == "http";
        let creds_clean = parsed.username().is_empty() && parsed.password().is_none();
        let path_ok = matches!(parsed.path(), "/v1/models" | "/v1/chat/completions");
        if !(scheme_ok && is_loopback && port_ok && creds_clean && path_ok) {
            return Err(DoorFailure::new(
                StatusCode::FORBIDDEN,
                "disallowed_provider_origin",
                "Antseed DoorRoute is pinned strictly to loopback http://127.0.0.1:8377/v1.",
            ));
        }
        Ok(())
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let Some(obj) = body.as_object_mut() else {
            return Err(DoorFailure::unreadable_request(
                "Antseed request body must be a JSON object.",
            ));
        };
        if let Some(model) = obj.get("model").and_then(Value::as_str) {
            let trimmed = model.trim();
            if trimmed.is_empty() {
                return Err(DoorFailure::new(
                    StatusCode::BAD_REQUEST,
                    "antseed_model_required",
                    "Specify a model or peerId@service route offered by your running Antseed buyer.",
                ));
            }
            if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(DoorFailure::new(
                    StatusCode::BAD_REQUEST,
                    "antseed_invalid_route",
                    "Antseed model or peerId@service route must not contain whitespace or control characters.",
                ));
            }
            if let Some((peer, service)) = trimmed.split_once('@')
                && (peer.is_empty() || service.is_empty() || service.contains('@'))
            {
                return Err(DoorFailure::new(
                    StatusCode::BAD_REQUEST,
                    "antseed_invalid_route",
                    "Pinned Antseed routes must use peerId@service with non-empty peer and service IDs.",
                ));
            }
            if trimmed != model {
                obj.insert("model".into(), Value::String(trimmed.to_string()));
            }
        }
        Ok(())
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
            .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(512).collect());
        let short_detail: String = detail.chars().take(200).collect();
        let suffix = if short_detail.trim().is_empty() {
            String::new()
        } else {
            format!(" ({short_detail})")
        };
        match status {
            500 | 502 | 503
                if detail.contains("@antseed/antseed-verifier")
                    && detail.contains("version-locked") =>
            {
                let msg = if let Some((pinned, installed)) =
                    cloak_core::antseed_mcp::parse_verifier_mismatch_error(&detail)
                {
                    match installed {
                        Some(inst) => format!(
                            "@antseed/antseed-verifier is version-locked to {pinned} ({inst} installed). \
                             Prepare or repair the pinned verifier in Work → Antseed → Use."
                        ),
                        None => format!(
                            "@antseed/antseed-verifier@{pinned} is not installed. \
                             Prepare the pinned verifier in Work → Antseed → Use."
                        ),
                    }
                } else {
                    "Prepare the pinned verifier and restart the buyer with verification required in Work → Antseed → Use.".into()
                };
                DoorFailure::new(StatusCode::BAD_GATEWAY, "antseed_verifier_mismatch", msg)
            }
            500 | 502 | 503 if detail.contains("failed required verification") => DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "antseed_verification_failed",
                "Antseed couldn’t verify the selected seller.",
            ),
            402 => DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "antseed_deposit_exhausted",
                format!(
                    "Antseed Base USDC buyer deposit is empty or too low. Top up your buyer deposit in Work → Antseed → Use.{suffix}"
                ),
            ),
            404 => DoorFailure::new(
                StatusCode::NOT_FOUND,
                "antseed_model_not_found",
                format!("No connected Antseed peer currently serves the requested model.{suffix}"),
            ),
            408 | 504 => DoorFailure::new(
                StatusCode::GATEWAY_TIMEOUT,
                "antseed_peer_timeout",
                format!("Antseed serving peer timed out before completing the reply.{suffix}"),
            ),
            429 => DoorFailure::new(
                StatusCode::TOO_MANY_REQUESTS,
                "antseed_peer_at_capacity",
                format!(
                    "Pinned Antseed peer is at full concurrency. Pick another offer with spare capacity.{suffix}"
                ),
            ),
            502 | 503 => DoorFailure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "antseed_buyer_unavailable",
                format!(
                    "Antseed local buyer (127.0.0.1:8377) is unavailable. Start the buyer in Work → Antseed → Use.{suffix}"
                ),
            ),
            _ => DoorFailure::new(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                "antseed_upstream_error",
                format!("Antseed buyer returned HTTP {status}.{suffix}"),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_strictly_to_loopback_8377() {
        let hooks = AntseedHooks;
        assert!(
            hooks
                .validate_url("http://127.0.0.1:8377/v1/models")
                .is_ok()
        );
        assert!(
            hooks
                .validate_url("http://127.0.0.1:8377/v1/chat/completions")
                .is_ok()
        );
        for bad in [
            "https://api.antseed.ai/v1/chat/completions",
            "http://127.0.0.1:8378/v1/chat/completions",
            "http://127.0.0.1:8377/v1/admin",
            "http://user@127.0.0.1:8377/v1/models",
            "https://127.0.0.1:8377/v1/models",
        ] {
            assert!(hooks.validate_url(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn maps_402_429_503_and_504_honestly() {
        let hooks = AntseedHooks;
        let e402 = hooks.map_http_error(402, br#"{"error":{"message":"low deposit"}}"#);
        assert_eq!(e402.code, "antseed_deposit_exhausted");
        let e429 = hooks.map_http_error(429, br#"{"message":"busy"}"#);
        assert_eq!(e429.code, "antseed_peer_at_capacity");
        let e503 = hooks.map_http_error(503, b"");
        assert_eq!(e503.code, "antseed_buyer_unavailable");
        let e504 = hooks.map_http_error(504, b"");
        assert_eq!(e504.code, "antseed_peer_timeout");

        let e_drift = hooks.map_http_error(
            502,
            b"Pinned peer 0c90fa28fa0c0123456789abcdef0123456789ab failed required verification (verifier not prepared: Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13 but version 0.1.14 is installed.)",
        );
        assert_eq!(e_drift.code, "antseed_verifier_mismatch");
        assert!(e_drift.message.contains("0.1.13"));
        assert!(e_drift.message.contains("0.1.14"));

        let e_verify = hooks.map_http_error(502, b"Pinned peer 0c90 failed required verification");
        assert_eq!(e_verify.code, "antseed_verification_failed");

        let e_json_drift = hooks.map_http_error(
            502,
            br#"{"error":{"message":"Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13 but version 0.1.14 is installed."}}"#,
        );
        assert_eq!(e_json_drift.code, "antseed_verifier_mismatch");
        assert!(e_json_drift.message.contains("0.1.13"));
        assert!(e_json_drift.message.contains("0.1.14"));
    }

    #[test]
    fn validates_pinned_peer_service_routes() {
        let hooks = AntseedHooks;
        let mut ok_pinned = serde_json::json!({ "model": "peer123@qwen3.5-9b" });
        assert!(hooks.prepare_chat_body(&mut ok_pinned).is_ok());
        let mut ok_trimmed = serde_json::json!({ "model": " qwen3.5-9b " });
        assert!(hooks.prepare_chat_body(&mut ok_trimmed).is_ok());
        assert_eq!(ok_trimmed["model"], "qwen3.5-9b");
        for bad in ["@qwen3.5-9b", "peer123@", "a@b@c", "peer 123@qwen"] {
            let mut body = serde_json::json!({ "model": bad });
            let err = hooks.prepare_chat_body(&mut body).unwrap_err();
            assert_eq!(err.code, "antseed_invalid_route", "bad route: {bad}");
        }
    }
}
