//! Boundless Chat Completions. Only a reviewed v2 exact offer can produce a payment header.
//! The caller owns the durable reservation, user approval and one-shot dispatch.
use base64::{Engine, engine::general_purpose::STANDARD};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jcs::{parse_strict_json_no_dups, parse_uint64_decimal, sha256_prefixed_jcs};
use crate::surplus::{
    BOUNDLESS_X402_API_ORIGIN, BOUNDLESS_X402_CHAT_PATH, SURPLUS_BASE_CHAIN_ID,
    SURPLUS_BASE_NETWORK, SURPLUS_BASE_USDC, SURPLUS_USDC_TOKEN_NAME, SURPLUS_USDC_TOKEN_VERSION,
    SurplusEip3009Transfer, SurplusPaymentScheme, SurplusX402Terms, sign_boundless_exact,
};
use crate::vault::is_valid_evm_address;

#[path = "boundless_receipt.rs"]
mod receipt;
pub use receipt::{Refund, Response, refund, refund_capped, response, response_capped};

const MINIMUM: u64 = 1_000;
/// Protocol-level per-request sanity guard ($1,000). Actual per-request and
/// session caps come from `envelope.cap_micro_usd`, `reserved_micro_usd`, and SpendPolicy.
pub(crate) const PROTOCOL_MAX_MICRO_USD: u64 = 1_000_000_000;
const TIMEOUT: u64 = 120;
const CLOCK_SKEW: u64 = 60;
const PREVIEW: bool = match option_env!("CLOAK_BOUNDLESS_PREVIEW") {
    Some(value) => matches!(value.as_bytes(), [b'1']),
    None => false,
};

type Result<T> = std::result::Result<T, String>;

struct Route {
    origin: &'static str,
    chain_id: u64,
    asset: &'static str,
    name: &'static str,
    pay_to: &'static str,
}

fn route(network: &str) -> Result<Route> {
    if network == SURPLUS_BASE_NETWORK {
        return Ok(Route {
            origin: BOUNDLESS_X402_API_ORIGIN,
            chain_id: SURPLUS_BASE_CHAIN_ID,
            asset: SURPLUS_BASE_USDC,
            name: SURPLUS_USDC_TOKEN_NAME,
            pay_to: "0x0a29D1b5E3064CAca395CC5E687e4736215b5390",
        });
    }
    if PREVIEW && network == "eip155:84532" {
        return Ok(Route {
            origin: "https://api.staging.inference.boundless.network",
            chain_id: 84532,
            asset: "0x036CbD53842c5426634e7929541eC2318f3dCF7e",
            name: "USDC",
            pay_to: "0x4802DE42978c9B7dF975C84C2163BE9d7E7a6C98",
        });
    }
    Err("Unsupported Boundless network.".into())
}

fn valid_payer(address: &str) -> bool {
    is_valid_evm_address(address) && address[2..].contains(|c| c != '0')
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 66
        && hash.starts_with("0x")
        && hash[2..].bytes().all(|b| b.is_ascii_hexdigit())
        && hash[2..].contains(|c| c != '0')
}

fn only(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().all(|k| fields.contains(&k.as_str())))
}

/// Check the original caller bytes before masking or JSON re-encoding can remove duplicate fields.
/// A caller may omit stream. The final approved request must explicitly choose a mode.
pub fn validate_body(body: &str, model: &str) -> Result<Option<bool>> {
    validate_request(body, model, false)
}

