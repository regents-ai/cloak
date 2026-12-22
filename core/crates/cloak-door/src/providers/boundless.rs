//! Boundless API key and Boundless Base x402 (`api.inference.boundless.network`) adapters.
//!
//! All live Boundless Base x402 payments MUST execute through `DoorState` (`server/boundless.rs`)
//! backed by `SpendLedger::reserve_boundless_with_context` and `BoundlessProof` recovery.
use crate::{error::DoorFailure, openai_compat::build_pinned_direct_client};
use axum::http::StatusCode;
use cloak_core::approval_contract::ApprovalBindingV3;
use cloak_core::boundless::{Approval, Approved, Envelope, Quote, Refund, Response};
use cloak_core::{
    BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH, SURPLUS_BASE_NETWORK,
    build_boundless_x402_headers, is_allowed_boundless_x402_url,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use std::{collections::BTreeMap, time::Duration};
use uuid::Uuid;

pub const BOUNDLESS_KEY_API_BASE: &str = "https://api.inference.boundless.network/v1";
const MAX_CHALLENGE_BYTES: usize = 65_536;
const MAX_MODELS_BYTES: usize = 2 * 1024 * 1024;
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

/// Request envelope for an agent tool-loop turn executed through CloakDoor's single
/// Boundless Base x402 payment and recovery owner.
#[derive(Debug, Clone)]
pub struct BoundlessAgentRequest {
    pub raw_body: Vec<u8>,
    pub model: String,
    pub attempt_id: String,
    pub task_id: String,
    pub expected_payer: String,
    pub transport: String,
    pub cap_micro_usd: u64,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub approving_principal_id: Uuid,
    pub approving_device_id: String,
}

/// Honest outcome of a Door-owned Boundless Base x402 agent turn.
/// Inference completion (`body`) is strictly separated from finalized payment verification
/// (`debit_finalized`).
#[derive(Debug, Clone)]
pub struct BoundlessAgentOutcome {
    pub reservation_id: Uuid,
    pub request_hash: String,
    pub gross_micro_usd: u64,
    pub body: Vec<u8>,
    pub reported_debit_tx: Option<String>,
    pub verified_debit_tx: Option<String>,
    pub debit_finalized: bool,
}

/// Service-side persistence and pre-dispatch revalidation hooks wired into Door's
/// single Boundless Base x402 payment lifecycle.
pub trait BoundlessAgentHooks: Send + Sync {
    fn revalidate_before_quote(&self) -> Result<(), String>;
    fn revalidate_before_reserve(
        &self,
        binding: &ApprovalBindingV3,
        amount_micro_usd: u64,
    ) -> Result<(), String>;
    fn on_reserved(
        &self,
        reservation_id: Uuid,
        binding: &ApprovalBindingV3,
        request_hash: &str,
        amount_micro_usd: u64,
    ) -> Result<(), String>;
    fn revalidate_before_sign(
        &self,
        binding: &ApprovalBindingV3,
        amount_micro_usd: u64,
    ) -> Result<(), String>;
    fn on_possibly_sent(&self, reservation_id: Uuid) -> Result<(), String>;
    fn on_cancelled(&self, reservation_id: Uuid, reason: &str) -> Result<(), String>;
    fn on_needs_reconciliation(&self, reservation_id: Uuid, reason: &str) -> Result<(), String>;
    fn on_answered(
        &self,
        reservation_id: Uuid,
        reported_debit_tx: Option<&str>,
    ) -> Result<(), String>;
    fn on_verified_debit(
        &self,
        reservation_id: Uuid,
        tx_hash: &str,
        amount_micro_usd: u64,
    ) -> Result<(), String>;
}

/// Strictly allowlisted HTTP client for read-only Boundless Base x402 discovery/quoting.
/// Live paid dispatch is owned exclusively by `DoorState` + `SpendLedger`.
#[derive(Clone)]
pub struct BoundlessX402Client {
    client: reqwest::Client,
    via_tor: bool,
}

impl BoundlessX402Client {
    pub fn direct() -> Result<Self, DoorFailure> {
        let client = build_pinned_direct_client(Duration::from_secs(180)).map_err(|e| {
            DoorFailure::internal(
                "boundless_client_error",
                format!("Could not build Boundless HTTPS client: {}", e.message),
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

    fn checked_url(path: &str) -> Result<reqwest::Url, DoorFailure> {
        is_allowed_boundless_x402_url(&format!("{BOUNDLESS_X402_API_ORIGIN}{path}"))
            .map_err(|e| DoorFailure::forbidden("boundless_url_blocked", e.to_string()))
    }

    async fn post_x402(
        &self,
        action: &str,
        signature: Option<&str>,
        body: String,
    ) -> Result<reqwest::Response, DoorFailure> {
        let headers = to_header_map(build_boundless_x402_headers(signature))?;
        self.client
            .post(Self::checked_url(BOUNDLESS_X402_CHAT_PATH)?)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| Self::transport_err(action, e))
    }

    pub async fn fetch_models(&self) -> Result<Vec<u8>, DoorFailure> {
        let resp = self
            .client
            .get(Self::checked_url("/x402/v1/models")?)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|e| Self::transport_err("fetch Boundless x402 models", e))?;
        let status = resp.status();
        let bytes = read_bounded_response(resp, MAX_MODELS_BYTES).await?;
        if !status.is_success() {
            return Err(DoorFailure::from_u16(
                status.as_u16(),
                StatusCode::BAD_GATEWAY,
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
        let prepared = envelope
            .prepare(body_json)
            .map_err(|m| DoorFailure::unprocessable("boundless_invalid_request", m))?;
        let resp = self
            .post_x402("request Boundless x402 quote", None, prepared.body.clone())
            .await?;
        let status = resp.status().as_u16();
        let required = header_either(resp.headers(), "payment-required", "x-payment-required")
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
            return Err(DoorFailure::from_u16(
                status,
                StatusCode::CONFLICT,
                code,
                format!("No payment quote from Boundless (HTTP {status}). No payment sent."),
            ));
        }
        let required = required.ok_or_else(|| {
            DoorFailure::bad_gateway(
                "boundless_quote_missing",
                "Boundless returned HTTP 402 without a PAYMENT-REQUIRED quote header. No payment sent.",
            )
        })?;
        let challenge_body = String::from_utf8(challenge_bytes).map_err(|_| {
            DoorFailure::bad_gateway(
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
        let approval = quote.review().map_err(|m| {
            DoorFailure::payment_required(
                "boundless_quote_rejected",
                format!("{m} No payment sent."),
            )
        })?;
        Ok(ReviewedBoundlessQuote { quote, approval })
    }

    /// Direct unreserved Base x402 signing/submission is disabled. Route every Base x402
    /// payment through `DoorState`'s `SpendLedger::reserve_boundless_with_context` checkout.
    pub async fn submit_signed<F: FnMut(&str) + Send>(
        &self,
        _approved: Approved,
        _private_key_hex: &str,
        _stream: bool,
        _on_delta: F,
    ) -> Result<BoundlessX402Outcome, DoorFailure> {
        Err(DoorFailure::forbidden(
            "boundless_direct_submit_disabled",
            "Boundless Base x402 payments must run through CloakDoor's durable payment checkout.",
        ))
    }

    fn transport_err(action: &str, err: reqwest::Error) -> DoorFailure {
        let via = if err.is_timeout() {
            "timed out"
        } else {
            "failed"
        };
        DoorFailure::bad_gateway(
            "boundless_network_error",
            format!("Boundless network request ({action}) {via}: {err}"),
        )
    }
}

fn header_either<'a>(headers: &'a HeaderMap, a: &str, b: &str) -> Option<&'a str> {
    headers
        .get(a)
        .or_else(|| headers.get(b))
        .and_then(|v| v.to_str().ok())
}

/// Ensures an outbound OpenAI JSON body satisfies `cloak_core::boundless::Envelope` strict rules.
pub fn normalize_boundless_x402_body(
    raw_body: &[u8],
    model: &str,
    stream: bool,
    default_max_tokens: u64,
    agent: bool,
) -> Result<String, DoorFailure> {
    let mut val: Value = serde_json::from_slice(raw_body)
        .map_err(|_| DoorFailure::unreadable_request("Boundless request body must be JSON."))?;
    let obj =
        super::require_json_object(&mut val, "Boundless request body must be a JSON object.")?;
    obj.insert("model".into(), Value::String(model.to_owned()));
    obj.insert("stream".into(), Value::Bool(stream));
    if !stream {
        obj.remove("stream_options");
    }
    match (
        obj.contains_key("max_tokens"),
        obj.contains_key("max_completion_tokens"),
    ) {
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
    const BASE: &[&str] = &[
        "model",
        "messages",
        "stream",
        "max_tokens",
        "max_completion_tokens",
        "stream_options",
        "temperature",
        "top_p",
    ];
    const AGENT: &[&str] = &["tools", "tool_choice", "parallel_tool_calls"];
    obj.retain(|k, _| BASE.contains(&k.as_str()) || (agent && AGENT.contains(&k.as_str())));
    serde_json::to_string(&val)
        .map_err(|_| DoorFailure::unreadable_request("Could not serialize Boundless request JSON."))
}

pub fn boundless_base_network() -> &'static str {
    SURPLUS_BASE_NETWORK
}

fn to_header_map(raw: BTreeMap<String, String>) -> Result<HeaderMap, DoorFailure> {
    raw.into_iter()
        .try_fold(HeaderMap::new(), |mut out, (k, v)| {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                DoorFailure::bad_request(
                    "boundless_invalid_header",
                    "Invalid Boundless header name.",
                )
            })?;
            let val = HeaderValue::from_str(&v).map_err(|_| {
                DoorFailure::bad_request(
                    "boundless_invalid_header",
                    "Invalid Boundless header value.",
                )
            })?;
            out.insert(name, val);
            Ok(out)
        })
}

async fn read_bounded_response(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, DoorFailure> {
    let mut out = Vec::new();
    while let Some(bytes) = resp.chunk().await.map_err(|e| {
        DoorFailure::bad_gateway(
            "boundless_read_error",
            format!("Failed reading Boundless response: {e}"),
        )
    })? {
        if out.len().saturating_add(bytes.len()) > max_bytes {
            return Err(DoorFailure::bad_gateway(
                "boundless_response_too_large",
                "Boundless response exceeded safety size limit.",
            ));
        }
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}
