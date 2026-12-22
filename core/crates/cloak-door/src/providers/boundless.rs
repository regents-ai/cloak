//! Boundless API key and Boundless Base x402 (`api.inference.boundless.network`) adapters.
use std::{collections::BTreeMap, time::Duration};
use axum::http::StatusCode;
use cloak_core::boundless::{self, Approval, Approved, Envelope, Quote, Refund, Response};
use cloak_core::{
    BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH, SURPLUS_BASE_NETWORK,
    build_boundless_x402_headers, is_allowed_boundless_x402_url,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use zeroize::Zeroizing;
use crate::{error::DoorFailure, openai_compat::build_pinned_direct_client};

pub const BOUNDLESS_KEY_API_BASE: &str = "https://api.inference.boundless.network/v1";
const MAX_CHALLENGE_BYTES: usize = 65_536;
const MAX_MODELS_BYTES: usize = 2 * 1024 * 1024;
const MAX_COMPLETION_BYTES: usize = 8 * 1024 * 1024;
super::simple_compat_hooks!(BoundlessKeyHooks, "boundless_key", BOUNDLESS_KEY_API_BASE);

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
pub struct BoundlessX402Client { client: reqwest::Client, via_tor: bool }

impl BoundlessX402Client {
    pub fn direct() -> Result<Self, DoorFailure> {
        let client = build_pinned_direct_client(Duration::from_secs(180)).map_err(|e| {
            DoorFailure::internal("boundless_client_error", format!("Could not build Boundless HTTPS client: {}", e.message))
        })?;
        Ok(Self { client, via_tor: false })
    }
    pub fn with_client(client: reqwest::Client, via_tor: bool) -> Self { Self { client, via_tor } }
    pub fn via_tor(&self) -> bool { self.via_tor }
    fn checked_url(path: &str) -> Result<reqwest::Url, DoorFailure> {
        is_allowed_boundless_x402_url(&format!("{BOUNDLESS_X402_API_ORIGIN}{path}"))
            .map_err(|e| DoorFailure::forbidden("boundless_url_blocked", e.to_string()))
    }
    async fn post_x402(&self, action: &str, signature: Option<&str>, body: String) -> Result<reqwest::Response, DoorFailure> {
        let headers = to_header_map(build_boundless_x402_headers(signature))?;
        self.client.post(Self::checked_url(BOUNDLESS_X402_CHAT_PATH)?).headers(headers).body(body).send().await
            .map_err(|e| Self::transport_err(action, e))
    }
    pub async fn fetch_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let resp = self.client.get(Self::checked_url("/x402/v1/models")?).header("accept", "application/json").send().await
            .map_err(|e| Self::transport_err("fetch Boundless x402 models", e))?;
        let status = resp.status();
        let bytes = read_bounded_response(resp, MAX_MODELS_BYTES).await?;
        if !status.is_success() {
            return Err(DoorFailure::from_u16(
                status.as_u16(), StatusCode::BAD_GATEWAY, "boundless_models_failed",
                format!("Boundless x402 model list failed (HTTP {}).", status.as_u16()),
            ));
        }
        Ok(bytes)
    }
    pub async fn request_quote(
        &self, body_json: String, envelope: Envelope, reservation_id: String, reserved_micro_usd: u64,
    ) -> Result<ReviewedBoundlessQuote, DoorFailure> {
        let prepared = envelope.prepare(body_json).map_err(|m| DoorFailure::unprocessable("boundless_invalid_request", m))?;
        let resp = self.post_x402("request Boundless x402 quote", None, prepared.body.clone()).await?;
        let status = resp.status().as_u16();
        let required = header_either(resp.headers(), "payment-required", "x-payment-required")
            .map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let challenge_bytes = read_bounded_response(resp, MAX_CHALLENGE_BYTES).await?;
        if status != 402 {
            let code = match status { 429 => "rate_limited", 503 => "boundless_unavailable", _ => "boundless_not_paid" };
            return Err(DoorFailure::from_u16(
                status, StatusCode::CONFLICT, code, format!("No payment quote from Boundless (HTTP {status}). No payment sent."),
            ));
        }
        let required = required.ok_or_else(|| DoorFailure::bad_gateway(
            "boundless_quote_missing", "Boundless returned HTTP 402 without a PAYMENT-REQUIRED quote header. No payment sent.",
        ))?;
        let challenge_body = String::from_utf8(challenge_bytes).map_err(|_| {
            DoorFailure::bad_gateway("boundless_quote_unreadable", "Boundless returned a non-UTF-8 payment quote. No payment sent.")
        })?;
        let quote = Quote {
            body: prepared.body, envelope, request_hash: prepared.request_hash,
            required, challenge_body, reservation_id, reserved_micro_usd,
        };
        let approval = quote.review().map_err(|m| {
            DoorFailure::payment_required("boundless_quote_rejected", format!("{m} No payment sent."))
        })?;
        Ok(ReviewedBoundlessQuote { quote, approval })
    }
    pub async fn submit_signed<F: FnMut(&str) + Send>(
        &self, approved: Approved, private_key_hex: &str, stream: bool, mut on_delta: F,
    ) -> Result<BoundlessX402Outcome, DoorFailure> {
        let (gross, cap) = (approved.approval.amount_micro_usd, approved.quote.envelope.cap_micro_usd);
        let (payer, network, model, body) = (
            approved.quote.envelope.payer.clone(), approved.quote.envelope.network.clone(),
            approved.quote.envelope.model.clone(), approved.quote.body.clone(),
        );
        let payment_signature = approved.sign(&*parse_private_key_32(private_key_hex)?)
            .map_err(|m| DoorFailure::conflict("boundless_sign_failed", m))?;
        let resp = self.post_x402("submit Boundless x402 payment", Some(&payment_signature), body).await?;
        let status = resp.status().as_u16();
        let payment_response = header_either(resp.headers(), "payment-response", "x-payment-response")
            .and_then(|hdr| boundless::response_capped(hdr, &payer, &network, gross, cap).ok());
        if status != 200 {
            let err_body = read_bounded_response(resp, MAX_CHALLENGE_BYTES).await.unwrap_or_default();
            let s = String::from_utf8_lossy(&err_body);
            let suf = s.trim();
            let msg = if suf.is_empty() { format!("Boundless returned HTTP {status} after payment submission.") }
            else { format!("Boundless returned HTTP {status} after payment submission: {}", &suf[..suf.len().min(200)]) };
            return Err(DoorFailure::from_u16(status, StatusCode::BAD_GATEWAY, "boundless_post_payment_error", msg));
        }
        if !stream {
            let body = read_bounded_response(resp, MAX_COMPLETION_BYTES).await?;
            let text = serde_json::from_slice::<Value>(&body).ok()
                .and_then(|v| v.pointer("/choices/0/message/content").and_then(Value::as_str).map(str::to_owned)).unwrap_or_default();
            return Ok(BoundlessX402Outcome { body, text, payment_response, gross_micro_usd: gross, refund: None });
        }
        let (text, refund) = read_x402_stream(resp, &model, gross, cap, &mut on_delta).await?;
        let body = serde_json::to_vec(&serde_json::json!({
            "object": "chat.completion", "model": model,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}]
        })).unwrap_or_default();
        Ok(BoundlessX402Outcome { body, text, payment_response, gross_micro_usd: gross, refund })
    }
    fn transport_err(action: &str, err: reqwest::Error) -> DoorFailure {
        let via = if err.is_timeout() { "timed out" } else { "failed" };
        DoorFailure::bad_gateway("boundless_network_error", format!("Boundless network request ({action}) {via}: {err}"))
    }
}

