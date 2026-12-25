//! Reusable Base Mainnet USDC x402 v2 (`exact` / EIP-3009 `TransferWithAuthorization`)
//! and EIP-681 deposit QR primitives for Regents Cloak (macOS, Windows, Linux).
//!
//! Built directly on top of Cloak's audited EIP-712 / EIP-3009 signing and response codecs
//! in [`crate::surplus`] and duplicate-key-rejecting JSON parsing in [`crate::jcs`] so
//! Boundless, Surplus, Antseed, and future x402 integrations share one signing and validation path.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::colony_crypto::abi_u64_saturating;
use crate::colony_e2e::DEFAULT_BASE_MAINNET_RPCS;
use crate::colony_transport::rpc_eth_call;
use crate::credentials::WalletSigningKey;
use crate::integration_kit::{
    IntegrationHttp, addr_to_word, decode_hex_bytes, decode_hex_fixed, encode_erc20_balance_of,
    encode_hex_0x, evm_selector,
};
use crate::jcs::parse_strict_json_no_dups;
use crate::surplus::{
    SURPLUS_BASE_CHAIN_ID, SURPLUS_BASE_NETWORK, SURPLUS_BASE_USDC, SurplusEip3009Transfer,
    SurplusPaymentResponse, SurplusX402Terms, encode_exact_payment_signature_header,
    sign_eip3009_exact,
};
use crate::vault::is_valid_evm_address;

pub const BASE_MAINNET_CHAIN_ID: u64 = SURPLUS_BASE_CHAIN_ID;
pub const BASE_MAINNET_CAIP2: &str = SURPLUS_BASE_NETWORK;
pub const BASE_MAINNET_USDC_CONTRACT: &str = SURPLUS_BASE_USDC;

/// Caller-supplied bounds for validating an x402 v2 `PAYMENT-REQUIRED` challenge.
#[derive(Debug, Clone)]
pub struct X402ExactPolicy<'a> {
    pub expected_amount_micro_usd: Option<u64>,
    pub min_micro_usd: u64,
    pub max_micro_usd: u64,
    pub expected_pay_to: Option<&'a str>,
    pub require_eip3009: bool,
    pub min_timeout_secs: u64,
    pub max_timeout_secs: u64,
    pub clock_skew_secs: u64,
}

#[derive(Debug, Clone)]
pub struct X402SignedExactPayment {
    pub transfer: SurplusEip3009Transfer,
    pub terms: SurplusX402Terms,
    pub payment_signature_header: Zeroizing<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct X402SettlementInfo {
    pub success: bool,
    pub transaction: Option<String>,
    pub network: Option<String>,
    pub payer: Option<String>,
    pub amount: Option<String>,
}

/// Reusable Cloak EVM wallet entry with optional live Base Mainnet USDC balance (micro-USD).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloakEvmWalletOption {
    pub kind: String,
    pub address: String,
    pub usdc_micro: Option<u64>,
}

