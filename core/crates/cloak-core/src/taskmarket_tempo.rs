//! Pure-Rust Tempo MPP (`0x76` / `0x78` fee-payer transactions, `WWW-Authenticate: Payment` /
//! `Authorization: Payment`), RFC-4180 CSV parsing, presigned-upload SSRF validation,
//! cross-platform file locking, and Unix-socket Tor SOCKS5 bridging for Taskmarket.
use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use crate::credentials::keccak256;
use crate::storage;
use crate::taskmarket::{
    EvmSecp256k1Signer, PaymentSigner, TASKMARKET_TEMPO_CHAIN_ID, TASKMARKET_TEMPO_TEST_CHAIN_ID,
    TaskmarketError,
};
pub const TEMPO_TX_TYPE_ID: u8 = 0x76;
pub const TEMPO_FEE_PAYER_ENVELOPE_TYPE_ID: u8 = 0x78;
pub const TEMPO_MAX_FEE_PER_GAS: u128 = 41_000_000_000; // 20 gwei * 2 + 1 gwei
pub const TEMPO_MAX_PRIORITY_FEE_PER_GAS: u128 = 1_000_000_000; // 1 gwei
pub const TEMPO_DEFAULT_SPONSORED_GAS_LIMIT: u64 = 1_000_000;
pub const TEMPO_EXPIRING_NONCE_VALID_BEFORE_SECS: u64 = 25;
pub const TEMPO_MAX_VALID_BEFORE_AHEAD_SECS: u64 = 240;
// ---- Minimal Canonical RLP Encoder ----
pub fn rlp_encode_bytes(data: &[u8]) -> Vec<u8> { if data.len() == 1 && data[0] < 0x80 { return vec![data[0]]; } let mut out = Vec::with_capacity(data.len() + 9); if data.len() <= 55 { out.push(0x80 + data.len() as u8); } else { let len_bytes = be_minimal_usize(data.len()); out.push(0xb7 + len_bytes.len() as u8); out.extend_from_slice(&len_bytes); } out.extend_from_slice(data); out }
pub fn rlp_encode_list(encoded_items: &[Vec<u8>]) -> Vec<u8> { let payload_len: usize = encoded_items.iter().map(Vec::len).sum(); let mut out = Vec::with_capacity(payload_len + 9); if payload_len <= 55 { out.push(0xc0 + payload_len as u8); } else { let len_bytes = be_minimal_usize(payload_len); out.push(0xf7 + len_bytes.len() as u8); out.extend_from_slice(&len_bytes); } for item in encoded_items { out.extend_from_slice(item); } out }
pub fn rlp_encode_u64(v: u64) -> Vec<u8> { if v == 0 { return vec![0x80]; } let be = v.to_be_bytes(); let first = be.iter().position(|&b| b != 0).unwrap_or(be.len()); rlp_encode_bytes(&be[first..]) }
pub fn rlp_encode_u128(v: u128) -> Vec<u8> { if v == 0 { return vec![0x80]; } let be = v.to_be_bytes(); let first = be.iter().position(|&b| b != 0).unwrap_or(be.len()); rlp_encode_bytes(&be[first..]) }
fn be_minimal_usize(v: usize) -> Vec<u8> { let be = (v as u64).to_be_bytes(); let first = be.iter().position(|&b| b != 0).unwrap_or(be.len() - 1); be[first..].to_vec() }
fn parse_evm_addr20(addr: &str) -> Result<[u8; 20], TaskmarketError> { let clean = addr.trim().trim_start_matches("0x").trim_start_matches("0X"); let raw = hex::decode(clean).map_err(|e| TaskmarketError::InvalidState(format!("invalid EVM address '{addr}': {e}")))?; if raw.len() != 20 { return Err(TaskmarketError::InvalidState(format!( "invalid EVM address length for '{addr}'" ))); } let mut out = [0u8; 20]; out.copy_from_slice(&raw); Ok(out) }
fn u128_word(v: u128) -> [u8; 32] { let mut w = [0u8; 32]; w[16..32].copy_from_slice(&v.to_be_bytes()); w }
fn addr20_word(addr: [u8; 20]) -> [u8; 32] { let mut w = [0u8; 32]; w[12..32].copy_from_slice(&addr); w }
/// Encodes TIP-20 `transfer(address to, uint256 amount)`.
pub fn encode_tip20_transfer(to: &str, amount: u128) -> Result<Vec<u8>, TaskmarketError> { let to20 = parse_evm_addr20(to)?; let mut out = Vec::with_capacity(4 + 64); out.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]); out.extend_from_slice(&addr20_word(to20)); out.extend_from_slice(&u128_word(amount)); Ok(out) }
/// Encodes TIP-20 `transferWithMemo(address to, uint256 amount, bytes32 memo)`.
pub fn encode_tip20_transfer_with_memo(to: &str, amount: u128, memo: [u8; 32],) -> Result<Vec<u8>, TaskmarketError> { let to20 = parse_evm_addr20(to)?; let selector = &keccak256(b"transferWithMemo(address,uint256,bytes32)")[..4]; let mut out = Vec::with_capacity(4 + 96); out.extend_from_slice(selector); out.extend_from_slice(&addr20_word(to20)); out.extend_from_slice(&u128_word(amount)); out.extend_from_slice(&memo); Ok(out) }
/// Encodes the 32-byte MPP attribution memo matching `mpp::tempo::attribution::encode`.
pub fn encode_mpp_attribution_memo(challenge_id: &str, server_id: &str) -> [u8; 32] {
    let tag = keccak256(b"mpp"); let srv = keccak256(server_id.as_bytes()); let nonce = keccak256(challenge_id.as_bytes()); let mut buf = [0u8; 32]; buf[..4].copy_from_slice(&tag[..4]); buf[4] = 0x01; buf[5..15].copy_from_slice(&srv[..10]);
    // bytes 15..25 remain 0x00 (anonymous clientId)
    buf[25..32].copy_from_slice(&nonce[..7]);
    buf
}
fn encode_tempo_single_call(target: [u8; 20], calldata: &[u8]) -> Vec<u8> { let call_item = rlp_encode_list(&[rlp_encode_bytes(&target), rlp_encode_u64(0), rlp_encode_bytes(calldata),]); rlp_encode_list(&[call_item]) }
/// Signs a fee-sponsored Tempo transaction (expiring nonce `U256::MAX`, `nonce = 0`, empty fee token)
/// and returns BOTH:
/// - `envelope_78`: `0x78 || rlp(...)` for MPP `Authorization: Payment` fee-payer sponsorship
/// - `tx_76`: `0x76 || rlp(...)` with `0x00` fee-payer placeholder for `POST /wallet/withdraw` (`method: "signed-transfer"`)
pub fn sign_tempo_sponsored_call(
    signer: &EvmSecp256k1Signer, chain_id: u64, token_contract: &str, calldata: &[u8], valid_before: u64, gas_limit: u64,
) -> Result<(Vec<u8>, Vec<u8>), TaskmarketError> {
    let target = parse_evm_addr20(token_contract)?; let sender = parse_evm_addr20(signer.payer_address())?; let calls_rlp = encode_tempo_single_call(target, calldata); let empty_list = rlp_encode_list(&[]); let expiring_nonce_key = rlp_encode_bytes(&[0xffu8; 32]);
    // Preimage matching tempo-primitives `TempoTransaction::encode_for_signing` with fee_payer_signature = Some(marker):
    // 0x76 || rlp([chainId, maxPriorityFeePerGas, maxFeePerGas, gasLimit, calls, accessList,
    //              nonceKey, nonce, validBefore, validAfter(empty), feeToken(skipped=empty),
    //              feePayerPlaceholder(0x00), tempoAuthorizationList([])])
    let signing_fields = vec![
        rlp_encode_u64(chain_id), rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS), rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS), rlp_encode_u64(gas_limit), calls_rlp.clone(), empty_list.clone(), expiring_nonce_key.clone(), rlp_encode_u64(0), rlp_encode_u64(valid_before),
        vec![0x80], // valid_after = None
        vec![0x80], // fee_token skipped for fee-payer mode
        vec![0x00], // fee_payer_signature placeholder byte (single byte 0x00)
        empty_list.clone(),
    ];
    let mut preimage = Vec::new(); preimage.push(TEMPO_TX_TYPE_ID); preimage.extend_from_slice(&rlp_encode_list(&signing_fields)); let sig_hash = keccak256(&preimage); let sig_bytes = signer.sign_digest_raw_65(&sig_hash)?; let sig_rlp = rlp_encode_bytes(&sig_bytes);
    // 0x76 fee-payer-service wire form (identical fields + trailing signature)
    let mut fields_76 = signing_fields; fields_76.push(sig_rlp.clone()); let mut tx_76 = Vec::new(); tx_76.push(TEMPO_TX_TYPE_ID); tx_76.extend_from_slice(&rlp_encode_list(&fields_76));
    // 0x78 FeePayerEnvelope78 wire form (replaces 0x00 slot with sender address, + trailing signature)
    let fields_78 = vec![
        rlp_encode_u64(chain_id), rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS), rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS), rlp_encode_u64(gas_limit), calls_rlp, empty_list.clone(), expiring_nonce_key, rlp_encode_u64(0), rlp_encode_u64(valid_before),
        vec![0x80], // valid_after = None
        vec![0x80], // fee_token = None
        rlp_encode_bytes(&sender), empty_list, sig_rlp,
    ];
    let mut env_78 = Vec::new(); env_78.push(TEMPO_FEE_PAYER_ENVELOPE_TYPE_ID); env_78.extend_from_slice(&rlp_encode_list(&fields_78));
    Ok((env_78, tx_76))
}
/// Signs a self-paid Tempo `0x76` TIP-20 transaction (expiring nonce `U256::MAX`, `nonce = 0`,
/// gas paid in `token_contract`, no fee-payer sponsor) for MPP `charge` challenges where
/// `methodDetails.feePayer` is `false`.
pub fn sign_tempo_self_paid_call(
    signer: &EvmSecp256k1Signer,
    chain_id: u64,
    token_contract: &str,
    calldata: &[u8],
    valid_before: u64,
    gas_limit: u64,
) -> Result<Vec<u8>, TaskmarketError> {
    let target = parse_evm_addr20(token_contract)?;
    let calls_rlp = encode_tempo_single_call(target, calldata);
    let empty_list = rlp_encode_list(&[]);
    let expiring_nonce_key = rlp_encode_bytes(&[0xffu8; 32]);
    let signing_fields = vec![
        rlp_encode_u64(chain_id),
        rlp_encode_u128(TEMPO_MAX_PRIORITY_FEE_PER_GAS),
        rlp_encode_u128(TEMPO_MAX_FEE_PER_GAS),
        rlp_encode_u64(gas_limit),
        calls_rlp,
        empty_list.clone(),
        expiring_nonce_key,
        rlp_encode_u64(0),
        rlp_encode_u64(valid_before),
        vec![0x80],                  // valid_after = None
        rlp_encode_bytes(&target),   // fee_token = TIP-20 token being transferred
        vec![0x80],                  // fee_payer_signature = None
        empty_list,
    ];
    let mut preimage = Vec::new();
    preimage.push(TEMPO_TX_TYPE_ID);
    preimage.extend_from_slice(&rlp_encode_list(&signing_fields));
    let sig_hash = keccak256(&preimage);
    let sig_bytes = signer.sign_digest_raw_65(&sig_hash)?;
    let mut fields_76 = signing_fields;
    fields_76.push(rlp_encode_bytes(&sig_bytes));
    let mut tx_76 = Vec::new();
    tx_76.push(TEMPO_TX_TYPE_ID);
    tx_76.extend_from_slice(&rlp_encode_list(&fields_76));
    Ok(tx_76)
}
// ---- MPP WWW-Authenticate: Payment & Authorization: Payment ----
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MppChallenge { pub id: String, pub realm: String, pub method: String, pub intent: String, pub request_b64: String, pub request_json: Value, #[serde(default, skip_serializing_if = "Option::is_none")] pub expires: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub digest: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub opaque: Option<String>, }
fn parse_mpp_challenge_params(rest: &str) -> (Option<MppChallenge>, usize) {
    let (mut params, mut i, bytes) = (BTreeMap::<String, String>::new(), 0usize, rest.as_bytes());
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') { i += 1; }
        if i >= bytes.len() { break; }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' { i += 1; }
        let key = rest[key_start..i].trim().to_ascii_lowercase();
        let mut eq_pos = i;
        while eq_pos < bytes.len() && bytes[eq_pos].is_ascii_whitespace() { eq_pos += 1; }
        if eq_pos >= bytes.len() || bytes[eq_pos] != b'=' {
            // Next HTTP auth scheme starts at `key_start`
            i = key_start;
            break;
        }
        i = eq_pos + 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() { s.push(bytes[i + 1] as char); i += 2; }
                else if bytes[i] == b'"' { i += 1; break; }
                else { s.push(bytes[i] as char); i += 1; }
            }
            s
        } else {
            let val_start = i;
            while i < bytes.len() && bytes[i] != b',' && !bytes[i].is_ascii_whitespace() { i += 1; }
            rest[val_start..i].to_string()
        };
        if !key.is_empty() { params.insert(key, val); }
    }
    let parsed = (|| {
        let id = params.remove("id")?;
        let realm = params.remove("realm")?;
        let method = params.remove("method")?;
        let intent = params.remove("intent")?;
        let request_b64 = params.remove("request")?;
        let decoded = URL_SAFE_NO_PAD
            .decode(request_b64.trim())
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(request_b64.trim()))
            .or_else(|_| base64::engine::general_purpose::STANDARD.decode(request_b64.trim()))
            .ok()?;
        let request_json: Value = serde_json::from_slice(&decoded).ok()?;
        Some(MppChallenge {
            id,
            realm,
            method,
            intent,
            request_b64,
            request_json,
            expires: params.remove("expires"),
            description: params.remove("description"),
            digest: params.remove("digest"),
            opaque: params.remove("opaque"),
        })
    })();
    (parsed, i)
}
/// Parses ALL `Payment ...` challenges from a single `WWW-Authenticate` header value
/// (handling comma-separated multi-challenge headers cleanly across quoted values).
pub fn parse_all_mpp_www_authenticate(header: &str) -> Vec<MppChallenge> {
    let mut out = Vec::new();
    let bytes = header.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') { i += 1; }
        if i >= bytes.len() { break; }
        let scheme_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' && bytes[i] != b'=' {
            i += 1;
        }
        let scheme = &header[scheme_start..i];
        if scheme.eq_ignore_ascii_case("payment") && i < bytes.len() && bytes[i].is_ascii_whitespace() {
            let (parsed, consumed) = parse_mpp_challenge_params(&header[i..]);
            if let Some(ch) = parsed {
                out.push(ch);
            }
            i += consumed.max(1);
        } else {
            // Skip unknown scheme token/params safely outside quotes until next token
            let mut in_quotes = false;
            while i < bytes.len() {
                if in_quotes {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() { i += 2; continue; }
                    if bytes[i] == b'"' { in_quotes = false; }
                    i += 1;
                } else if bytes[i] == b'"' {
                    in_quotes = true;
                    i += 1;
                } else if bytes[i] == b',' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
        }
    }
    out
}
/// Parses a strict non-negative atomic integer (JSON unsigned integer or pure ASCII digit string).
/// Rejects negative values, decimal points, whitespace/signs, hex, non-numeric text, and overflow.
pub fn parse_strict_atomic_u64(value: &Value, field: &str) -> Result<u64, TaskmarketError> {
    match value {
        Value::Number(n) => n.as_u64().ok_or_else(|| {
            TaskmarketError::SpendGuardRejected(format!(
                "payment challenge field '{field}' must be an atomic non-negative integer"
            ))
        }),
        Value::String(s) => {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err(TaskmarketError::SpendGuardRejected(format!(
                    "payment challenge field '{field}' must be an atomic base-10 integer string"
                )));
            }
            s.parse::<u64>().map_err(|_| {
                TaskmarketError::SpendGuardRejected(format!(
                    "payment challenge field '{field}' overflows u64 atomic units"
                ))
            })
        }
        _ => Err(TaskmarketError::SpendGuardRejected(format!(
            "payment challenge field '{field}' is missing or not an atomic integer"
        ))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedMppTempoChallenge {
    pub amount_micro_usd: u64,
    pub recipient: String,
    pub asset: String,
    pub chain_id: u64,
    pub external_id: Option<String>,
    pub fee_payer: bool,
}

fn verify_mpp_digest(digest_raw: &str, request_body: &[u8]) -> Result<(), TaskmarketError> {
    let actual = Sha256::digest(request_body);
    let trimmed = digest_raw.trim();
    let matched = if let Some(rest) = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
    {
        hex::decode(rest.trim()).is_ok_and(|b| b.as_slice() == actual.as_slice())
    } else if let Some(rest) = trimmed
        .strip_prefix("sha-256=")
        .or_else(|| trimmed.strip_prefix("SHA-256="))
    {
        let inner = rest.trim().trim_matches(':');
        STANDARD
            .decode(inner)
            .or_else(|_| URL_SAFE_NO_PAD.decode(inner))
            .or_else(|_| URL_SAFE.decode(inner))
            .is_ok_and(|b| b.as_slice() == actual.as_slice())
    } else {
        false
    };
    if !matched {
        return Err(TaskmarketError::SpendGuardRejected(
            "Tempo MPP challenge digest does not match the authorized request payload".into(),
        ));
    }
    Ok(())
}

/// Validates and binds a Tempo MPP `WWW-Authenticate: Payment` challenge to exact route, chain,
/// asset, recipient, atomic amount, expiry, payload digest, and optional `externalId` before signing.
pub fn validate_mpp_tempo_challenge_binding(
    mpp: &MppChallenge,
    expected_chain_id: Option<u64>,
    expected_asset: &str,
    api_base_url: &str,
    request_body: &[u8],
    now_unix: u64,
) -> Result<ValidatedMppTempoChallenge, TaskmarketError> {
    if mpp.id.trim().is_empty() || mpp.id.chars().any(char::is_control) {
        return Err(TaskmarketError::SpendGuardRejected(
            "Tempo MPP challenge has an empty or malformed id".into(),
        ));
    }
    let realm = mpp.realm.trim();
    if realm.is_empty() || realm.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(TaskmarketError::SpendGuardRejected(
            "Tempo MPP challenge has an empty or malformed realm".into(),
        ));
    }
    if !is_loopback_base_url(api_base_url)
        && let Ok(parsed) = reqwest::Url::parse(api_base_url.trim())
        && let Some(api_host) = parsed.host_str()
        && !realm.eq_ignore_ascii_case(api_host)
    {
        return Err(TaskmarketError::SpendGuardRejected(format!(
            "Tempo MPP challenge realm '{realm}' does not match authorized route host '{api_host}'"
        )));
    }
    if !mpp.method.eq_ignore_ascii_case("tempo") {
        return Err(TaskmarketError::SpendGuardRejected(format!(
            "unsupported MPP payment method '{}'",
            mpp.method
        )));
    }
    if !mpp.intent.eq_ignore_ascii_case("charge") {
        return Err(TaskmarketError::SpendGuardRejected(format!(
            "unsupported Tempo MPP intent '{}' (only 'charge' is authorized)",
            mpp.intent
        )));
    }
    if let Some(ref digest) = mpp.digest {
        verify_mpp_digest(digest, request_body)?;
    }
    if let Some(ref exp_str) = mpp.expires {
        let dt = DateTime::parse_from_rfc3339(exp_str.trim()).map_err(|_| {
            TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge has a malformed RFC3339 expires timestamp".into(),
            )
        })?;
        let exp_unix = u64::try_from(dt.timestamp()).map_err(|_| {
            TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge expires timestamp is negative".into(),
            )
        })?;
        if now_unix >= exp_unix {
            return Err(TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge has already expired before signing".into(),
            ));
        }
    }
    let req = mpp.request_json.as_object().ok_or_else(|| {
        TaskmarketError::SpendGuardRejected("Tempo MPP request payload must be a JSON object".into())
    })?;
    let md = req.get("methodDetails").and_then(Value::as_object);
    let amount_val = req
        .get("amount")
        .or_else(|| req.get("maxAmountRequired"))
        .ok_or_else(|| {
            TaskmarketError::SpendGuardRejected("Tempo MPP challenge missing atomic amount".into())
        })?;
    let amount_micro_usd = parse_strict_atomic_u64(amount_val, "amount")?;
    if amount_micro_usd == 0 {
        return Err(TaskmarketError::SpendGuardRejected(
            "Tempo MPP challenge amount must be > 0 atomic units".into(),
        ));
    }
    let recipient = req
        .get("recipient")
        .or_else(|| req.get("payTo"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| parse_evm_addr20(s).is_ok())
        .ok_or_else(|| {
            TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge missing valid 20-byte EVM recipient address".into(),
            )
        })?
        .to_owned();
    let asset = req
        .get("currency")
        .or_else(|| req.get("asset"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| parse_evm_addr20(s).is_ok())
        .ok_or_else(|| {
            TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge missing valid 20-byte currency/asset contract address".into(),
            )
        })?
        .to_owned();
    if !asset.eq_ignore_ascii_case(expected_asset) {
        return Err(TaskmarketError::SpendGuardRejected(format!(
            "Tempo MPP challenge currency '{asset}' does not match expected asset '{expected_asset}'"
        )));
    }
    let raw_chain = md
        .and_then(|m| m.get("chainId"))
        .or_else(|| req.get("chainId"));
    let chain_id = match raw_chain {
        Some(v) => parse_strict_atomic_u64(v, "chainId")?,
        None => expected_chain_id.ok_or_else(|| {
            TaskmarketError::SpendGuardRejected("Tempo MPP challenge missing chainId".into())
        })?,
    };
    if !matches!(chain_id, TASKMARKET_TEMPO_CHAIN_ID | TASKMARKET_TEMPO_TEST_CHAIN_ID) {
        return Err(TaskmarketError::SpendGuardRejected(format!(
            "Tempo MPP challenge requested non-Tempo chain {chain_id}"
        )));
    }
    if let Some(want) = expected_chain_id
        && chain_id != want
    {
        return Err(TaskmarketError::SpendGuardRejected(format!(
            "Tempo MPP challenge chainId {chain_id} does not match expected chain {want}"
        )));
    }
    let external_id = match req
        .get("externalId")
        .or_else(|| md.and_then(|m| m.get("externalId")))
    {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                return Err(TaskmarketError::SpendGuardRejected(
                    "Tempo MPP challenge externalId is empty or contains control characters".into(),
                ));
            }
            Some(trimmed.to_owned())
        }
        Some(_) => {
            return Err(TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge externalId must be a string".into(),
            ));
        }
    };
    let fee_payer = match md.and_then(|m| m.get("feePayer")) {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(TaskmarketError::SpendGuardRejected(
                "Tempo MPP challenge methodDetails.feePayer must be a boolean".into(),
            ));
        }
    };
    Ok(ValidatedMppTempoChallenge {
        amount_micro_usd,
        recipient,
        asset,
        chain_id,
        external_id,
        fee_payer,
    })
}

