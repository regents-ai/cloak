//! Cross-platform HTTP/JSON-RPC, strict loopback local-inference SSE streaming, and Antseed
//! buyer Try/Ask + deposit status transport helpers for the pure-Rust Colony worker and desktop service.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::antseed_mcp::parse_verifier_mismatch_error;
use crate::colony_crypto::{abi_u64_saturating, keccak256_hex};
use crate::colony_e2e::{
    COLONY_MAX_BUFFERED_ANSWER_BYTES, COLONY_MAX_SSE_LINE_BYTES, ColonyUsageCounts,
    expected_pool_code_hash, is_loopback_host,
};
use crate::integration_kit::{
    EvmRpcClient, IntegrationHttp, addr_to_word, decode_hex_bytes, decode_hex_fixed, encode_hex_0x,
    evm_selector, parse_hex_u64,
};
use crate::work_http::build_strict_loopback_client;

const ANTSEED_BUYER_LOOPBACK_ROOT: &str = "http://127.0.0.1:8377";
const MAX_RPC_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TRY_ASK_RESPONSE_BYTES: usize = 256 * 1024;
const ACTIVE_CHANNEL_STATUS: u8 = 1;

pub fn decode_base64_std(raw: &str) -> Result<Vec<u8>, String> {
    BASE64
        .decode(raw.trim())
        .map_err(|e| format!("Invalid base64 payload: {e}"))
}