pub fn format_thousands_u64(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(bytes.len() + bytes.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Formats exact micro-USD (`1_000_000 = $1.00`) as `$12,345.68` without floating-point drift.
pub fn format_usdc_micro_usd_display(micro: u64) -> String {
    let whole = format_thousands_u64(micro / 1_000_000);
    let frac = format!("{:06}", micro % 1_000_000);
    let digits = frac.trim_end_matches('0').len().max(2);
    format!("${whole}.{}", &frac[..digits])
}

/// Strictly parses a raw decimal USD/USDC string (no float rounding, never truncated) into
/// `$12,345.67`, returning `"—"` when empty or unparseable.
pub fn format_usdc_usd_display(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .trim_start_matches('$')
        .trim_end_matches("USDC")
        .trim_end_matches("USD")
        .trim()
        .replace(',', "");
    if cleaned.is_empty() || matches!(cleaned.as_str(), "—" | "-" | "none" | "null" | "N/A") {
        return "—".into();
    }
    let (neg, body) = match cleaned.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, cleaned.as_str()),
    };
    let (whole_s, frac_s) = match body.split_once('.') {
        Some((w, f)) => (w, f),
        None => (body, ""),
    };
    if whole_s.is_empty()
        || !whole_s.bytes().all(|b| b.is_ascii_digit())
        || !frac_s.bytes().all(|b| b.is_ascii_digit())
    {
        return "—".into();
    }
    let whole_trimmed = whole_s.trim_start_matches('0');
    let whole_norm = if whole_trimmed.is_empty() {
        "0"
    } else {
        whole_trimmed
    };
    let mut grouped = String::with_capacity(whole_norm.len() + whole_norm.len() / 3);
    for (i, ch) in whole_norm.chars().enumerate() {
        if i > 0 && (whole_norm.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let frac_cut = &frac_s[..frac_s.len().min(6)];
    let frac_trim = frac_cut.trim_end_matches('0');
    let frac_out = if frac_trim.len() < 2 {
        let mut padded = frac_trim.to_owned();
        while padded.len() < 2 {
            padded.push('0');
        }
        padded
    } else {
        frac_trim.to_owned()
    };
    let sign = if neg && (whole_norm != "0" || frac_trim.bytes().any(|b| b != b'0')) {
        "-"
    } else {
        ""
    };
    format!("{sign}${grouped}.{frac_out}")
}

/// Reads Base Mainnet USDC (`0x8335…`) `balanceOf(address)` for a small batch of EVM addresses
/// in a single JSON-RPC batch request (falling back across `DEFAULT_BASE_MAINNET_RPCS`).
pub async fn fetch_base_usdc_balances_batch(
    addresses: &[String],
    timeout: Duration,
) -> Vec<Option<u64>> {
    if addresses.is_empty() {
        return Vec::new();
    }
    let mut calls: Vec<(usize, String)> = Vec::with_capacity(addresses.len());
    for (ix, addr) in addresses.iter().enumerate() {
        if let Ok(data) = encode_erc20_balance_of(addr) {
            calls.push((ix, encode_hex_0x(&data)));
        }
    }
    let mut out = vec![None; addresses.len()];
    if calls.is_empty() {
        return out;
    }
    let payload: Vec<Value> = calls
        .iter()
        .map(|(ix, data_hex)| {
            json!({
                "jsonrpc": "2.0",
                "id": *ix,
                "method": "eth_call",
                "params": [{ "to": BASE_MAINNET_USDC_CONTRACT, "data": data_hex }, "latest"]
            })
        })
        .collect();
    let Ok(client) = IntegrationHttp::pinned_dns_direct(
        Some(Duration::from_secs(3).min(timeout)),
        timeout,
        false,
    ) else {
        return out;
    };
    for rpc in DEFAULT_BASE_MAINNET_RPCS {
        let Ok(mut resp) = client.post(*rpc).json(&payload).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = IntegrationHttp::read_bounded(&mut resp, 128 * 1024).await else {
            continue;
        };
        let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let mut any_ok = false;
        for item in items {
            let Some(ix) = item.get("id").and_then(Value::as_u64).map(|n| n as usize) else {
                continue;
            };
            if ix >= out.len() {
                continue;
            }
            if let Some(hex_s) = item.get("result").and_then(Value::as_str)
                && let Ok(raw) = decode_hex_bytes(hex_s)
                && raw.len() >= 32
            {
                out[ix] = Some(abi_u64_saturating(&raw[..32]));
                any_ok = true;
            }
        }
        if any_ok {
            return out;
        }
    }
    out
}

/// Checks Base Mainnet USDC EIP-3009 `authorizationState(address,bytes32)` on-chain to verify
/// whether an authorization nonce has already been consumed or cancelled (`true`) vs unused (`false`).
pub async fn check_base_usdc_authorization_used(
    payer: &str,
    nonce_hex: &str,
) -> Result<bool, String> {
    let mut data = Vec::with_capacity(68);
    data.extend_from_slice(&evm_selector("authorizationState(address,bytes32)"));
    data.extend_from_slice(&addr_to_word(payer, false)?);
    data.extend_from_slice(&decode_hex_fixed::<32>(nonce_hex, "EIP-3009 nonce")?);
    let rpcs: Vec<String> = DEFAULT_BASE_MAINNET_RPCS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let res = rpc_eth_call(&rpcs, BASE_MAINNET_USDC_CONTRACT, &data, "latest").await?;
    if res.len() < 32 {
        return Err("Unexpected Base USDC authorizationState RPC response length.".into());
    }
    Ok(res[..32].iter().any(|&b| b != 0))
}

pub fn unix_now_secs() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "System clock is unavailable.".into())
}

pub fn is_non_zero_evm_address(addr: &str) -> bool {
    is_valid_evm_address(addr)
        && !addr
            .trim()
            .strip_prefix("0x")
            .unwrap_or("")
            .bytes()
            .all(|b| b == b'0')
}