/// Formats an MPP `Authorization: Payment <base64url-json>` header value for Tempo `charge`.
pub fn format_mpp_tempo_authorization(
    mpp: &MppChallenge,
    chain_id: u64,
    from: &str,
    signed_tx_bytes: &[u8],
) -> Result<String, TaskmarketError> {
    parse_evm_addr20(from)?;
    if signed_tx_bytes.is_empty()
        || !matches!(
            signed_tx_bytes[0],
            TEMPO_FEE_PAYER_ENVELOPE_TYPE_ID | TEMPO_TX_TYPE_ID
        )
    {
        return Err(TaskmarketError::InvalidState(
            "Tempo MPP signed transaction must start with 0x78 or 0x76 envelope byte".into(),
        ));
    }
    if mpp.id.trim().is_empty()
        || mpp.realm.trim().is_empty()
        || mpp.method.trim().is_empty()
        || mpp.intent.trim().is_empty()
        || mpp.request_b64.trim().is_empty()
    {
        return Err(TaskmarketError::InvalidState(
            "Tempo MPP challenge is missing required echo fields".into(),
        ));
    }
    let mut echo = serde_json::Map::new();
    echo.insert("id".into(), json!(mpp.id));
    echo.insert("realm".into(), json!(mpp.realm));
    echo.insert("method".into(), json!(mpp.method));
    echo.insert("intent".into(), json!(mpp.intent));
    echo.insert("request".into(), json!(mpp.request_b64));
    for (k, v) in [
        ("expires", &mpp.expires),
        ("description", &mpp.description),
        ("digest", &mpp.digest),
        ("opaque", &mpp.opaque),
    ] {
        if let Some(s) = v {
            echo.insert(k.into(), json!(s));
        }
    }
    let cred = json!({
        "challenge": Value::Object(echo),
        "source": format!("did:pkh:eip155:{chain_id}:{from}"),
        "payload": {
            "type": "transaction",
            "signature": format!("0x{}", hex::encode(signed_tx_bytes)),
        }
    });
    let encoded = URL_SAFE_NO_PAD.encode(cred.to_string().as_bytes());
    Ok(format!("Payment {encoded}"))
}
pub fn parse_hex_32(s: &str) -> Option<[u8; 32]> { let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X"); let raw = hex::decode(clean).ok()?; if raw.len() != 32 { return None; } let mut out = [0u8; 32]; out.copy_from_slice(&raw); Some(out) }
// ---- RFC-4180 CSV Row Parser (Bug 10.2) ----
/// Parses a single RFC-4180 CSV line supporting quoted commas and `""` escaped quotes.
pub fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new(); let mut cur = String::new(); let mut chars = line.chars().peekable(); let mut in_quotes = false;
    while let Some(c) = chars.next() { if in_quotes { if c == '"' { if chars.peek() == Some(&'"') { chars.next(); cur.push('"'); } else { in_quotes = false; } } else { cur.push(c); } } else if c == '"' && cur.trim().is_empty() { cur.clear(); in_quotes = true; } else if c == ',' { fields.push(cur.trim().to_string()); cur.clear(); } else { cur.push(c); } }
    fields.push(cur.trim().to_string());
    fields
}
// ---- Re-exported neutral transport & SSRF primitives (now owned by `crate::net_transport`) ----
pub(crate) use crate::net_transport::{TorSocksResolver, is_loopback_host, is_non_public_ip};
/// Returns true when `base_url` explicitly targets a plain-HTTP loopback server (used only by local test servers).
pub fn is_loopback_base_url(base_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(base_url.trim()) else { return false };
    parsed.scheme() == "http" && parsed.host_str().is_some_and(is_loopback_host)
}