// The two built-in agents exchange function calls as JSON. Never accept remote
// files or a provider-side tool. Execution and file approval stay in Cloak.
fn function(tool: &Value) -> bool {
    tool["type"] == "function"
        && tool["function"]["name"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
}

fn agent_message(m: &Value) -> bool {
    let text = m["content"].is_string()
        || m["content"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .all(|p| only(p, &["type", "text"]) && p["type"] == "text" && p["text"].is_string())
        });
    match m["role"].as_str() {
        Some("tool") => {
            only(m, &["role", "content", "tool_call_id", "name"])
                && text
                && m["tool_call_id"].is_string()
        }
        Some("assistant") if m.get("tool_calls").is_some() => {
            only(m, &["role", "content", "tool_calls"])
                && (text || m["content"].is_null())
                && m["tool_calls"].as_array().is_some_and(|calls| {
                    !calls.is_empty()
                        && calls.iter().all(|call| {
                            only(call, &["id", "type", "function"])
                                && call["id"].is_string()
                                && function(call)
                                && only(&call["function"], &["name", "arguments"])
                                && call["function"]["arguments"].is_string()
                        })
                })
        }
        Some("user" | "system" | "developer" | "assistant") => {
            only(m, &["role", "content"]) && text
        }
        _ => false,
    }
}

fn validate_request(body: &str, model: &str, agent: bool) -> Result<Option<bool>> {
    let v = parse_strict_json_no_dups(body.as_bytes())
        .map_err(|_| "Invalid Boundless request JSON.")?;
    let extra = ["tools", "tool_choice", "parallel_tool_calls"];
    if (!agent && extra.iter().any(|k| v.get(k).is_some()))
        || v.get("parallel_tool_calls")
            .is_some_and(|p| !p.is_boolean())
        || v.get("tools").is_some_and(|tools| {
            !tools.as_array().is_some_and(|list| {
                list.iter().all(|t| {
                    only(t, &["type", "function"])
                        && function(t)
                        && only(
                            &t["function"],
                            &["name", "description", "parameters", "strict"],
                        )
                })
            })
        })
        || v.get("tool_choice").is_some_and(|choice| {
            !matches!(choice.as_str(), Some("auto" | "none" | "required")) && !function(choice)
        })
    {
        return Err("Boundless supports local function tools only for agent requests.".into());
    }
    if !only(
        &v,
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
        ],
    ) || model.trim().is_empty()
        || v["model"] != model
    {
        return Err("Boundless requires the selected model and supported text options.".into());
    }
    let messages = v["messages"].as_array().ok_or("Missing chat messages.")?;
    if messages.is_empty()
        || messages.iter().any(|m| {
            if agent {
                return !agent_message(m);
            }
            !only(m, &["role", "content"])
                || !m["content"].is_string()
                || !matches!(
                    m["role"].as_str(),
                    Some("system" | "developer" | "user" | "assistant")
                )
        })
    {
        return Err("Boundless accepts text messages only.".into());
    }
    let limit = match (v.get("max_tokens"), v.get("max_completion_tokens")) {
        (Some(n), None) | (None, Some(n)) => n.as_u64(),
        _ => None,
    };
    if !matches!(limit, Some(1..=4_294_967_295)) {
        return Err("Set one positive output token limit.".into());
    }
    let stream = v
        .get("stream")
        .map(|s| s.as_bool().ok_or("Invalid streaming choice."))
        .transpose()?;
    if v.get("stream_options").is_some_and(|o| {
        stream != Some(true) || !only(o, &["include_usage"]) || !o["include_usage"].is_boolean()
    }) || [("temperature", 2.0), ("top_p", 1.0)]
        .iter()
        .any(|&(name, max)| {
            v.get(name)
                .is_some_and(|x| !x.as_f64().is_some_and(|f| (0.0..=max).contains(&f)))
        })
    {
        return Err("Invalid Boundless generation options.".into());
    }
    Ok(stream)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Envelope {
    pub attempt_id: String,
    pub caller: String,
    pub model: String,
    pub payer: String,
    pub network: String,
    pub transport: String,
    pub policy_revision: String,
    pub cap_micro_usd: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent: bool,
}

