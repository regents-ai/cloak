//! Boundless API key (`https://api.inference.boundless.network/v1`) and
//! Boundless Base x402 (`https://api.inference.boundless.network/x402/v1`) adapters.
//!
//! Uses `cloak_core::boundless` exact EIP-3009 review/signing with envelope-derived caps
//! (up to `PROTOCOL_MAX_MICRO_USD = $1,000`) and strict `response_capped` / `refund_capped`
//! verification. Never constructs an unconfigured `reqwest::Client::new()`.

use std::time::Duration;

use axum::http::StatusCode;
use cloak_core::boundless::{self, Approval, Approved, Envelope, Quote, Refund, Response};
use cloak_core::{
    BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH, SURPLUS_BASE_NETWORK,
    build_boundless_x402_headers, is_allowed_boundless_x402_url,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::error::DoorFailure;
use crate::openai_compat::OpenAiCompatHooks;

pub const BOUNDLESS_KEY_API_BASE: &str = "https://api.inference.boundless.network/v1";
const MAX_CHALLENGE_BYTES: usize = 65_536;
const MAX_MODELS_BYTES: usize = 2 * 1024 * 1024;
const MAX_COMPLETION_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct BoundlessKeyHooks;

impl OpenAiCompatHooks for BoundlessKeyHooks {
    fn provider_id(&self) -> &'static str {
        "boundless_key"
    }

    fn base_url(&self) -> String {
        BOUNDLESS_KEY_API_BASE.into()
    }
}

#[derive(Debug, Clone)]
pub struct ReviewedBoundlessQuote {
    pub quote: Quote,
    pub approval: Approval,
}

#[derive(Debug, Clone)]
pub struct BoundlessX402Outcome {
    pub body: Vec<u8>,
    pub text: String,
    pub payment_response: Option<Response>,
    pub gross_micro_usd: u64,
    pub refund: Option<Refund>,
}

/// Strictly allowlisted HTTP client for Boundless Base x402 (`api.inference.boundless.network`).
#[derive(Clone)]
pub struct BoundlessX402Client {
    client: reqwest::Client,
    via_tor: bool,
}