pub fn encode_base64_std(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColonyPoolCodeVerdict {
    Checking,
    Verified,
    NoContract,
    Unverified(String),
    Unreadable,
}

impl ColonyPoolCodeVerdict {
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Checking => "Checking pool contract",
            Self::Verified => "Verified AntseedColonyPool",
            Self::NoContract => "No pool contract (Free / direct seller)",
            Self::Unverified(_) => "Unverified pool contract",
            Self::Unreadable => "Pool contract unreadable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonyChannelState {
    pub belongs: Option<bool>,
    pub deposit: u64,
    pub closed: bool,
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonyPoolCredit {
    pub settled: u64,
    pub credited: u64,
    pub held: u64,
    pub channels: Option<String>,
}

fn decode_hex_result(v: &Value) -> Result<Vec<u8>, String> {
    let s = v
        .as_str()
        .filter(|s| s.starts_with("0x") || s.starts_with("0X"))
        .ok_or_else(|| "Malformed hex RPC answer".to_owned())?;
    decode_hex_bytes(s).map_err(|_| "Invalid hex RPC answer".to_owned())
}

fn decode_quantity_u64(v: &Value) -> Result<u64, String> {
    let s = v
        .as_str()
        .filter(|s| s.starts_with("0x") || s.starts_with("0X"))
        .ok_or_else(|| "Malformed quantity RPC answer".to_owned())?;
    parse_hex_u64(s).map_err(|_| "Invalid quantity RPC answer".to_owned())
}

fn selector_4(sig: &str) -> Vec<u8> {
    evm_selector(sig).to_vec()
}

fn address_word(addr: &str) -> Result<Vec<u8>, String> {
    addr_to_word(addr, false).map(|w| w.to_vec())
}

fn bytes32_word(raw_hex: &str) -> Result<Vec<u8>, String> {
    decode_hex_fixed::<32>(raw_hex, "Channel id").map(|w| w.to_vec())
}

async fn read_bounded_body(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    IntegrationHttp::read_bounded(&mut resp, max_bytes)
        .await
        .map_err(|e| match e {
            crate::integration_kit::BoundedHttpError::Oversized => {
                "HTTP response exceeded maximum byte limit".into()
            }
            crate::integration_kit::BoundedHttpError::Transport => "HTTP read failed".into(),
        })
}

pub(crate) async fn json_rpc_call(
    rpcs: &[String],
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let valid_urls: Vec<String> = rpcs
        .iter()
        .filter_map(|rpc| {
            IntegrationHttp::validate_https_url(rpc, true)
                .ok()
                .map(String::from)
        })
        .collect();
    if valid_urls.is_empty() {
        return Err("No RPC endpoint configured".into());
    }
    let client = IntegrationHttp::pinned_dns_direct(Some(Duration::from_secs(4)), timeout, true)
        .map_err(|e| format!("RPC client init failed: {e}"))?;
    let rpc = EvmRpcClient::new(valid_urls, client, None, MAX_RPC_RESPONSE_BYTES)
        .map_err(|e| e.to_string())?;
    let payload = EvmRpcClient::json_rpc_request(1, method, params);
    let (_, obj) = rpc
        .post_raw(&payload, "Colony RPC")
        .await
        .map_err(|e| e.to_string())?;
    if let Some(err) = obj.get("error") {
        return Err(err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("RPC error")
            .to_owned());
    }
    obj.get("result")
        .cloned()
        .ok_or_else(|| "Missing RPC result".into())
}

pub async fn rpc_chain_id(rpcs: &[String]) -> Result<u64, String> {
    let val = json_rpc_call(rpcs, "eth_chainId", json!([]), Duration::from_secs(6)).await?;
    decode_quantity_u64(&val)
}

pub async fn rpc_eth_get_code(rpcs: &[String], addr: &str) -> Result<Vec<u8>, String> {
    let val = json_rpc_call(
        rpcs,
        "eth_getCode",
        json!([addr, "latest"]),
        Duration::from_secs(6),
    )
    .await?;
    decode_hex_result(&val)
}

pub async fn rpc_eth_call(
    rpcs: &[String],
    to: &str,
    data: &[u8],
    block: &str,
) -> Result<Vec<u8>, String> {
    let data_hex = encode_hex_0x(data);
    let val = json_rpc_call(
        rpcs,
        "eth_call",
        json!([{ "to": to, "data": data_hex }, block]),
        Duration::from_secs(6),
    )
    .await?;
    decode_hex_result(&val)
}

pub async fn rpc_pool_code_verdict(rpcs: &[String], pool: &str) -> ColonyPoolCodeVerdict {
    let Ok(code) = rpc_eth_get_code(rpcs, pool).await else {
        return ColonyPoolCodeVerdict::Unreadable;
    };
    if code.is_empty() {
        return ColonyPoolCodeVerdict::NoContract;
    }
    let Ok(cid) = rpc_chain_id(rpcs).await else {
        return ColonyPoolCodeVerdict::Unreadable;
    };
    let hash = keccak256_hex(&code).to_ascii_lowercase();
    match expected_pool_code_hash(cid) {
        Some(exp) if exp.eq_ignore_ascii_case(&hash) => ColonyPoolCodeVerdict::Verified,
        _ => ColonyPoolCodeVerdict::Unverified(hash),
    }
}

pub fn classify_channel_words(bytes: &[u8], buyer: &str, pool: &str) -> ColonyChannelState {
    if bytes.len() < 9 * 32 {
        return ColonyChannelState {
            belongs: None,
            deposit: 0,
            closed: false,
            ended: false,
        };
    }
    let deposit = abi_u64_saturating(&bytes[64..96]);
    let on_chain_buyer = format!("0x{}", hex::encode(&bytes[12..32]));
    let on_chain_seller = format!("0x{}", hex::encode(&bytes[44..64]));
    if bytes[12..32].iter().all(|&b| b == 0) {
        return ColonyChannelState {
            belongs: None,
            deposit,
            closed: false,
            ended: false,
        };
    }
    let status = bytes[8 * 32 + 31];
    let status_high_zero = bytes[(8 * 32)..(8 * 32 + 31)].iter().all(|&b| b == 0);
    let close_requested = bytes[(7 * 32)..(8 * 32)].iter().any(|&b| b != 0);
    let parties =
        on_chain_buyer.eq_ignore_ascii_case(buyer) && on_chain_seller.eq_ignore_ascii_case(pool);
    let active = status_high_zero && status == ACTIVE_CHANNEL_STATUS && !close_requested;
    let closed = parties && !active;
    ColonyChannelState {
        belongs: Some(parties && active),
        deposit,
        closed,
        ended: closed && status != ACTIVE_CHANNEL_STATUS,
    }
}

pub async fn rpc_channel_state(
    rpcs: &[String],
    channel: &str,
    buyer: &str,
    pool: &str,
    channels_contract: &str,
) -> Result<ColonyChannelState, String> {
    let mut data = selector_4("channels(bytes32)");
    data.extend_from_slice(&bytes32_word(channel)?);
    let res = rpc_eth_call(rpcs, channels_contract, &data, "latest").await?;
    Ok(classify_channel_words(&res, buyer, pool))
}

pub async fn rpc_pool_credit(
    rpcs: &[String],
    channel: &str,
    worker: &str,
    pool: &str,
) -> Result<Option<ColonyPoolCredit>, String> {
    let latest = json_rpc_call(rpcs, "eth_blockNumber", json!([]), Duration::from_secs(6))
        .await?
        .as_str()
        .filter(|s| s.starts_with("0x"))
        .ok_or_else(|| "Malformed eth_blockNumber".to_owned())?
        .to_owned();
    let ch_id = bytes32_word(channel)?;
    let w_word = address_word(worker)?;

    let mut credit_data = selector_4("workerCredit(bytes32,address)");
    credit_data.extend_from_slice(&ch_id);
    credit_data.extend_from_slice(&w_word);

    let mut held_data = selector_4("heldUnattributed(bytes32)");
    held_data.extend_from_slice(&ch_id);

    let reg_data = selector_4("registry()");
    let ch_sel = selector_4("channels()");

    let words = rpc_eth_call(rpcs, pool, &credit_data, &latest).await?;
    if words.is_empty() {
        let deployed = !rpc_eth_get_code(rpcs, pool).await?.is_empty();
        if !deployed {
            return Ok(None);
        }
    }
    if words.len() != 64 {
        return Err("Malformed workerCredit answer".into());
    }
    let held = rpc_eth_call(rpcs, pool, &held_data, &latest).await?;
    if held.len() != 64 {
        return Err("Malformed heldUnattributed answer".into());
    }
    let mut settled_channels = None;
    if let Ok(r) = rpc_eth_call(rpcs, pool, &reg_data, &latest).await
        && r.len() == 32
    {
        let reg_addr = format!("0x{}", hex::encode(&r[12..32]));
        if let Ok(ch_word) = rpc_eth_call(rpcs, &reg_addr, &ch_sel, &latest).await
            && ch_word.len() == 32
        {
            settled_channels = Some(format!("0x{}", hex::encode(&ch_word[12..32])));
        }
    }
    Ok(Some(ColonyPoolCredit {
        settled: abi_u64_saturating(&words[0..32]),
        credited: abi_u64_saturating(&words[32..64]),
        held: abi_u64_saturating(&held[0..32]),
        channels: settled_channels,
    }))
}

pub async fn rpc_payout_of(
    rpcs: &[String],
    worker: &str,
    pool: &str,
) -> Result<Option<String>, String> {
    let mut data = selector_4("payoutOf(address)");
    data.extend_from_slice(&address_word(worker)?);
    let word = rpc_eth_call(rpcs, pool, &data, "latest").await?;
    if word.is_empty() {
        return Err("Pool has no contract on-chain".into());
    }
    if word.len() != 32 {
        return Err("Malformed payoutOf answer".into());
    }
    if word[12..32].iter().all(|&b| b == 0) {
        Ok(None)
    } else {
        Ok(Some(format!("0x{}", hex::encode(&word[12..32]))))
    }
}

pub async fn rpc_payout_nonce(rpcs: &[String], worker: &str, pool: &str) -> Result<u64, String> {
    let mut data = selector_4("payoutNonce(address)");
    data.extend_from_slice(&address_word(worker)?);
    let word = rpc_eth_call(rpcs, pool, &data, "latest").await?;
    if word.len() != 32 {
        return Err("Malformed payoutNonce answer".into());
    }
    Ok(abi_u64_saturating(&word))
}

// ---------------------------------------------------------------------------
// Strict Loopback Local Model Inference (SSE + Buffered JSON)
// ---------------------------------------------------------------------------

pub enum LocalInferenceResult {
    Streamed {
        status: u16,
        counts: ColonyUsageCounts,
    },
    Buffered {
        status: u16,
        body: Vec<u8>,
        usage: Option<Value>,
        counts: ColonyUsageCounts,
    },
}

fn validate_loopback_base_url(base_url: &str) -> Result<url::Url, String> {
    let u = url::Url::parse(base_url.trim())
        .map_err(|_| "Invalid local model server URL".to_owned())?;
    if u.scheme() != "http" || !u.host_str().is_some_and(is_loopback_host) || u.port().is_none() {
        return Err("Refused non-loopback local inference target".into());
    }
    Ok(u)
}

pub async fn probe_loopback_models(base_url: &str) -> Result<Vec<String>, String> {
    let base = validate_loopback_base_url(base_url)?;
    let url = format!("{}/v1/models", base.as_str().trim_end_matches('/'));
    let client = build_strict_loopback_client(Some(Duration::from_secs(2)), Duration::from_secs(4))
        .map_err(|e| format!("Loopback client error: {e}"))?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Local model server unreachable: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Local model server answered HTTP {}",
            resp.status().as_u16()
        ));
    }
    let bytes = read_bounded_body(resp, 512 * 1024).await?;
    let val: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Unreadable /v1/models JSON".to_owned())?;
    let arr = val
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| val.get("models").and_then(Value::as_array))
        .or_else(|| val.as_array())
        .ok_or_else(|| "No model list in /v1/models".to_owned())?;
    Ok(arr
        .iter()
        .filter_map(|m| {
            m.get("id")
                .or_else(|| m.get("model"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect())
}

/// Streams or buffers a `/v1/chat/completions` call strictly against a loopback local engine.
pub async fn complete_local_inference<F>(
    base_url: &str,
    request_body: Vec<u8>,
    stream: bool,
    mut on_sse_event: F,
) -> Result<LocalInferenceResult, String>
where
    F: FnMut(String, Option<Value>) -> Result<(), String>,
{
    let base = validate_loopback_base_url(base_url)?;
    let url = format!(
        "{}/v1/chat/completions",
        base.as_str().trim_end_matches('/')
    );
    let client =
        build_strict_loopback_client(Some(Duration::from_secs(5)), Duration::from_secs(300))
            .map_err(|e| format!("Local inference client init failed: {e}"))?;
    let mut resp = client
        .post(url)
        .header("content-type", "application/json")
        .body(request_body)
        .send()
        .await
        .map_err(|e| format!("Local model request failed: {e}"))?;
    let status = resp.status().as_u16();
    let is_sse = stream
        && resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

    if !is_sse {
        let body = read_bounded_body(resp, COLONY_MAX_BUFFERED_ANSWER_BYTES + 1024).await?;
        let usage = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| v.get("usage").cloned());
        let counts = usage
            .as_ref()
            .map(ColonyUsageCounts::from_usage_json)
            .unwrap_or_default();
        return Ok(LocalInferenceResult::Buffered {
            status,
            body,
            usage,
            counts,
        });
    }

    let mut line_buf = String::new();
    let mut total_streamed_bytes = 0usize;
    let mut last_counts = ColonyUsageCounts::default();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Local stream interrupted: {e}"))?
    {
        if line_buf.len().saturating_add(chunk.len()) > COLONY_MAX_SSE_LINE_BYTES {
            return Err("Local model SSE event line exceeded 1 MiB safety limit.".into());
        }
        line_buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = line_buf.find('\n') {
            let line = line_buf[..pos].trim_end_matches('\r').to_owned();
            line_buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            total_streamed_bytes = total_streamed_bytes.saturating_add(data.len() + 6);
            if total_streamed_bytes > COLONY_MAX_BUFFERED_ANSWER_BYTES {
                return Err("Local model streamed answer exceeded 15 MiB safety limit.".into());
            }
            let usage = serde_json::from_str::<Value>(data)
                .ok()
                .and_then(|v| v.get("usage").filter(|u| u.is_object()).cloned());
            if let Some(ref u) = usage {
                last_counts = ColonyUsageCounts::from_usage_json(u);
            }
            on_sse_event(data.to_owned(), usage)?;
        }
    }
    Ok(LocalInferenceResult::Streamed {
        status,
        counts: last_counts,
    })
}

// ---------------------------------------------------------------------------
// Antseed Buyer Loopback Try/Ask & Deposit Status (Strict 127.0.0.1:8377)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AntseedTryAskOutcome {
    Answer {
        content: String,
        model: String,
        prompt_tokens: u64,
        completion_tokens: u64,
    },
    VerifierMismatch {
        pinned: Option<String>,
        installed: Option<String>,
        detail: String,
    },
    VerificationFailed {
        detail: String,
    },
    DepositRequired {
        detail: String,
    },
    Failed {
        detail: String,
    },
}

pub async fn try_ask_antseed_buyer(
    model: &str,
    prompt: &str,
    timeout: Duration,
) -> AntseedTryAskOutcome {
    let clean_prompt = prompt.trim();
    if clean_prompt.is_empty() {
        return AntseedTryAskOutcome::Failed {
            detail: "Enter a prompt before sending.".into(),
        };
    }
    let clean_model = model.trim();
    if clean_model.is_empty() {
        return AntseedTryAskOutcome::Failed {
            detail: "Select an offer or enter a model ID before testing.".into(),
        };
    }
    let Ok(client) = build_strict_loopback_client(Some(Duration::from_secs(3)), timeout) else {
        return AntseedTryAskOutcome::Failed {
            detail: "Could not initialize loopback buyer client.".into(),
        };
    };
    let url = format!("{ANTSEED_BUYER_LOOPBACK_ROOT}/v1/chat/completions");
    let body = json!({
        "model": clean_model,
        "messages": [{ "role": "user", "content": clean_prompt }],
        "stream": false,
        "max_tokens": 512,
    });
    let resp = match client.post(url).json(&body).send().await {
        Ok(r) => r,
        Err(_) => {
            return AntseedTryAskOutcome::Failed {
                detail: "Local buyer is unreachable on 127.0.0.1:8377. Start Buyer first.".into(),
            };
        }
    };
    let status = resp.status().as_u16();
    let bytes = match read_bounded_body(resp, MAX_TRY_ASK_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => return AntseedTryAskOutcome::Failed { detail: e },
    };
    let parsed = serde_json::from_slice::<Value>(&bytes).ok();
    let err_msg = parsed
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(512)])
                .trim()
                .to_owned()
        });

    if !(200..300).contains(&status) {
        if matches!(status, 500 | 502 | 503) {
            if let Some((pinned, installed)) = parse_verifier_mismatch_error(&err_msg) {
                let detail = match &installed {
                    Some(inst) => format!(
                        "Verifier version conflict: {inst} installed, {pinned} required by @antseed/cli."
                    ),
                    None => format!(
                        "Pinned verifier @antseed/antseed-verifier@{pinned} is not prepared yet."
                    ),
                };
                return AntseedTryAskOutcome::VerifierMismatch {
                    pinned: Some(pinned),
                    installed,
                    detail,
                };
            }
            if err_msg.contains("@antseed/antseed-verifier") && err_msg.contains("version-locked") {
                return AntseedTryAskOutcome::VerifierMismatch {
                    pinned: None,
                    installed: None,
                    detail: "Pinned verifier version conflict. Prepare the pinned verifier and restart buyer.".into(),
                };
            }
            if err_msg.contains("failed required verification") {
                return AntseedTryAskOutcome::VerificationFailed {
                    detail:
                        "Antseed couldn’t verify the selected seller. Pick another verified offer."
                            .into(),
                };
            }
        }
        let low = err_msg.to_ascii_lowercase();
        if status == 402 {
            let detail = if low.contains("spend_limit_reached") {
                "Gateway spend limit reached. Top-ups only add credits and never raise spend limits."
            } else {
                "Base USDC buyer deposit is empty or too low. Top up via x402, Base USDC QR, or Card below."
            };
            return AntseedTryAskOutcome::DepositRequired {
                detail: detail.into(),
            };
        }
        if status == 429 && low.contains("free_tier_exhausted") {
            return AntseedTryAskOutcome::Failed {
                detail:
                    "Free Antseed seller rate limit reached. Try another free model or add funds."
                        .into(),
            };
        }
        if status == 400
            && (low.contains("context_length")
                || low.contains("context length")
                || low.contains("maximum context"))
        {
            return AntseedTryAskOutcome::Failed {
                detail: "Prompt exceeds the selected model’s context window. \
                         Shorten or compact the prompt."
                    .into(),
            };
        }
        if status == 404 {
            return AntseedTryAskOutcome::Failed {
                detail: "No connected Antseed peer currently serves that model.".into(),
            };
        }
        if low.contains("maxstreambufferbytes")
            || (low.contains("buffer") && (low.contains("limit") || low.contains("exceeded")))
        {
            return AntseedTryAskOutcome::Failed {
                detail: "Streamed answer hit Antseed’s safety buffer limit.".into(),
            };
        }
        return AntseedTryAskOutcome::Failed {
            detail: if err_msg.is_empty() {
                format!("Buyer returned HTTP {status}.")
            } else {
                format!("Buyer HTTP {status}: {err_msg}")
            },
        };
    }

    let Some(val) = parsed else {
        return AntseedTryAskOutcome::Failed {
            detail: "Unreadable JSON response from local buyer.".into(),
        };
    };
    let content = val
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let returned_model = val
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(clean_model)
        .to_owned();
    let counts = val
        .get("usage")
        .map(ColonyUsageCounts::from_usage_json)
        .unwrap_or_default();
    AntseedTryAskOutcome::Answer {
        content,
        model: returned_model,
        prompt_tokens: counts.prompt,
        completion_tokens: counts.completion,
    }
}

pub async fn fetch_buyer_deposit_status(timeout: Duration) -> Option<Value> {
    let client = build_strict_loopback_client(Some(Duration::from_secs(2)), timeout).ok()?;
    let url = format!("{ANTSEED_BUYER_LOOPBACK_ROOT}/_antseed/deposits/status");
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_bounded_body(resp, 128 * 1024).await.ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()
}