/// Parses a positive decimal USD amount (up to 6 fractional digits) into exact micro-USD
/// without floating-point rounding and enforces inclusive `[min_micro, max_micro]` bounds.
pub fn parse_usdc_decimal_bounded(
    raw: &str,
    min_micro: u64,
    max_micro: u64,
    label: &str,
) -> Result<(u64, String), String> {
    let trimmed = raw.trim().trim_start_matches('$').trim();
    if trimmed.is_empty() {
        return Err(format!(
            "Enter a {label} amount between ${} and ${} USDC.",
            format_usdc_micro_decimal(min_micro),
            format_usdc_micro_decimal(max_micro),
        ));
    }
    let (whole_s, frac_s) = match trimmed.split_once('.') {
        Some((w, f)) => (w, f),
        None => (trimmed, ""),
    };
    if whole_s.is_empty()
        || !whole_s.bytes().all(|b| b.is_ascii_digit())
        || !frac_s.bytes().all(|b| b.is_ascii_digit())
        || frac_s.len() > 6
    {
        return Err(
            "Enter a valid decimal USD amount (up to 6 decimal places, e.g. 5 or 10.50).".into(),
        );
    }
    let whole: u64 = whole_s
        .parse()
        .map_err(|_| "Amount is out of range.".to_owned())?;
    let mut padded = frac_s.to_owned();
    while padded.len() < 6 {
        padded.push('0');
    }
    let frac: u64 = padded
        .parse()
        .map_err(|_| "Fractional USD amount is invalid.".to_owned())?;
    let micro = whole
        .checked_mul(1_000_000)
        .and_then(|v| v.checked_add(frac))
        .ok_or_else(|| "Amount overflowed.".to_owned())?;
    if micro < min_micro || micro > max_micro {
        return Err(format!(
            "{label} must be between ${} and ${} USDC.",
            format_usdc_micro_decimal(min_micro),
            format_usdc_micro_decimal(max_micro),
        ));
    }
    Ok((micro, format_usdc_micro_decimal(micro)))
}

pub fn format_usdc_micro_decimal(micro: u64) -> String {
    let whole = micro / 1_000_000;
    let frac = micro % 1_000_000;
    if frac == 0 {
        return whole.to_string();
    }
    let mut s = format!("{frac:06}");
    while s.ends_with('0') {
        s.pop();
    }
    format!("{whole}.{s}")
}

/// Builds a standard EIP-681 Base Mainnet USDC transfer URI (`ethereum:0x8335…@8453/transfer?...`)
/// for mobile wallet QR scanning (Coinbase Wallet, MetaMask, Rainbow, Rabby).
pub fn build_base_usdc_eip681_uri(
    recipient: &str,
    amount_micro_usd: Option<u64>,
) -> Result<String, String> {
    let addr = recipient.trim();
    if !is_non_zero_evm_address(addr) {
        return Err("Base USDC recipient address is missing or invalid.".into());
    }
    let base = format!(
        "ethereum:{BASE_MAINNET_USDC_CONTRACT}@{BASE_MAINNET_CHAIN_ID}/transfer?address={addr}"
    );
    Ok(match amount_micro_usd.filter(|&a| a > 0) {
        Some(units) => format!("{base}&uint256={units}"),
        None => base,
    })
}

fn header_ci<'a>(headers: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

/// Validates an x402 v2 `PAYMENT-REQUIRED` challenge for Base Mainnet USDC `exact` EIP-3009,
/// rejecting duplicate JSON keys, unexpected assets/recipients, or out-of-policy amounts.
pub fn validate_exact_base_usdc_challenge(
    headers: &BTreeMap<String, String>,
    body: &[u8],
    policy: &X402ExactPolicy<'_>,
) -> Result<SurplusX402Terms, String> {
    if let Some(raw_hdr) =
        header_ci(headers, "payment-required").or_else(|| header_ci(headers, "x-payment-required"))
    {
        let decoded = STANDARD
            .decode(raw_hdr)
            .map_err(|_| "Invalid base64 PAYMENT-REQUIRED header.".to_owned())?;
        let root = parse_strict_json_no_dups(&decoded).map_err(|_| {
            "PAYMENT-REQUIRED JSON contains invalid or duplicate fields.".to_owned()
        })?;
        if root.get("x402Version").and_then(Value::as_u64) != Some(2) {
            return Err("Unsupported x402 version in PAYMENT-REQUIRED (expected v2).".into());
        }
    } else if !body.is_empty() {
        let root = parse_strict_json_no_dups(body)
            .map_err(|_| "402 challenge JSON contains invalid or duplicate fields.".to_owned())?;
        if root.get("x402Version").and_then(Value::as_u64) != Some(2) {
            return Err("Unsupported x402 version in 402 response (expected v2).".into());
        }
    }

    let terms = SurplusX402Terms::parse_challenge(headers, body, false)
        .map_err(|e| format!("x402 payment challenge is invalid: {e}"))?;
    if terms.network != BASE_MAINNET_CAIP2
        || !terms.asset.eq_ignore_ascii_case(BASE_MAINNET_USDC_CONTRACT)
    {
        return Err("x402 challenge did not specify Base Mainnet USDC.".into());
    }
    if terms.amount_micro_usd < policy.min_micro_usd
        || terms.amount_micro_usd > policy.max_micro_usd
    {
        return Err(format!(
            "x402 challenge amount ${} is outside allowed bounds (${}–${}).",
            format_usdc_micro_decimal(terms.amount_micro_usd),
            format_usdc_micro_decimal(policy.min_micro_usd),
            format_usdc_micro_decimal(policy.max_micro_usd),
        ));
    }
    if let Some(expected) = policy.expected_amount_micro_usd
        && terms.amount_micro_usd != expected
    {
        return Err(format!(
            "x402 server quoted ${} instead of approved ${}; refusing to sign.",
            format_usdc_micro_decimal(terms.amount_micro_usd),
            format_usdc_micro_decimal(expected),
        ));
    }
    if let Some(exp_pay_to) = policy.expected_pay_to.filter(|s| !s.trim().is_empty())
        && !terms.pay_to.eq_ignore_ascii_case(exp_pay_to.trim())
    {
        return Err(
            "x402 payTo address did not match the expected recipient; refusing to sign.".into(),
        );
    }
    if policy.require_eip3009
        && let Some(method) = terms
            .accepted_json
            .pointer("/extra/assetTransferMethod")
            .and_then(Value::as_str)
        && method != "eip3009"
    {
        return Err(format!(
            "Unsupported x402 assetTransferMethod '{method}' (expected eip3009)."
        ));
    }
    Ok(terms)
}