impl BoundlessX402Client {
    pub fn direct() -> Result<Self, DoorFailure> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| {
                DoorFailure::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "boundless_client_error",
                    format!("Could not build Boundless HTTPS client: {e}"),
                )
            })?;
        Ok(Self {
            client,
            via_tor: false,
        })
    }

    pub fn with_client(client: reqwest::Client, via_tor: bool) -> Self {
        Self { client, via_tor }
    }

    pub fn via_tor(&self) -> bool {
        self.via_tor
    }

    pub async fn fetch_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let url = format!("{BOUNDLESS_X402_API_ORIGIN}/x402/v1/models");
        let parsed = is_allowed_boundless_x402_url(&url).map_err(|e| {
            DoorFailure::new(
                StatusCode::FORBIDDEN,
                "boundless_url_blocked",
                e.to_string(),
            )
        })?;
        let resp = self
            .client
            .get(parsed)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|e| Self::transport_err("fetch Boundless x402 models", e))?;
        let status = resp.status();
        let bytes = read_bounded_response(resp, MAX_MODELS_BYTES).await?;
        if !status.is_success() {
            return Err(DoorFailure::new(
                StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
                "boundless_models_failed",
                format!(
                    "Boundless x402 model list failed (HTTP {}).",
                    status.as_u16()
                ),
            ));
        }
        Ok(bytes)
    }

    pub async fn request_quote(
        &self,
        body_json: String,
        envelope: Envelope,
        reservation_id: String,
        reserved_micro_usd: u64,
    ) -> Result<ReviewedBoundlessQuote, DoorFailure> {
        let prepared = envelope.prepare(body_json).map_err(|msg| {
            DoorFailure::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "boundless_invalid_request",
                msg,
            )
        })?;
        let url = format!("{BOUNDLESS_X402_API_ORIGIN}{BOUNDLESS_X402_CHAT_PATH}");
        let parsed = is_allowed_boundless_x402_url(&url).map_err(|e| {
            DoorFailure::new(
                StatusCode::FORBIDDEN,
                "boundless_url_blocked",
                e.to_string(),
            )
        })?;
        let headers = to_header_map(build_boundless_x402_headers(None))?;
        let resp = self
            .client
            .post(parsed)
            .headers(headers)
            .body(prepared.body.clone())
            .send()
            .await
            .map_err(|e| Self::transport_err("request Boundless x402 quote", e))?;
        let status = resp.status().as_u16();
        let required = resp
            .headers()
            .get("payment-required")
            .or_else(|| resp.headers().get("x-payment-required"))
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let challenge_bytes = read_bounded_response(resp, MAX_CHALLENGE_BYTES).await?;
        if status != 402 {
            let code = match status {
                429 => "rate_limited",
                503 => "boundless_unavailable",
                _ => "boundless_not_paid",
            };
            return Err(DoorFailure::new(
                StatusCode::from_u16(status).unwrap_or(StatusCode::CONFLICT),
                code,
                format!("No payment quote from Boundless (HTTP {status}). No payment sent."),
            ));
        }
        let required = required.ok_or_else(|| {
            DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "boundless_quote_missing",
                "Boundless returned HTTP 402 without a PAYMENT-REQUIRED quote header. No payment sent.",
            )
        })?;
        let challenge_body = String::from_utf8(challenge_bytes).map_err(|_| {
            DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "boundless_quote_unreadable",
                "Boundless returned a non-UTF-8 payment quote. No payment sent.",
            )
        })?;
        let quote = Quote {
            body: prepared.body,
            envelope,
            request_hash: prepared.request_hash,
            required,
            challenge_body,
            reservation_id,
            reserved_micro_usd,
        };
        let approval = quote.review().map_err(|msg| {
            DoorFailure::new(
                StatusCode::PAYMENT_REQUIRED,
                "boundless_quote_rejected",
                format!("{msg} No payment sent."),
            )
        })?;
        Ok(ReviewedBoundlessQuote { quote, approval })
    }

    pub async fn submit_signed<F>(
        &self,
        approved: Approved,
        private_key_hex: &str,
        stream: bool,
        mut on_delta: F,
    ) -> Result<BoundlessX402Outcome, DoorFailure>
    where
        F: FnMut(&str) + Send,
    {
        let gross = approved.approval.amount_micro_usd;
        let cap = approved.quote.envelope.cap_micro_usd;
        let payer = approved.quote.envelope.payer.clone();
        let network = approved.quote.envelope.network.clone();
        let model = approved.quote.envelope.model.clone();
        let body = approved.quote.body.clone();
        let key_bytes = parse_private_key_32(private_key_hex)?;
        let payment_signature = approved
            .sign(&key_bytes)
            .map_err(|msg| DoorFailure::new(StatusCode::CONFLICT, "boundless_sign_failed", msg))?;

        let url = format!("{BOUNDLESS_X402_API_ORIGIN}{BOUNDLESS_X402_CHAT_PATH}");
        let parsed = is_allowed_boundless_x402_url(&url).map_err(|e| {
            DoorFailure::new(
                StatusCode::FORBIDDEN,
                "boundless_url_blocked",
                e.to_string(),
            )
        })?;
        let headers = to_header_map(build_boundless_x402_headers(Some(&payment_signature)))?;
        let resp = self
            .client
            .post(parsed)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| Self::transport_err("submit Boundless x402 payment", e))?;

        let status = resp.status().as_u16();
        let payment_response = resp
            .headers()
            .get("payment-response")
            .or_else(|| resp.headers().get("x-payment-response"))
            .and_then(|v| v.to_str().ok())
            .and_then(|hdr| boundless::response_capped(hdr, &payer, &network, gross, cap).ok());

        if status != 200 {
            let err_body = read_bounded_response(resp, MAX_CHALLENGE_BYTES)
                .await
                .unwrap_or_default();
            let detail = String::from_utf8_lossy(&err_body);
            let suffix = detail.trim();
            let msg = if suffix.is_empty() {
                format!("Boundless returned HTTP {status} after payment submission.")
            } else {
                format!(
                    "Boundless returned HTTP {status} after payment submission: {}",
                    &suffix[..suffix.len().min(200)]
                )
            };
            return Err(DoorFailure::new(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                "boundless_post_payment_error",
                msg,
            ));
        }

        if !stream {
            let bytes = read_bounded_response(resp, MAX_COMPLETION_BYTES).await?;
            let text = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| {
                    v.pointer("/choices/0/message/content")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            return Ok(BoundlessX402Outcome {
                body: bytes,
                text,
                payment_response,
                gross_micro_usd: gross,
                refund: None,
            });
        }

        let mut full_text = String::new();
        let mut refund: Option<Refund> = None;
        let mut refund_conflict = false;
        let mut partial = Vec::<u8>::new();
        let mut event_buf = Vec::<u8>::new();
        let mut total_bytes = 0usize;
        let mut resp = resp;
        while let Some(bytes) = resp
            .chunk()
            .await
            .map_err(|e| Self::transport_err("read Boundless stream", e))?
        {
            total_bytes = total_bytes.saturating_add(bytes.len());
            if total_bytes > MAX_COMPLETION_BYTES {
                return Err(DoorFailure::new(
                    StatusCode::BAD_GATEWAY,
                    "boundless_stream_too_large",
                    "Boundless stream exceeded the 8 MiB safety limit.",
                ));
            }
            partial.extend_from_slice(&bytes);
            while let Some(pos) = partial.iter().position(|&b| b == b'\n') {
                let mut line_bytes = partial[..pos].to_vec();
                partial.drain(..=pos);
                if line_bytes.last() == Some(&b'\r') {
                    line_bytes.pop();
                }
                let line = String::from_utf8_lossy(&line_bytes);
                if line.starts_with(": x402 ") {
                    match boundless::refund_capped(&line, gross, cap) {
                        Ok(rep) => {
                            if refund.as_ref().is_some_and(|prev| prev != &rep) {
                                refund_conflict = true;
                                refund = None;
                            } else if !refund_conflict {
                                refund = Some(rep);
                            }
                        }
                        Err(_) => {
                            refund_conflict = true;
                            refund = None;
                        }
                    }
                    continue;
                }
                if let Some(rest) = line.strip_prefix("data:") {
                    let payload = rest.strip_prefix(' ').unwrap_or(rest);
                    if !event_buf.is_empty() {
                        event_buf.push(b'\n');
                    }
                    event_buf.extend_from_slice(payload.as_bytes());
                } else if line.is_empty() && !event_buf.is_empty() {
                    if event_buf != b"[DONE]"
                        && let Ok(v) = serde_json::from_slice::<Value>(&event_buf)
                    {
                        if let Some(m) = v.get("model").and_then(Value::as_str)
                            && m != model
                        {
                            return Err(DoorFailure::new(
                                StatusCode::BAD_GATEWAY,
                                "boundless_model_mismatch",
                                "Boundless response model did not match the requested model.",
                            ));
                        }
                        if let Some(delta) = v
                            .pointer("/choices/0/delta/content")
                            .and_then(Value::as_str)
                            && !delta.is_empty()
                        {
                            full_text.push_str(delta);
                            on_delta(delta);
                        }
                    }
                    event_buf.clear();
                }
            }
        }

        let synthetic = serde_json::to_vec(&serde_json::json!({
            "object": "chat.completion",
            "model": model,
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": full_text },
                "finish_reason": "stop"
            }]
        }))
        .unwrap_or_default();

        Ok(BoundlessX402Outcome {
            body: synthetic,
            text: full_text,
            payment_response,
            gross_micro_usd: gross,
            refund,
        })
    }

    fn transport_err(action: &str, err: reqwest::Error) -> DoorFailure {
        let via = if err.is_timeout() {
            "timed out"
        } else {
            "failed"
        };
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "boundless_network_error",
            format!("Boundless network request ({action}) {via}: {err}"),
        )
    }
}