impl Envelope {
    fn check(&self, body: &str) -> Result<(Route, bool, String)> {
        let route = route(&self.network)?;
        if self.attempt_id.trim().is_empty()
            || self.caller.trim().is_empty()
            || self.policy_revision.trim().is_empty()
            || !valid_payer(&self.payer)
            || !matches!(self.transport.as_str(), "direct" | "tor")
            || self.cap_micro_usd < MINIMUM
            || self.cap_micro_usd > PROTOCOL_MAX_MICRO_USD
        {
            return Err("Check the caller, wallet, connection and spending limit.".into());
        }
        let stream =
            validate_request(body, &self.model, self.agent)?.ok_or("Choose a streaming mode.")?;
        // Hash the body as a string. Even changes to its whitespace must invalidate review.
        let hash = sha256_prefixed_jcs(&(
            "boundless_x402.request.v1",
            "POST",
            route.origin,
            BOUNDLESS_X402_CHAT_PATH,
            self,
            body,
        ))
        .map_err(|_| "Invalid request details.")?;
        Ok((route, stream, hash))
    }

    pub fn prepare(&self, body: String) -> Result<Prepared> {
        let (_, _, request_hash) = self.check(&body)?;
        Ok(Prepared { body, request_hash })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub body: String,
    pub request_hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Quote {
    pub body: String,
    pub envelope: Envelope,
    pub request_hash: String,
    pub required: String,
    pub challenge_body: String,
    pub reservation_id: String,
    pub reserved_micro_usd: u64,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Approval {
    pub amount_micro_usd: u64,
    pub pay_to: String,
    pub asset: String,
    pub nonce: String,
    pub valid_after: u64,
    pub valid_before: u64,
    pub approval_hash: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approved {
    pub quote: Quote,
    pub approval: Approval,
}

fn header_json(header: &str) -> Result<Value> {
    let bytes = STANDARD
        .decode(header)
        .map_err(|_| "Invalid payment header.")?;
    parse_strict_json_no_dups(&bytes).map_err(|_| "Invalid payment metadata.".into())
}

fn unix_time() -> Result<u64> {
    chrono::Utc::now()
        .timestamp()
        .try_into()
        .map_err(|_| "Check the system clock.".into())
}

impl Quote {
    fn terms(&self) -> Result<(Route, SurplusX402Terms)> {
        let (route, stream, hash) = self.envelope.check(&self.body)?;
        if self.request_hash != hash || self.reservation_id.trim().is_empty() {
            return Err("The reviewed request or reservation changed.".into());
        }
        let challenge = header_json(&self.required)?;
        if !self.challenge_body.is_empty()
            && parse_strict_json_no_dups(self.challenge_body.as_bytes())
                .ok()
                .as_ref()
                != Some(&challenge)
        {
            return Err("Boundless returned conflicting payment details.".into());
        }
        let resource = &challenge["resource"];
        let mime = if stream {
            "text/event-stream"
        } else {
            "application/json"
        };
        if !only(
            &challenge,
            &["x402Version", "accepts", "resource", "extensions", "error"],
        ) || challenge["x402Version"] != 2
            || !only(resource, &["url", "description", "mimeType"])
            || resource["url"] != format!("{}{}", route.origin, BOUNDLESS_X402_CHAT_PATH)
            || resource["mimeType"] != mime
            || resource.get("description").is_some_and(|d| !d.is_string())
        {
            return Err("Unexpected Boundless challenge or destination.".into());
        }
        // Never authorize the optional Permit2 offer or copy its extensions.
        let offers = challenge["accepts"]
            .as_array()
            .ok_or("Missing payment options.")?;
        let mut exact = offers.iter().filter(|v| v["scheme"] == "exact");
        let offer = exact.next().ok_or("No exact payment offered.")?;
        let extra = &offer["extra"];
        if exact.next().is_some()
            || !only(
                offer,
                &[
                    "scheme",
                    "network",
                    "asset",
                    "payTo",
                    "amount",
                    "maxTimeoutSeconds",
                    "extra",
                ],
            )
            || offer["network"] != self.envelope.network
            || !offer["asset"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(route.asset))
            || !offer["payTo"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(route.pay_to))
            || offer["maxTimeoutSeconds"] != TIMEOUT
            || !only(
                extra,
                &["name", "version", "paymentFlow", "assetTransferMethod"],
            )
            || extra["name"] != route.name
            || extra["version"] != SURPLUS_USDC_TOKEN_VERSION
            || extra["paymentFlow"] != "upfront"
            || extra
                .get("assetTransferMethod")
                .is_some_and(|m| m != "eip3009")
        {
            return Err("Unexpected Boundless payment terms.".into());
        }
        let amount = offer["amount"]
            .as_str()
            .and_then(|s| parse_uint64_decimal(s).ok())
            .ok_or("Invalid quote amount.")?;
        let limit = PROTOCOL_MAX_MICRO_USD
            .min(self.envelope.cap_micro_usd)
            .min(self.reserved_micro_usd);
        let token = if route.chain_id == SURPLUS_BASE_CHAIN_ID {
            "USDC"
        } else {
            "test USDC"
        };
        if amount < MINIMUM {
            return Err(format!("The Boundless minimum is 0.001 {token}."));
        }
        if amount > limit {
            return Err(format!(
                "Boundless quoted {} {token}. Your limit is {} {token}.",
                crate::spend_guard::format_micro_units(amount, ""),
                crate::spend_guard::format_micro_units(limit, "")
            ));
        }
        let terms = SurplusX402Terms {
            scheme: SurplusPaymentScheme::Exact,
            network: self.envelope.network.clone(),
            asset: route.asset.into(),
            amount_micro_usd: amount,
            pay_to: route.pay_to.into(),
            max_timeout_seconds: TIMEOUT,
            token_name: route.name.into(),
            token_version: SURPLUS_USDC_TOKEN_VERSION.into(),
            facilitator_address: None,
            accepted_json: offer.clone(),
            resource_json: Some(resource.clone()),
        };
        Ok((route, terms))
    }

    fn approval(&self, terms: &SurplusX402Terms, nonce: String, issued: u64) -> Result<Approval> {
        let valid_after = issued
            .checked_sub(CLOCK_SKEW)
            .ok_or("Invalid authorization time.")?;
        let valid_before = issued
            .checked_add(TIMEOUT)
            .ok_or("Invalid authorization time.")?;
        let approval_hash = sha256_prefixed_jcs(&(
            "boundless_x402.exact.v1",
            &self.request_hash,
            &self.reservation_id,
            self.reserved_micro_usd,
            &self.required,
            &nonce,
            valid_after,
            valid_before,
        ))
        .map_err(|_| "Invalid payment details.")?;
        Ok(Approval {
            amount_micro_usd: terms.amount_micro_usd,
            pay_to: terms.pay_to.clone(),
            asset: terms.asset.clone(),
            nonce,
            valid_after,
            valid_before,
            approval_hash,
        })
    }

    pub fn review(&self) -> Result<Approval> {
        let (_, terms) = self.terms()?;
        let mut nonce = [0; 32];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| "Cannot create an authorization nonce.")?;
        self.approval(&terms, format!("0x{}", hex::encode(nonce)), unix_time()?)
    }
}

impl Approved {
    fn checked_terms(&self) -> Result<(Route, SurplusX402Terms)> {
        let (route, terms) = self.quote.terms()?;
        let a = &self.approval;
        let issued = a
            .valid_before
            .checked_sub(TIMEOUT)
            .ok_or("Invalid authorization time.")?;
        let now = unix_time()?;
        if now < issued
            || now >= a.valid_before
            || !valid_hash(&a.nonce)
            || self.quote.approval(&terms, a.nonce.clone(), issued)? != *a
        {
            return Err("Payment approval changed or expired. Review the request again.".into());
        }
        Ok((route, terms))
    }

    pub fn validate(&self) -> Result<()> {
        self.checked_terms().map(|_| ())
    }

    /// Consume a reviewed intent. Only the transient PAYMENT-SIGNATURE value leaves this call.
    pub fn sign(self, key: &[u8; 32]) -> Result<String> {
        let (route, terms) = self.checked_terms()?;
        let transfer = SurplusEip3009Transfer {
            from: self.quote.envelope.payer,
            to: self.approval.pay_to,
            value_micro_usd: self.approval.amount_micro_usd,
            valid_after: self.approval.valid_after,
            valid_before: self.approval.valid_before,
            nonce_hex: self.approval.nonce,
        };
        sign_boundless_exact(key, &transfer, &terms, route.chain_id)
            .map_err(|_| "Unable to sign with the approved wallet.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::json;

    const TEST_PAYER: &str = "0x1111111111111111111111111111111111111111";
    const TEST_PAY_TO: &str = "0x0a29D1b5E3064CAca395CC5E687e4736215b5390";

    fn sample_body(stream: bool) -> String {
        json!({
            "model": "deepseek/deepseek-v4-flash-0731",
            "messages": [{"role": "user", "content": "Hello"}],
            "max_tokens": 128,
            "stream": stream
        })
        .to_string()
    }

    fn sample_envelope(agent: bool) -> Envelope {
        Envelope {
            attempt_id: "attempt-1".into(),
            caller: "chat".into(),
            model: "deepseek/deepseek-v4-flash-0731".into(),
            payer: TEST_PAYER.into(),
            network: SURPLUS_BASE_NETWORK.into(),
            transport: "tor".into(),
            policy_revision: "pol-v1".into(),
            cap_micro_usd: 100_000,
            agent,
        }
    }

    fn sample_challenge(
        amount: &str,
        pay_to: &str,
        scheme: &str,
        stream: bool,
    ) -> (String, String) {
        let body = json!({
            "x402Version": 2,
            "resource": {
                "url": format!("{BOUNDLESS_X402_API_ORIGIN}{BOUNDLESS_X402_CHAT_PATH}"),
                "description": "Boundless chat",
                "mimeType": if stream { "text/event-stream" } else { "application/json" }
            },
            "accepts": [{
                "scheme": scheme,
                "network": SURPLUS_BASE_NETWORK,
                "asset": SURPLUS_BASE_USDC,
                "payTo": pay_to,
                "amount": amount,
                "maxTimeoutSeconds": TIMEOUT,
                "extra": {
                    "name": SURPLUS_USDC_TOKEN_NAME,
                    "version": SURPLUS_USDC_TOKEN_VERSION,
                    "paymentFlow": "upfront",
                    "assetTransferMethod": "eip3009"
                }
            }]
        })
        .to_string();
        (STANDARD.encode(body.as_bytes()), body)
    }

    #[test]
    fn validate_body_enforces_strict_schema_and_no_dups() {
        assert_eq!(
            validate_body(&sample_body(true), "deepseek/deepseek-v4-flash-0731"),
            Ok(Some(true))
        );
        // Rejects duplicate JSON keys before downstream parsers can coalesce them.
        let dup = r#"{"model":"m","model":"m","messages":[{"role":"user","content":"hi"}],"max_tokens":10}"#;
        assert!(validate_body(dup, "m").is_err());
        // Rejects missing or dual output limits.
        let both = r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"max_tokens":10,"max_completion_tokens":20}"#;
        assert!(validate_body(both, "m").is_err());
        // Rejects tools when agent == false.
        let with_tools = json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 10,
            "tools": [{"type": "function", "function": {"name": "read_file"}}]
        })
        .to_string();
        assert!(validate_body(&with_tools, "m").is_err());
    }

    #[test]
    fn envelope_allows_agent_local_tools_and_binds_exact_whitespace() {
        let body = json!({
            "model": "deepseek/deepseek-v4-flash-0731",
            "messages": [{"role": "user", "content": "check"}],
            "max_tokens": 64,
            "stream": true,
            "tools": [{"type": "function", "function": {"name": "search", "parameters": {}}}]
        })
        .to_string();
        let p1 = sample_envelope(true).prepare(body.clone()).unwrap();
        let p2 = sample_envelope(true).prepare(format!("{body} ")).unwrap();
        assert_ne!(p1.request_hash, p2.request_hash);
        assert!(sample_envelope(false).prepare(body).is_err());
    }

    #[test]
    fn quote_review_validate_and_sign_enforces_pins_caps_and_permit2_block() {
        let body = sample_body(true);
        let env = sample_envelope(false);
        let prepared = env.prepare(body.clone()).unwrap();
        let (required, challenge_body) = sample_challenge("25000", TEST_PAY_TO, "exact", true);
        let quote = Quote {
            body: body.clone(),
            envelope: sample_envelope(false),
            request_hash: prepared.request_hash.clone(),
            required,
            challenge_body,
            reservation_id: "res-1".into(),
            reserved_micro_usd: 50_000,
        };
        let approval = quote.review().unwrap();
        assert_eq!(approval.amount_micro_usd, 25_000);
        assert!(approval.pay_to.eq_ignore_ascii_case(TEST_PAY_TO));

        let approved = Approved { quote, approval };
        assert!(approved.validate().is_ok());

        let (payer, key_hex) = crate::generate_secp256k1_evm_keypair();
        let key_bytes: [u8; 32] = hex::decode(key_hex.trim_start_matches("0x"))
            .unwrap()
            .try_into()
            .unwrap();
        let mut sign_env = sample_envelope(false);
        sign_env.payer = payer;
        let sign_prep = sign_env.prepare(body.clone()).unwrap();
        let (sign_req, sign_chal) = sample_challenge("25000", TEST_PAY_TO, "exact", true);
        let sign_quote = Quote {
            body: body.clone(),
            envelope: sign_env,
            request_hash: sign_prep.request_hash,
            required: sign_req,
            challenge_body: sign_chal,
            reservation_id: "res-sign".into(),
            reserved_micro_usd: 50_000,
        };
        let sign_approval = sign_quote.review().unwrap();
        let signed_hdr = Approved {
            quote: sign_quote,
            approval: sign_approval,
        }
        .sign(&key_bytes)
        .unwrap();
        assert!(!signed_hdr.is_empty());

        // Rejects Permit2/upto-only offers.
        let (bad_scheme_hdr, bad_scheme_body) =
            sample_challenge("25000", TEST_PAY_TO, "upto", true);
        let q_upto = Quote {
            body: body.clone(),
            envelope: sample_envelope(false),
            request_hash: prepared.request_hash.clone(),
            required: bad_scheme_hdr,
            challenge_body: bad_scheme_body,
            reservation_id: "res-2".into(),
            reserved_micro_usd: 50_000,
        };
        assert!(q_upto.review().is_err());

        // Rejects unpinned payTo address.
        let (bad_payto_hdr, bad_payto_body) = sample_challenge(
            "25000",
            "0x2222222222222222222222222222222222222222",
            "exact",
            true,
        );
        let q_payto = Quote {
            body: body.clone(),
            envelope: sample_envelope(false),
            request_hash: prepared.request_hash.clone(),
            required: bad_payto_hdr,
            challenge_body: bad_payto_body,
            reservation_id: "res-3".into(),
            reserved_micro_usd: 50_000,
        };
        assert!(q_payto.review().is_err());

        // Rejects quote exceeding reserved_micro_usd.
        let (over_hdr, over_body) = sample_challenge("60000", TEST_PAY_TO, "exact", true);
        let q_over = Quote {
            body,
            envelope: sample_envelope(false),
            request_hash: prepared.request_hash,
            required: over_hdr,
            challenge_body: over_body,
            reservation_id: "res-4".into(),
            reserved_micro_usd: 50_000,
        };
        assert!(q_over.review().is_err());
    }
}