/// Signs an EIP-3009 `TransferWithAuthorization` on Base Mainnet USDC with a fresh 32-byte
/// `OsRng` nonce and encodes the v2 `PAYMENT-SIGNATURE` header using Cloak's shared signer.
pub fn sign_exact_base_usdc_payment(
    wallet_key: &WalletSigningKey,
    payer_address: &str,
    terms: SurplusX402Terms,
    policy: &X402ExactPolicy<'_>,
) -> Result<X402SignedExactPayment, String> {
    let payer = payer_address.trim();
    if !is_non_zero_evm_address(payer) {
        return Err("Local Cloak EVM wallet address is invalid.".into());
    }
    let now = unix_now_secs()?;
    let timeout_secs = terms
        .max_timeout_seconds
        .clamp(policy.min_timeout_secs, policy.max_timeout_secs);
    let valid_after = now.saturating_sub(policy.clock_skew_secs);
    let valid_before = now.saturating_add(timeout_secs);
    let mut nonce = [0u8; 32];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| "Could not generate EIP-3009 authorization nonce.".to_owned())?;
    let transfer = SurplusEip3009Transfer {
        from: payer.to_owned(),
        to: terms.pay_to.clone(),
        value_micro_usd: terms.amount_micro_usd,
        valid_after,
        valid_before,
        nonce_hex: format!("0x{}", hex::encode(nonce)),
    };
    let sig_hex = Zeroizing::new(
        sign_eip3009_exact(
            wallet_key,
            &transfer,
            &terms.token_name,
            &terms.token_version,
        )
        .map_err(|e| format!("Could not sign Base USDC EIP-3009 transfer: {e}"))?,
    );
    let payment_signature_header = Zeroizing::new(
        encode_exact_payment_signature_header(&transfer, &sig_hex, &terms)
            .map_err(|e| format!("Could not encode x402 PAYMENT-SIGNATURE header: {e}"))?,
    );
    Ok(X402SignedExactPayment {
        transfer,
        terms,
        payment_signature_header,
    })
}

/// Parses an x402 v2 `PAYMENT-RESPONSE` header (falling back to JSON response fields).
pub fn parse_x402_settlement_response(
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> X402SettlementInfo {
    let from_hdr = SurplusPaymentResponse::parse_headers(headers);
    let parsed = serde_json::from_slice::<Value>(body).ok();
    let data = parsed
        .as_ref()
        .and_then(|v| v.get("data"))
        .or(parsed.as_ref());
    let str_field = |k: &str| {
        data.and_then(|d| d.get(k))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    X402SettlementInfo {
        success: from_hdr.as_ref().map_or(true, |h| h.success),
        transaction: str_field("transaction")
            .or_else(|| from_hdr.as_ref().and_then(|h| h.transaction.clone())),
        network: str_field("network").or_else(|| from_hdr.as_ref().and_then(|h| h.network.clone())),
        payer: str_field("payer").or_else(|| from_hdr.as_ref().and_then(|h| h.payer.clone())),
        amount: str_field("topped_up_usd")
            .or_else(|| from_hdr.as_ref().and_then(|h| h.amount.clone())),
    }
}