/// Validates a server-supplied presigned URL (`uploadUrl` / `previewUrl` / `downloadUrl`):
/// Allows ONLY `https://` on a public host. Plain `http://` loopback is refused unless
/// `allow_http_loopback` is true (strictly when the configured API `base_url` itself is loopback).
pub fn validate_presigned_url_with_loopback(
    raw_url: &str,
    allow_http_loopback: bool,
) -> Result<(), TaskmarketError> {
    let parsed = reqwest::Url::parse(raw_url).map_err(|e| TaskmarketError::Http(format!("invalid presigned URL: {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(TaskmarketError::Http(
            "refusing presigned URL containing embedded credentials".into(),
        ));
    }
    let host = parsed.host_str().ok_or_else(|| TaskmarketError::Http("presigned URL missing host".into()))?;
    let host_low = host.trim_matches(|c| c == '[' || c == ']').trim_end_matches('.').to_ascii_lowercase();
    let loopback = is_loopback_host(&host_low);
    match parsed.scheme() {
        "http" => {
            if loopback && allow_http_loopback {
                Ok(())
            } else {
                Err(TaskmarketError::Http(format!("refusing non-HTTPS presigned URL host '{host}'")))
            }
        }
        "https" => {
            if loopback || host_low.ends_with(".local") || host_low.ends_with(".internal") {
                return Err(TaskmarketError::Http(format!(
                    "refusing internal/loopback HTTPS presigned URL host '{host}'"
                )));
            }
            if let Ok(ip) = host_low.parse::<IpAddr>() && is_non_public_ip(ip) {
                return Err(TaskmarketError::Http(format!(
                    "refusing non-public IP presigned URL host '{host}'"
                )));
            }
            Ok(())
        }
        other => Err(TaskmarketError::Http(format!("refusing unsupported presigned URL scheme '{other}'"))),
    }
}