/// Ensures an outbound OpenAI JSON body satisfies `cloak_core::boundless::Envelope` strict
/// rules (exact model, explicit `stream`, single `max_tokens`, and only allowed fields).
pub fn normalize_boundless_x402_body(
    raw_body: &[u8],
    model: &str,
    stream: bool,
    default_max_tokens: u64,
    agent: bool,
) -> Result<String, DoorFailure> {
    let mut val: Value = serde_json::from_slice(raw_body)
        .map_err(|_| DoorFailure::unreadable_request("Boundless request body must be JSON."))?;
    let Some(obj) = val.as_object_mut() else {
        return Err(DoorFailure::unreadable_request(
            "Boundless request body must be a JSON object.",
        ));
    };
    obj.insert("model".into(), Value::String(model.to_owned()));
    obj.insert("stream".into(), Value::Bool(stream));
    if !stream {
        obj.remove("stream_options");
    }
    let has_max = obj.contains_key("max_tokens");
    let has_comp = obj.contains_key("max_completion_tokens");
    match (has_max, has_comp) {
        (true, true) => {
            obj.remove("max_completion_tokens");
        }
        (false, false) => {
            obj.insert(
                "max_tokens".into(),
                Value::Number(default_max_tokens.max(1).into()),
            );
        }
        _ => {}
    }
    let allowed: &[&str] = if agent {
        &[
            "model",
            "messages",
            "stream",
            "max_tokens",
            "max_completion_tokens",
            "stream_options",
            "temperature",
            "top_p",
            "tools",
            "tool_choice",
            "parallel_tool_calls",
        ]
    } else {
        &[
            "model",
            "messages",
            "stream",
            "max_tokens",
            "max_completion_tokens",
            "stream_options",
            "temperature",
            "top_p",
        ]
    };
    obj.retain(|k, _| allowed.contains(&k.as_str()));
    serde_json::to_string(&val)
        .map_err(|_| DoorFailure::unreadable_request("Could not serialize Boundless request JSON."))
}

