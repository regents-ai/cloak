//! Antseed local P2P buyer (`http://127.0.0.1:8377/v1`) OpenAI-compatible adapter.
use std::collections::BTreeMap;
use axum::http::StatusCode;
use reqwest::Url;
use serde_json::Value;
use crate::{error::DoorFailure, openai_compat::OpenAiCompatHooks};

pub const ANTSEED_BUYER_API_BASE: &str = "http://127.0.0.1:8377/v1";

fn is_clock_sync_discovery_error(low: &str) -> bool {
    (low.contains("clock") && (low.contains("sync") || low.contains("skew") || low.contains("time")))
        || (low.contains("timestamp")
            && (low.contains("clock")
                || low.contains("sync")
                || low.contains("skew")
                || low.contains("metadata")))
}

fn is_endpoint_not_served_error(low: &str) -> bool {
    low.contains("endpoint_not_served")
        || low.contains("endpoint not served")
        || (low.contains("method") && low.contains("not served"))
}

#[derive(Debug, Clone, Default)]
pub struct AntseedHooks;

impl OpenAiCompatHooks for AntseedHooks {
    fn provider_id(&self) -> &'static str { "antseed" }
    fn base_url(&self) -> String { ANTSEED_BUYER_API_BASE.into() }
    fn validate_url(&self, url: &str) -> Result<(), DoorFailure> {
        let p = Url::parse(url).map_err(|_| DoorFailure::forbidden("disallowed_provider_origin", "Antseed buyer URL is invalid."))?;
        let ok = p.scheme() == "http" && matches!(p.host_str(), Some("127.0.0.1" | "localhost")) && p.port() == Some(8377)
            && p.username().is_empty() && p.password().is_none() && matches!(p.path(), "/v1/models" | "/v1/chat/completions");
        ok.then_some(()).ok_or_else(|| DoorFailure::forbidden(
            "disallowed_provider_origin", "Antseed DoorRoute is pinned strictly to loopback http://127.0.0.1:8377/v1.",
        ))
    }
    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::require_json_object(body, "Antseed request body must be a JSON object.")?;
        if let Some(model) = obj.get("model").and_then(Value::as_str) {
            let t = model.trim();
            if t.is_empty() {
                return Err(DoorFailure::bad_request(
                    "antseed_model_required", "Specify a model or peerId@service route offered by your running Antseed buyer.",
                ));
            }
            if t.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(DoorFailure::bad_request(
                    "antseed_invalid_route", "Antseed model or peerId@service route must not contain whitespace or control characters.",
                ));
            }
            if let Some((peer, svc)) = t.split_once('@') && (peer.is_empty() || svc.is_empty() || svc.contains('@')) {
                return Err(DoorFailure::bad_request(
                    "antseed_invalid_route", "Pinned Antseed routes must use peerId@service with non-empty peer and service IDs.",
                ));
            }
            if t != model { obj.insert("model".into(), Value::String(t.to_string())); }
        }
        Ok(())
    }
    fn inspect_completion(
        &self,
        _status: u16,
        headers: &BTreeMap<String, String>,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, DoorFailure> {
        self.check_chat_headers(headers)?;
        let envelope: Value = serde_json::from_slice(&body).map_err(|_| {
            DoorFailure::bad_gateway(
                "antseed_invalid_completion",
                "Antseed buyer returned unreadable completion JSON.",
            )
        })?;
        crate::chat_stream::check_envelope(&envelope, None)
            .map_err(|err| DoorFailure::bad_gateway("provider_stream_error", err.to_string()))?;
        Ok(body)
    }
    fn map_http_error(&self, status: u16, body: &[u8]) -> DoorFailure {
        let detail = super::extract_error_detail(body, 512);
        let suf = super::error_detail_suffix(&detail, 200);
        if matches!(status, 500 | 502 | 503) && detail.contains("@antseed/antseed-verifier") && detail.contains("version-locked") {
            let msg = match cloak_core::antseed_mcp::parse_verifier_mismatch_error(&detail) {
                Some((pin, Some(inst))) => format!(
                    "@antseed/antseed-verifier is version-locked to {pin} ({inst} installed). \
                     Prepare or repair the pinned verifier in Work → Antseed → Use."
                ),
                Some((pin, None)) => format!(
                    "@antseed/antseed-verifier@{pin} is not installed. Prepare the pinned verifier in Work → Antseed → Use."
                ),
                None => "Prepare the pinned verifier and restart the buyer with verification required in Work → Antseed → Use.".into(),
            };
            return DoorFailure::bad_gateway("antseed_verifier_mismatch", msg);
        }
        if matches!(status, 500 | 502 | 503) && detail.contains("failed required verification") {
            return DoorFailure::bad_gateway("antseed_verification_failed", "Antseed couldn’t verify the selected seller.");
        }
        let low = detail.to_ascii_lowercase();
        if status == 400
            && (low.contains("context_length")
                || low.contains("context length")
                || low.contains("maximum context"))
        {
            return DoorFailure::bad_request(
                "context_length_exceeded",
                format!("Prompt exceeds the selected Antseed model’s context window.{suf}"),
            );
        }
        if low.contains("maxstreambufferbytes")
            || (low.contains("buffer") && (low.contains("limit") || low.contains("exceeded")))
        {
            return DoorFailure::bad_gateway(
                "antseed_stream_buffer_limit",
                format!("Antseed buyer stopped the stream at its safety buffer limit.{suf}"),
            );
        }
        let (st, code, msg) = match status {
            400 | 404 | 405 if is_endpoint_not_served_error(&low) => (
                StatusCode::from_u16(status).unwrap_or(StatusCode::NOT_FOUND),
                "antseed_endpoint_not_served",
                format!(
                    "Selected Antseed seller does not serve this endpoint or protocol. \
                     Pick a compatible offer.{suf}"
                ),
            ),
            400 => (StatusCode::BAD_REQUEST, "antseed_invalid_request",
                format!("Antseed rejected the request.{suf}")),
            402 if low.contains("spend_limit_reached") => (StatusCode::PAYMENT_REQUIRED, "antseed_spend_limit_reached",
                format!("Antseed gateway spend limit reached. Top-ups only add credits and never raise spend limits.{suf}")),
            402 => (
                StatusCode::PAYMENT_REQUIRED,
                "antseed_deposit_exhausted",
                format!(
                    "Antseed Base USDC buyer deposit is empty or too low. \
                     Top up with x402, Base USDC QR, or Card in Work → Antseed → Use.{suf}"
                ),
            ),
            403 if low.contains("topup_not_allowed") => (StatusCode::FORBIDDEN, "antseed_topup_not_allowed",
                format!("x402 top-ups are disabled on this Antseed gateway API key.{suf}")),
            403 if low.contains("model_not_allowed") => (StatusCode::FORBIDDEN, "antseed_model_not_allowed",
                format!("Antseed gateway routing policy does not allow the requested model.{suf}")),
            404 => (StatusCode::NOT_FOUND, "antseed_model_not_found",
                format!("No connected Antseed peer currently serves the requested model.{suf}")),
            408 | 504 => (StatusCode::GATEWAY_TIMEOUT, "antseed_peer_timeout",
                format!("Antseed serving peer timed out before completing the reply.{suf}")),
            429 if low.contains("channel_reserve_in_flight") => (
                StatusCode::TOO_MANY_REQUESTS,
                "antseed_channel_reserve_in_flight",
                format!(
                    "An Antseed payment channel reserve is already in flight on this seller. \
                     Wait for it to finish before retrying.{suf}"
                ),
            ),
            429 if low.contains("free_tier_exhausted") => (StatusCode::TOO_MANY_REQUESTS, "antseed_free_tier_exhausted",
                format!("Free Antseed seller rate limit reached. Try another free model or add USDC funds.{suf}")),
            429 => (StatusCode::TOO_MANY_REQUESTS, "antseed_peer_at_capacity",
                format!("Pinned Antseed peer is at full concurrency. Pick another offer with spare capacity.{suf}")),
            501 if low.contains("topup_unavailable") => (StatusCode::NOT_IMPLEMENTED, "antseed_topup_unavailable",
                format!("Antseed gateway x402 top-ups are off or require @antseed/cli 0.1.289+.{suf}")),
            502 if is_clock_sync_discovery_error(&low) => (
                StatusCode::BAD_GATEWAY,
                "antseed_clock_skew",
                format!(
                    "Antseed discovery rejected signed peer metadata timestamps. \
                     Check your system clock sync and retry.{suf}"
                ),
            ),
            502 | 503 => (
                StatusCode::SERVICE_UNAVAILABLE,
                "antseed_buyer_unavailable",
                format!(
                    "Antseed local buyer (127.0.0.1:8377) is unavailable. \
                     Start the buyer or gateway in Work → Antseed → Use.{suf}"
                ),
            ),
            _ => (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), "antseed_upstream_error",
                format!("Antseed buyer returned HTTP {status}.{suf}")),
        };
        DoorFailure::new(st, code, msg)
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