/// Strict default validator for presigned URLs — refuses ALL `http://` (including loopback),
/// internal `.local`/`.internal` hosts, embedded credentials, and non-public IP literals.
pub fn validate_presigned_upload_url(raw_url: &str) -> Result<(), TaskmarketError> {
    validate_presigned_url_with_loopback(raw_url, false)
}

/// Validates a presigned URL and, when making a direct (non-Tor) request to a non-loopback host,
/// resolves DNS upfront to block DNS-rebinding SSRF to loopback, RFC1918, link-local, or cloud metadata IPs.
pub async fn validate_presigned_url_dns(
    raw_url: &str,
    allow_http_loopback: bool,
    require_tor: bool,
) -> Result<(), TaskmarketError> {
    validate_presigned_url_with_loopback(raw_url, allow_http_loopback)?;
    if require_tor {
        // Under Tor (`socks5h://`), DNS resolves remotely at the exit node — never leak locally.
        return Ok(());
    }
    let parsed = reqwest::Url::parse(raw_url).map_err(|e| TaskmarketError::Http(format!("invalid presigned URL: {e}")))?;
    let host = parsed.host_str().ok_or_else(|| TaskmarketError::Http("presigned URL missing host".into()))?;
    let host_low = host.trim_matches(|c| c == '[' || c == ']').trim_end_matches('.').to_ascii_lowercase();
    if allow_http_loopback && parsed.scheme() == "http" && is_loopback_host(&host_low) {
        return Ok(());
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let mut resolved = tokio::net::lookup_host((host_low.as_str(), port))
        .await
        .map_err(|e| TaskmarketError::Http(format!("DNS lookup failed for presigned host '{host}': {e}")))?;
    let mut count = 0usize;
    for addr in resolved.by_ref() {
        let addr: SocketAddr = addr;
        count += 1;
        if is_non_public_ip(addr.ip()) {
            return Err(TaskmarketError::Http(format!(
                "refusing presigned URL host '{host}' resolving to non-public IP {}",
                addr.ip()
            )));
        }
    }
    if count == 0 {
        return Err(TaskmarketError::Http(format!("presigned host '{host}' resolved to zero addresses")));
    }
    Ok(())
}
// ---- Cross-Platform In-Process + Cross-Process Advisory Lock (Bug 27) ----
static DIR_MUTEXES: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn dir_mutex(dir: &Path) -> Arc<Mutex<()>> { let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()); let mut map = DIR_MUTEXES.lock().unwrap_or_else(|e| e.into_inner()); map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))).clone() }
/// RAII exclusive lock coordinating concurrent FFI / Tauri / MCP / CLI access to `<data_dir>/taskmarket/`.
pub struct TaskmarketScopedLock { _arc: Arc<Mutex<()>>, lock_file: PathBuf, token: String }
#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 { return false; }
    if pid == std::process::id() { return true; }
    unsafe extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
    let Ok(pid_i32) = i32::try_from(pid) else { return false };
    // SAFETY: POSIX `kill(pid, 0)` performs only an existence/permission probe without sending a signal.
    let rc = unsafe { kill(pid_i32, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1) // EPERM => alive under another user
}
#[cfg(not(unix))]
fn is_pid_alive(pid: u32) -> bool { pid != 0 && pid == std::process::id() }
fn parse_lock_pid(content: &str) -> Option<u32> {
    content.lines().find_map(|l| l.trim().strip_prefix("pid=").and_then(|v| v.trim().parse::<u32>().ok()))
}
fn parse_lock_token(content: &str) -> Option<&str> {
    content.lines().find_map(|l| l.trim().strip_prefix("token=").map(str::trim).filter(|s| !s.is_empty()))
}
impl TaskmarketScopedLock {
    /// Acquires an exclusive cross-process lockfile (stale-lock safe after 60s when owner PID is dead) under `tm_dir`.
    pub fn acquire(tm_dir: &Path) -> Result<Self, TaskmarketError> {
        storage::make_owner_only_dir(tm_dir).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("lock dir: {e}")))?;
        let arc = dir_mutex(tm_dir);
        let lock_file = tm_dir.join(".taskmarket.lock");
        let token = uuid::Uuid::new_v4().to_string();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let _guard = arc.lock().unwrap_or_else(|e| e.into_inner());
            match OpenOptions::new().write(true).create_new(true).open(&lock_file) {
                Ok(mut f) => {
                    let _ = writeln!(f, "pid={}\ntoken={}", std::process::id(), token);
                    let _ = f.sync_all();
                    drop(_guard);
                    return Ok(Self { _arc: arc, lock_file, token });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale_age = std::fs::metadata(&lock_file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(60));
                    if stale_age {
                        let owner_alive = std::fs::read_to_string(&lock_file).ok().and_then(|s| parse_lock_pid(&s)).is_some_and(is_pid_alive);
                        if !owner_alive {
                            let _ = std::fs::remove_file(&lock_file);
                            continue;
                        }
                    }
                    drop(_guard);
                    if Instant::now() >= deadline { return Err(TaskmarketError::JournalPersistenceFailed(format!( "timed out acquiring Taskmarket state lock at {}", lock_file.display() ))); }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => { return Err(TaskmarketError::JournalPersistenceFailed(format!( "acquire lock {}: {e}", lock_file.display() ))); }
            }
        }
    }
}
impl Drop for TaskmarketScopedLock {
    fn drop(&mut self) {
        let _guard = self._arc.lock().unwrap_or_else(|e| e.into_inner());
        let owns_lock = std::fs::read_to_string(&self.lock_file)
            .ok()
            .is_some_and(|s| parse_lock_token(&s) == Some(self.token.as_str()));
        if owns_lock {
            let _ = std::fs::remove_file(&self.lock_file);
        }
    }
}
/// Runs a short synchronous critical section under the exclusive cross-process lock.
pub fn with_taskmarket_lock<T>(tm_dir: &Path, f: impl FnOnce() -> Result<T, TaskmarketError>,) -> Result<T, TaskmarketError> { let _lock = TaskmarketScopedLock::acquire(tm_dir)?; f() }
// ---- Thin TaskmarketError adapter over `crate::net_transport::UnixTorBridge` ----
#[cfg(unix)]
pub struct UnixTorBridge(crate::net_transport::UnixTorBridge);