fn header_either<'a>(headers: &'a HeaderMap, a: &str, b: &str) -> Option<&'a str> {
    headers.get(a).or_else(|| headers.get(b)).and_then(|v| v.to_str().ok())
}
async fn read_x402_stream<F: FnMut(&str)>(
    mut resp: reqwest::Response, model: &str, gross: u64, cap: u64, on_delta: &mut F,
) -> Result<(String, Option<Refund>), DoorFailure> {
    let (mut full_text, mut refund, mut conflict) = (String::new(), None::<Refund>, false);
    let (mut partial, mut ev_buf, mut total) = (Vec::<u8>::new(), Vec::<u8>::new(), 0usize);
    while let Some(bytes) = resp.chunk().await.map_err(|e| BoundlessX402Client::transport_err("read Boundless stream", e))? {
        total = total.saturating_add(bytes.len());
        if total > MAX_COMPLETION_BYTES {
            return Err(DoorFailure::bad_gateway("boundless_stream_too_large", "Boundless stream exceeded the 8 MiB safety limit."));
        }
        partial.extend_from_slice(&bytes);
        while let Some(pos) = partial.iter().position(|&b| b == b'\n') {
            let mut raw = partial.drain(..=pos).collect::<Vec<_>>();
            raw.pop();
            if raw.last() == Some(&b'\r') { raw.pop(); }
            let line = String::from_utf8_lossy(&raw);
            if line.starts_with(": x402 ") {
                match boundless::refund_capped(&line, gross, cap) {
                    Ok(r) if refund.as_ref().is_some_and(|p| p != &r) => { conflict = true; refund = None; }
                    Ok(r) if !conflict => refund = Some(r),
                    Ok(_) => {}
                    Err(_) => { conflict = true; refund = None; }
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                if !ev_buf.is_empty() { ev_buf.push(b'\n'); }
                ev_buf.extend_from_slice(rest.strip_prefix(' ').unwrap_or(rest).as_bytes());
            } else if line.is_empty() && !ev_buf.is_empty() {
                if ev_buf != b"[DONE]" && let Ok(v) = serde_json::from_slice::<Value>(&ev_buf) {
                    if v.get("model").and_then(Value::as_str).is_some_and(|m| m != model) {
                        return Err(DoorFailure::bad_gateway(
                            "boundless_model_mismatch", "Boundless response model did not match the requested model.",
                        ));
                    }
                    if let Some(d) = v.pointer("/choices/0/delta/content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        full_text.push_str(d);
                        on_delta(d);
                    }
                }
                ev_buf.clear();
            }
        }
    }
    Ok((full_text, refund))
}

/// Ensures an outbound OpenAI JSON body satisfies `cloak_core::boundless::Envelope` strict rules.
pub fn normalize_boundless_x402_body(
    raw_body: &[u8], model: &str, stream: bool, default_max_tokens: u64, agent: bool,
) -> Result<String, DoorFailure> {
    let mut val: Value = serde_json::from_slice(raw_body)
        .map_err(|_| DoorFailure::unreadable_request("Boundless request body must be JSON."))?;
    let obj = super::require_json_object(&mut val, "Boundless request body must be a JSON object.")?;
    obj.insert("model".into(), Value::String(model.to_owned()));
    obj.insert("stream".into(), Value::Bool(stream));
    if !stream { obj.remove("stream_options"); }
    match (obj.contains_key("max_tokens"), obj.contains_key("max_completion_tokens")) {
        (true, true) => { obj.remove("max_completion_tokens"); }
        (false, false) => { obj.insert("max_tokens".into(), Value::Number(default_max_tokens.max(1).into())); }
        _ => {}
    }
    const BASE: &[&str] = &["model", "messages", "stream", "max_tokens", "max_completion_tokens", "stream_options", "temperature", "top_p"];
    const AGENT: &[&str] = &["tools", "tool_choice", "parallel_tool_calls"];
    obj.retain(|k, _| BASE.contains(&k.as_str()) || (agent && AGENT.contains(&k.as_str())));
    serde_json::to_string(&val).map_err(|_| DoorFailure::unreadable_request("Could not serialize Boundless request JSON."))
}
pub fn boundless_base_network() -> &'static str { SURPLUS_BASE_NETWORK }

fn to_header_map(raw: BTreeMap<String, String>) -> Result<HeaderMap, DoorFailure> {
    raw.into_iter().try_fold(HeaderMap::new(), |mut out, (k, v)| {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|_| DoorFailure::bad_request("boundless_invalid_header", "Invalid Boundless header name."))?;
        let val = HeaderValue::from_str(&v)
            .map_err(|_| DoorFailure::bad_request("boundless_invalid_header", "Invalid Boundless header value."))?;
        out.insert(name, val);
        Ok(out)
    })
}
fn parse_private_key_32(hex_key: &str) -> Result<Zeroizing<[u8; 32]>, DoorFailure> {
    let t = hex_key.trim();
    let trimmed = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let mut out = Zeroizing::new([0u8; 32]);
    hex::decode_to_slice(trimmed, &mut *out)
        .map_err(|_| DoorFailure::internal("boundless_invalid_key", "Boundless wallet key must be 32-byte hex."))?;
    Ok(out)
}
async fn read_bounded_response(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, DoorFailure> {
    let mut out = Vec::new();
    while let Some(bytes) = resp.chunk().await.map_err(|e| {
        DoorFailure::bad_gateway("boundless_read_error", format!("Failed reading Boundless response: {e}"))
    })? {
        if out.len().saturating_add(bytes.len()) > max_bytes {
            return Err(DoorFailure::bad_gateway("boundless_response_too_large", "Boundless response exceeded safety size limit."));
        }
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}