pub fn boundless_base_network() -> &'static str {
    SURPLUS_BASE_NETWORK
}

fn to_header_map(
    raw: std::collections::BTreeMap<String, String>,
) -> Result<HeaderMap, DoorFailure> {
    let mut out = HeaderMap::new();
    for (k, v) in raw {
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
            DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "boundless_invalid_header",
                "Invalid Boundless header name.",
            )
        })?;
        let val = HeaderValue::from_str(&v).map_err(|_| {
            DoorFailure::new(
                StatusCode::BAD_REQUEST,
                "boundless_invalid_header",
                "Invalid Boundless header value.",
            )
        })?;
        out.insert(name, val);
    }
    Ok(out)
}

fn parse_private_key_32(hex_key: &str) -> Result<Zeroizing<[u8; 32]>, DoorFailure> {
    let trimmed = hex_key
        .trim()
        .strip_prefix("0x")
        .or_else(|| hex_key.trim().strip_prefix("0X"))
        .unwrap_or(hex_key.trim());
    let decoded = Zeroizing::new(hex::decode(trimmed).map_err(|_| {
        DoorFailure::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "boundless_invalid_key",
            "Boundless wallet key is malformed.",
        )
    })?);
    if decoded.len() != 32 {
        return Err(DoorFailure::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "boundless_invalid_key",
            "Boundless wallet key must be 32 bytes.",
        ));
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&decoded);
    Ok(out)
}

async fn read_bounded_response(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, DoorFailure> {
    let mut out = Vec::new();
    while let Some(bytes) = resp.chunk().await.map_err(|e| {
        DoorFailure::new(
            StatusCode::BAD_GATEWAY,
            "boundless_read_error",
            format!("Failed reading Boundless response: {e}"),
        )
    })? {
        if out.len().saturating_add(bytes.len()) > max_bytes {
            return Err(DoorFailure::new(
                StatusCode::BAD_GATEWAY,
                "boundless_response_too_large",
                "Boundless response exceeded safety size limit.",
            ));
        }
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}