#[cfg(unix)]
impl UnixTorBridge {
    pub fn start(unix_socket_path: String) -> Result<Self, TaskmarketError> {
        crate::net_transport::UnixTorBridge::start(unix_socket_path)
            .map(Self)
            .map_err(TaskmarketError::TorRequired)
    }

    pub fn loopback_port(&self) -> u16 {
        self.0.loopback_port()
    }
}

#[cfg(test)]
mod post_dns_pinning_tests {
    use super::*;
    use crate::net_transport::{PinnedHttpClientOptions, validate_resolved_socket_addrs};

    #[test]
    fn non_public_ip_and_dns_rebinding_checks_block_private_metadata_and_tunnel_ranges() {
        for blocked in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.100.100.200",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.5",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "100::1",
            "64:ff9b::169.254.169.254",
            "64:ff9b:1::1",
            "2001::4136:e378:8000:63bf:3fff:fdd2",
            "2001:db8::1",
            "2002:7f00:1::1",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "ff02::1",
        ] {
            let ip: IpAddr = blocked.parse().expect(blocked);
            assert!(is_non_public_ip(ip), "expected non-public rejection for {blocked}");
        }
        for public in ["1.1.1.1", "93.184.216.34", "2606:4700::1", "2606:2800:220:1::1"] {
            let ip: IpAddr = public.parse().expect(public);
            assert!(!is_non_public_ip(ip), "expected public allowance for {public}");
        }

        // Public hostname DNS-rebinding to loopback or metadata is blocked even when
        // allow_explicit_loopback is true.
        let loopback_addr: SocketAddr = "127.0.0.1:443".parse().unwrap();
        let imds_addr: SocketAddr = "169.254.169.254:80".parse().unwrap();
        let public_addr: SocketAddr = "93.184.216.34:443".parse().unwrap();
        assert!(validate_resolved_socket_addrs("rebind.example.com", &[loopback_addr], true).is_err());
        assert!(
            validate_resolved_socket_addrs("rebind.example.com", &[public_addr, imds_addr], true)
                .is_err()
        );
        assert!(validate_resolved_socket_addrs("metadata.goog", &[public_addr], true).is_err());
        assert!(validate_resolved_socket_addrs("example.onion", &[public_addr], true).is_err());
        assert!(validate_resolved_socket_addrs("openface.co", &[], false).is_err());
        assert_eq!(
            validate_resolved_socket_addrs("openface.co", &[public_addr], false).unwrap(),
            vec![public_addr]
        );
        assert_eq!(
            validate_resolved_socket_addrs("localhost", &[loopback_addr], true).unwrap(),
            vec![loopback_addr]
        );
        assert!(validate_resolved_socket_addrs("localhost", &[loopback_addr], false).is_err());
        assert!(validate_resolved_socket_addrs("localhost", &[imds_addr], true).is_err());
    }

    #[tokio::test]
    async fn pinned_tor_aware_client_requires_tor_when_enabled_and_pins_loopback_tests() {
        let resolver = TorSocksResolver::new(None);
        let url = reqwest::Url::parse("https://openface.co/api/v1/stats").unwrap();
        let tor_err = resolver
            .build_pinned_http_client_for_url(
                &url,
                PinnedHttpClientOptions {
                    via_tor: true,
                    allow_explicit_loopback: false,
                    timeout: Duration::from_secs(5),
                    user_agent: None,
                    missing_tor_msg: "tor missing",
                },
                |e| e,
                |e| e,
            )
            .await;
        assert_eq!(tor_err.unwrap_err(), "tor missing");

        let blocked_ip = reqwest::Url::parse("https://169.254.169.254/latest/meta-data").unwrap();
        assert!(
            resolver
                .build_pinned_http_client_for_url(
                    &blocked_ip,
                    PinnedHttpClientOptions {
                        via_tor: false,
                        allow_explicit_loopback: true,
                        timeout: Duration::from_secs(5),
                        user_agent: None,
                        missing_tor_msg: "tor missing",
                    },
                    |e| e,
                    |e| e,
                )
                .await
                .is_err()
        );
    }
}
