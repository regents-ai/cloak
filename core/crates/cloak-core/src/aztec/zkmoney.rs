//! Verified `zk.money` v6 + Oxide protocol constants, tag/ENS codec, strict CBOR link
//! inspection/encoding, funding cap quotes, and Tor-enforced L1 `eth_call` verification.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::aztec::action_graph::AztecNetwork;
use crate::credentials::keccak256;
use crate::taskmarket_tempo::{
    TorSocksResolver, is_always_blocked_metadata_host, is_non_public_ip,
};
use crate::work_http::build_strict_loopback_client;

const MAX_FRAGMENT_CHARS: usize = 2_048;
const MAX_CBOR_BYTES: usize = 1_536;
const MAX_CBOR_ITEMS: usize = 32;
const MAX_RPC_RESPONSE_BYTES: usize = 1 << 20;
const RPC_TIMEOUT: Duration = Duration::from_secs(20);

/// Pinned `zk.money` v6 + Oxide L1/L2 constants (`prod-v6` / Aztec `6.0.0`).
pub struct ZkMoneyProfile;

impl ZkMoneyProfile {
    pub const PROFILE_ID: &'static str = "prod-v6";
    pub const PROFILE_VERSION: &'static str = "0.33.0";
    pub const L1_CHAIN_ID: u64 = 1;
    pub const ROLLUP_VERSION: u64 = 2_070_860_440;
    pub const ENS_DOMAIN: &'static str = "zk.money";
    pub const TESTNET_ENS_DOMAIN: &'static str = "oxidestaging.eth";
    pub const EXPECTED_ENS_NODE_HEX: &'static str =
        "0xf605999a299a7229da9f2a3c65acf5cb829ae965cfe467f053e1b97c50b0eec2";
    pub const PAYLINK_DOMAIN: &'static str = "https://wallet.zk.money";
    pub const DEFAULT_MAINNET_L1_RPC_URL: &'static str = "https://ethereum-rpc.publicnode.com";
    pub const PROFILE_URL: &'static str = "https://cdn.zk.money/profiles/v6/current.json";
    pub const OXIDE_MANIFEST_URL: &'static str =
        "https://cdn.zk.money/manifest/v6/v6-prod/releases.json";
    pub const ENCLAVE_URL: &'static str = "https://flt-v6.v6-prod.oxide.zk.money/rpc";

    pub const TEE_REGISTRY: &'static str = "0x8b705c3519169f29850d156574ec377b686bd9cd";
    pub const NITRO_VALIDATOR: &'static str = "0x13114c5c847a414d20755dbc2ecbe00cc98039df";
    pub const EXPECTED_PCR0_HEX: &'static str = "4d28e5b10f51d67b1383f1cf738b567fe9e19efa6043d8470a5dad299d2e30c9e76e7493c0df7bb5e9c2cc2156348b73";
    pub const NAME_REGISTRY: &'static str = "0xa9863b8f573d62377d8987ccb9af6e0000f99d14a";
    pub const ACCOUNT_METADATA_REGISTRY: &'static str =
        "0xda79bae4485c40291363d885aae5b543d2d0efa9";
    pub const REGISTRATION_CONTROLLER: &'static str = "0xf456283cb012617053cb6d5ba699b1fac7152eab";
    pub const SIPA_RESOLVER: &'static str = "0x97b4f759e24343b208ddc0cce11eca4114f9d1e2";

    pub const DAI_L1_ADDRESS: &'static str = "0x6b175474e89094c44da98b954eedeac495271d0f";
    pub const DAI_PORTAL_ADDRESS: &'static str = "0xCB99C58Fe81Ae6b2cB4835e46F7b703745879042";
    pub const DAI_L2_ADDRESS: &'static str =
        "0x11d2bed21a36289fd6f6a6af93a546b5be7115caf957f0f700f42d56e25fe0a3";
    pub const USDC_L1_ADDRESS: &'static str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
    pub const USDT_L1_ADDRESS: &'static str = "0xdac17f958d2ee523a2206206994597c13d831ec7";
    pub const SWAP_ESCROW_FACTORY: &'static str = "0x8f4105a55c457d796adab90d5d9e649861e81625";
    pub const CURVE_THREE_POOL: &'static str = "0xbebc44782c7db0a1a60cb6fe97d0b483032ff1c7";

    pub const EARLY_LAUNCH_CAP_USD: u64 = 2_500;
    pub const PUBLIC_TX_LIMIT_USD: u64 = 5_000;
    pub const MAX_TAG_LENGTH: usize = 31;

    pub fn expected_pcr0_hash_hex() -> String {
        let raw = hex::decode(Self::EXPECTED_PCR0_HEX).unwrap_or_default();
        format!("0x{}", hex::encode(keccak256(&raw)))
    }
}

fn selector_hex(sig: &str) -> String {
    hex::encode(&keccak256(sig.as_bytes())[..4])
}

/// Normalizes a `yourname.zk.money` handle to its bare lowercase label (1..=31 chars).
pub fn normalize_zkmoney_tag(input: &str, domain: &str) -> Option<String> {
    let mut tag = input.trim().trim_start_matches('@').to_ascii_lowercase();
    let domain_suffix = format!(".{}", domain.to_ascii_lowercase());
    for suffix in [domain_suffix.as_str(), ".zk.money", ".oxidestaging.eth"] {
        if let Some(stripped) = tag.strip_suffix(suffix) {
            tag = stripped.to_owned();
            break;
        }
    }
    if tag.is_empty() || tag.len() > ZkMoneyProfile::MAX_TAG_LENGTH {
        return None;
    }
    if tag.starts_with('-') || tag.ends_with('-') || tag.contains("--") {
        return None;
    }
    if !tag
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    Some(tag)
}

pub fn display_zkmoney_handle(bare_tag: &str, domain: &str) -> String {
    format!("{bare_tag}.{domain}")
}

/// Computes standard ENS `namehash` (`Keccak-256`).
pub fn ens_namehash(fqdn: &str) -> [u8; 32] {
    let mut node = [0u8; 32];
    let trimmed = fqdn.trim().trim_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() {
        return node;
    }
    for label in trimmed.rsplit('.') {
        if label.is_empty() {
            continue;
        }
        let label_hash = keccak256(label.as_bytes());
        let mut buf = [0u8; 64];
        buf[..32].copy_from_slice(&node);
        buf[32..].copy_from_slice(&label_hash);
        node = keccak256(&buf);
    }
    node
}

pub fn compose_wire_namehash(bare_tag: &str, domain: &str) -> Option<[u8; 32]> {
    let norm = normalize_zkmoney_tag(bare_tag, domain)?;
    Some(ens_namehash(&display_zkmoney_handle(&norm, domain)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkMoneyPaymentRequest {
    pub format: u8,
    pub request_id_hex: String,
    pub requester_tag: String,
    pub amount_atomic: String,
    pub token_symbol: Option<String>,
    pub token_decimals: u8,
    pub token_address: Option<String>,
    pub requester_address: Option<String>,
    pub sipa_address: Option<String>,
    pub sanitized_note: Option<String>,
    pub expires_at_unix_ms: Option<i64>,
    pub network_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkMoneyPaylinkInspection {
    pub paylink_type: String,
    pub class_id_hex: String,
    pub chain_id: u64,
    pub rollup_version: u64,
    pub fallback_key_hash_hex: String,
    pub has_escrow_tag_secret: bool,
    pub has_terms: bool,
    pub has_seed: bool,
    pub rollup_matches_v6: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ZkMoneyInspectedLink {
    PaymentRequest(ZkMoneyPaymentRequest),
    Paylink(ZkMoneyPaylinkInspection),
}

pub fn sanitize_zkmoney_note(raw: Option<&str>) -> Option<String> {
    let s = raw?;
    let cleaned: String = s
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(160).collect())
}

pub fn is_target_network_compatible(link_network: &str, active_network: &str) -> bool {
    let l = link_network.trim().to_ascii_lowercase();
    let a = active_network.trim().to_ascii_lowercase();
    match (l.as_str(), a.as_str()) {
        ("mainnet" | "prod-v6" | "aztec-mainnet", "mainnet" | "aztec-mainnet") => true,
        ("testnet" | "aztec-testnet" | "devnet", "testnet" | "aztec-testnet") => true,
        ("sandbox" | "aztec-sandbox" | "local", "sandbox" | "aztec-sandbox") => true,
        _ => l == a,
    }
}

pub fn is_handle_send_compatible(handle_domain: &str, active_network: &str) -> bool {
    let d = handle_domain.trim().to_ascii_lowercase();
    let a = active_network.trim().to_ascii_lowercase();
    match a.as_str() {
        "mainnet" | "aztec-mainnet" => d == ZkMoneyProfile::ENS_DOMAIN,
        "testnet" | "aztec-testnet" => d == ZkMoneyProfile::TESTNET_ENS_DOMAIN,
        "sandbox" | "aztec-sandbox" => true,
        _ => false,
    }
}

/// Inspects a `wallet.zk.money/request#...` or `wallet.zk.money/paylink#...` URL offline.
pub fn inspect_zkmoney_url(raw_url: &str) -> Option<ZkMoneyInspectedLink> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_FRAGMENT_CHARS + 128 {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host != "wallet.zk.money" && host != "zk.money" {
        return None;
    }
    let fragment = parsed.fragment()?;
    if fragment.is_empty() || fragment.len() > MAX_FRAGMENT_CHARS {
        return None;
    }
    let path = parsed.path().trim_end_matches('/');
    if path == "/request" {
        decode_request_fragment(fragment).map(ZkMoneyInspectedLink::PaymentRequest)
    } else if path == "/paylink" || path == "/claim" {
        decode_paylink_fragment(fragment).map(ZkMoneyInspectedLink::Paylink)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
enum CborVal {
    Uint(u64),
    Bytes(Vec<u8>),
    Text(String),
}

fn read_cbor_uint(data: &[u8], idx: &mut usize, addl: u8) -> Option<u64> {
    match addl {
        0..=23 => Some(addl as u64),
        24 => {
            let b = *data.get(*idx)?;
            *idx += 1;
            Some(b as u64)
        }
        25 => {
            let s = data.get(*idx..*idx + 2)?;
            *idx += 2;
            Some(u16::from_be_bytes([s[0], s[1]]) as u64)
        }
        26 => {
            let s = data.get(*idx..*idx + 4)?;
            *idx += 4;
            Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as u64)
        }
        27 => {
            let s = data.get(*idx..*idx + 8)?;
            *idx += 8;
            Some(u64::from_be_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        }
        _ => None,
    }
}

fn read_cbor_val(data: &[u8], idx: &mut usize) -> Option<CborVal> {
    let head = *data.get(*idx)?;
    *idx += 1;
    let major = head >> 5;
    let addl = head & 0x1f;
    let arg = read_cbor_uint(data, idx, addl)?;
    match major {
        0 => Some(CborVal::Uint(arg)),
        2 => {
            let len = usize::try_from(arg).ok()?;
            let end = idx.checked_add(len)?;
            let slice = data.get(*idx..end)?;
            *idx = end;
            Some(CborVal::Bytes(slice.to_vec()))
        }
        3 => {
            let len = usize::try_from(arg).ok()?;
            let end = idx.checked_add(len)?;
            let slice = data.get(*idx..end)?;
            *idx = end;
            let text = String::from_utf8(slice.to_vec()).ok()?;
            Some(CborVal::Text(text))
        }
        _ => None,
    }
}

fn decode_cbor_int_map(data: &[u8]) -> Option<Vec<(u64, CborVal)>> {
    if data.is_empty() || data.len() > MAX_CBOR_BYTES {
        return None;
    }
    let mut idx = 0usize;
    let head = *data.get(idx)?;
    idx += 1;
    if (head >> 5) != 5 {
        return None;
    }
    let count = usize::try_from(read_cbor_uint(data, &mut idx, head & 0x1f)?).ok()?;
    if count > MAX_CBOR_ITEMS {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let CborVal::Uint(k) = read_cbor_val(data, &mut idx)? else {
            return None;
        };
        if out.iter().any(|(prev, _)| *prev == k) {
            return None;
        }
        let v = read_cbor_val(data, &mut idx)?;
        out.push((k, v));
    }
    if idx != data.len() {
        return None;
    }
    Some(out)
}

fn write_cbor_head(out: &mut Vec<u8>, major: u8, val: u64) {
    let m = major << 5;
    if val <= 23 {
        out.push(m | (val as u8));
    } else if val <= u8::MAX as u64 {
        out.push(m | 24);
        out.push(val as u8);
    } else if val <= u16::MAX as u64 {
        out.push(m | 25);
        out.extend_from_slice(&(val as u16).to_be_bytes());
    } else if val <= u32::MAX as u64 {
        out.push(m | 26);
        out.extend_from_slice(&(val as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend_from_slice(&val.to_be_bytes());
    }
}

fn encode_cbor_int_map(entries: &[(u64, CborVal)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    write_cbor_head(&mut out, 5, entries.len() as u64);
    for (k, v) in entries {
        write_cbor_head(&mut out, 0, *k);
        match v {
            CborVal::Uint(u) => write_cbor_head(&mut out, 0, *u),
            CborVal::Bytes(b) => {
                write_cbor_head(&mut out, 2, b.len() as u64);
                out.extend_from_slice(b);
            }
            CborVal::Text(t) => {
                write_cbor_head(&mut out, 3, t.len() as u64);
                out.extend_from_slice(t.as_bytes());
            }
        }
    }
    out
}

fn cbor_uint(map: &[(u64, CborVal)], key: u64) -> Option<u64> {
    map.iter().find_map(|(k, v)| match (*k == key, v) {
        (true, CborVal::Uint(u)) => Some(*u),
        _ => None,
    })
}

fn cbor_bytes<'a>(map: &'a [(u64, CborVal)], key: u64) -> Option<&'a [u8]> {
    map.iter().find_map(|(k, v)| match (*k == key, v) {
        (true, CborVal::Bytes(b)) => Some(b.as_slice()),
        _ => None,
    })
}

fn cbor_text<'a>(map: &'a [(u64, CborVal)], key: u64) -> Option<&'a str> {
    map.iter().find_map(|(k, v)| match (*k == key, v) {
        (true, CborVal::Text(t)) => Some(t.as_str()),
        _ => None,
    })
}

fn be_bytes_to_u128_decimal(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > 16 {
        return None;
    }
    let mut padded = [0u8; 16];
    padded[16 - bytes.len()..].copy_from_slice(bytes);
    Some(u128::from_be_bytes(padded).to_string())
}

fn u256_be_slice_to_decimal(bytes: &[u8]) -> Option<String> {
    let first_nz = bytes.iter().position(|&b| b != 0);
    let Some(start) = first_nz else {
        return Some("0".into());
    };
    let sig = &bytes[start..];
    if sig.len() <= 16 {
        return be_bytes_to_u128_decimal(sig);
    }
    // Base-10 conversion for >128-bit uint256 values.
    let mut digits = vec![0u8];
    for &byte in sig {
        let mut carry = byte as u32;
        for d in &mut digits {
            let val = (*d as u32) * 256 + carry;
            *d = (val % 10) as u8;
            carry = val / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    Some(
        digits
            .into_iter()
            .rev()
            .map(|d| (b'0' + d) as char)
            .collect(),
    )
}

pub fn decode_request_fragment(fragment: &str) -> Option<ZkMoneyPaymentRequest> {
    let raw = B64URL.decode(fragment.trim().trim_end_matches('=')).ok()?;
    let map = decode_cbor_int_map(&raw)?;
    let fmt = u8::try_from(cbor_uint(&map, 0)?).ok()?;
    if !(1..=3).contains(&fmt) {
        return None;
    }
    let req_id = cbor_bytes(&map, 1)?;
    if req_id.len() != 16 && req_id.len() != 32 {
        return None;
    }
    let requester_tag = normalize_zkmoney_tag(cbor_text(&map, 2)?, ZkMoneyProfile::ENS_DOMAIN)?;
    let amount_atomic = match map.iter().find(|(k, _)| *k == 3)?.1 {
        CborVal::Uint(u) => u.to_string(),
        CborVal::Bytes(ref b) => be_bytes_to_u128_decimal(b)?,
        CborVal::Text(ref t) => t.trim().parse::<u128>().ok()?.to_string(),
    };
    let token_symbol = cbor_text(&map, 4).map(|s| s.trim().to_owned());
    let token_decimals = cbor_uint(&map, 5)
        .and_then(|d| u8::try_from(d).ok())
        .filter(|&d| d <= 36)
        .unwrap_or(18);
    let token_address = cbor_bytes(&map, 6)
        .filter(|b| b.len() == 32)
        .map(|b| format!("0x{}", hex::encode(b)));
    let sanitized_note = sanitize_zkmoney_note(cbor_text(&map, 7));
    let expires_at_unix_ms = cbor_uint(&map, 8).and_then(|u| i64::try_from(u).ok());
    let sipa_address = cbor_bytes(&map, 9)
        .filter(|b| b.len() == 32)
        .map(|b| format!("0x{}", hex::encode(b)));
    let network_id = cbor_text(&map, 10)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 32)
        .unwrap_or_else(|| "mainnet".into());
    let requester_address = cbor_bytes(&map, 11)
        .filter(|b| b.len() == 32)
        .map(|b| format!("0x{}", hex::encode(b)));
    Some(ZkMoneyPaymentRequest {
        format: fmt,
        request_id_hex: format!("0x{}", hex::encode(req_id)),
        requester_tag,
        amount_atomic,
        token_symbol,
        token_decimals,
        token_address,
        requester_address,
        sipa_address,
        sanitized_note,
        expires_at_unix_ms,
        network_id,
    })
}

pub fn encode_v3_request_link(
    requester_tag: &str,
    amount_atomic: u128,
    token_symbol: &str,
    token_decimals: u8,
    note: Option<&str>,
    network_id: &str,
    requester_address_hex: Option<&str>,
    expires_at_unix_ms: Option<i64>,
) -> Option<String> {
    let bare = normalize_zkmoney_tag(requester_tag, ZkMoneyProfile::ENS_DOMAIN)?;
    if amount_atomic == 0 || token_decimals > 36 {
        return None;
    }
    let req_id = uuid::Uuid::new_v4().as_bytes().to_vec();
    let mut entries: Vec<(u64, CborVal)> = vec![
        (0, CborVal::Uint(3)),
        (1, CborVal::Bytes(req_id)),
        (2, CborVal::Text(bare)),
        (3, CborVal::Bytes(amount_atomic.to_be_bytes().to_vec())),
        (4, CborVal::Text(token_symbol.trim().to_owned())),
        (5, CborVal::Uint(token_decimals as u64)),
    ];
    if let Some(clean_note) = sanitize_zkmoney_note(note) {
        entries.push((7, CborVal::Text(clean_note)));
    }
    if let Some(exp) = expires_at_unix_ms.filter(|&v| v > 0) {
        entries.push((8, CborVal::Uint(exp as u64)));
    }
    let net = network_id.trim().to_ascii_lowercase();
    if !net.is_empty() && net.len() <= 32 {
        entries.push((10, CborVal::Text(net.clone())));
    }
    if let Some(addr_hex) = requester_address_hex {
        let raw = hex::decode(addr_hex.trim().trim_start_matches("0x")).ok()?;
        if raw.len() == 32 && net != "mainnet" {
            entries.push((11, CborVal::Bytes(raw)));
        }
    }
    let encoded = B64URL.encode(encode_cbor_int_map(&entries));
    Some(format!(
        "{}/request#{encoded}",
        ZkMoneyProfile::PAYLINK_DOMAIN
    ))
}

pub fn decode_paylink_fragment(fragment: &str) -> Option<ZkMoneyPaylinkInspection> {
    let raw = B64URL.decode(fragment.trim().trim_end_matches('=')).ok()?;
    let map = decode_cbor_int_map(&raw)?;
    let paylink_type = match cbor_uint(&map, 0).unwrap_or(1) {
        1 => "standard",
        2 => "escrow",
        _ => "custom",
    }
    .to_owned();
    let class_id = cbor_bytes(&map, 1).filter(|b| b.len() == 32)?;
    let chain_id = cbor_uint(&map, 2).unwrap_or(ZkMoneyProfile::L1_CHAIN_ID);
    let rollup_version = cbor_uint(&map, 3).unwrap_or(0);
    let fallback_hash = cbor_bytes(&map, 4).filter(|b| b.len() == 32)?;
    Some(ZkMoneyPaylinkInspection {
        paylink_type,
        class_id_hex: format!("0x{}", hex::encode(class_id)),
        chain_id,
        rollup_version,
        fallback_key_hash_hex: format!("0x{}", hex::encode(fallback_hash)),
        has_escrow_tag_secret: cbor_bytes(&map, 5).is_some_and(|b| !b.is_empty()),
        has_terms: cbor_bytes(&map, 6).is_some() || cbor_text(&map, 6).is_some(),
        has_seed: cbor_bytes(&map, 7).is_some_and(|b| !b.is_empty()),
        rollup_matches_v6: rollup_version == ZkMoneyProfile::ROLLUP_VERSION,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ZkMoneyFundingAsset {
    Dai,
    Usdc,
    Usdt,
}

impl ZkMoneyFundingAsset {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "DAI" => Some(Self::Dai),
            "USDC" => Some(Self::Usdc),
            "USDT" => Some(Self::Usdt),
            _ => None,
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Dai => "DAI",
            Self::Usdc => "USDC",
            Self::Usdt => "USDT",
        }
    }

    pub const fn decimals(self) -> u8 {
        match self {
            Self::Dai => 18,
            Self::Usdc | Self::Usdt => 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkMoneyFundingQuote {
    pub asset: ZkMoneyFundingAsset,
    pub amount_atomic: String,
    pub within_early_launch_cap: bool,
    pub within_policy_limit: bool,
    pub within_portal_cap: Option<bool>,
    pub disclosure: String,
}

impl ZkMoneyFundingQuote {
    pub fn evaluate(
        asset: ZkMoneyFundingAsset,
        amount_decimal: &str,
        portal_tx_cap_atomic: Option<&str>,
    ) -> Result<Self, String> {
        let trimmed = amount_decimal.trim();
        let (whole_str, frac_str) = match trimmed.split_once('.') {
            Some((w, f)) => (w, f),
            None => (trimmed, ""),
        };
        if whole_str.is_empty()
            || !whole_str.bytes().all(|b| b.is_ascii_digit())
            || !frac_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("Enter a positive decimal funding amount.".into());
        }
        let decimals = asset.decimals() as usize;
        if frac_str.len() > decimals {
            return Err(format!(
                "{} supports at most {decimals} decimal places.",
                asset.symbol()
            ));
        }
        let scale = 10u128.pow(asset.decimals() as u32);
        let whole = whole_str
            .parse::<u128>()
            .map_err(|_| "Funding amount is too large.".to_owned())?;
        let padded_frac = format!("{frac_str:0<decimals$}");
        let frac = if decimals == 0 {
            0
        } else {
            padded_frac
                .parse::<u128>()
                .map_err(|_| "Invalid fractional funding amount.".to_owned())?
        };
        let atomic = whole
            .checked_mul(scale)
            .and_then(|w| w.checked_add(frac))
            .ok_or_else(|| "Funding amount overflowed.".to_owned())?;
        if atomic == 0 {
            return Err("Funding amount must be greater than zero.".into());
        }
        let early_cap = (ZkMoneyProfile::EARLY_LAUNCH_CAP_USD as u128) * scale;
        let policy_cap = (ZkMoneyProfile::PUBLIC_TX_LIMIT_USD as u128) * scale;
        let within_early = atomic <= early_cap;
        let within_policy = atomic <= policy_cap;
        let within_portal = portal_tx_cap_atomic
            .and_then(|c| c.trim().parse::<u128>().ok())
            .map(|cap_dai_wei| {
                let as_dai_wei = if asset == ZkMoneyFundingAsset::Dai {
                    atomic
                } else {
                    atomic.saturating_mul(10u128.pow(12))
                };
                as_dai_wei <= cap_dai_wei
            });
        let swap_note = if asset == ZkMoneyFundingAsset::Dai {
            format!(
                "DAI enters the Oxide DAI portal ({}) as private Oxide DAI (OXDAI) notes on Aztec v6.",
                ZkMoneyProfile::DAI_PORTAL_ADDRESS
            )
        } else {
            format!(
                "{} is swapped to private Oxide DAI (OXDAI) on Ethereum via Oxide SwapEscrowFactory + Curve 3Pool before entering Aztec.",
                asset.symbol()
            )
        };
        let cap_note = if within_early {
            format!(
                "Within the ${} early-launch guidance cap.",
                ZkMoneyProfile::EARLY_LAUNCH_CAP_USD
            )
        } else {
            format!(
                "Exceeds the ${} early-launch guidance cap (hard policy ceiling ${}).",
                ZkMoneyProfile::EARLY_LAUNCH_CAP_USD,
                ZkMoneyProfile::PUBLIC_TX_LIMIT_USD
            )
        };
        Ok(Self {
            asset,
            amount_atomic: atomic.to_string(),
            within_early_launch_cap: within_early,
            within_policy_limit: within_policy,
            within_portal_cap: within_portal,
            disclosure: format!(
                "{swap_note} {cap_note} Oxide AWS Nitro Enclave independently verifies balance invariants alongside Aztec ZK proofs."
            ),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum ZkMoneyHandleLookup {
    Available {
        bare_tag: String,
        handle: String,
        name_hash_hex: String,
    },
    ClaimedUnregistered {
        bare_tag: String,
        handle: String,
        l1_oxide_account: String,
        name_hash_hex: String,
    },
    Resolved {
        bare_tag: String,
        handle: String,
        l1_oxide_account: String,
        l2_address: String,
        rollup_version: u64,
        has_sipa_stealth_key: bool,
        is_current_rollup: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZkMoneyOxideVerification {
    pub verified_at_unix: i64,
    pub pcr0_matches_on_chain: bool,
    pub on_chain_pcr0_hash_hex: String,
    pub expected_pcr0_hash_hex: String,
    pub portal_rollup_version: Option<u64>,
    pub portal_tx_cap_atomic: Option<String>,
    pub portal_available_atomic: Option<String>,
    pub portal_global_limit_atomic: Option<String>,
}

fn validate_l1_rpc_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|e| format!("Invalid L1 RPC URL: {e}"))?;
    if url.scheme() != "https" {
        return Err("L1 RPC URL must use HTTPS.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("L1 RPC URL must not embed credentials.".into());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "L1 RPC URL missing host.".to_owned())?;
    if is_always_blocked_metadata_host(host) || host.eq_ignore_ascii_case("localhost") {
        return Err(format!("Blocked L1 RPC host '{host}'."));
    }
    Ok(url)
}

async fn eth_call_via_tor(
    tor: &TorSocksResolver,
    rpc_url: &Url,
    to: &str,
    calldata_hex: &str,
) -> Result<Vec<u8>, String> {
    let client = tor.build_http_client(
        true,
        RPC_TIMEOUT,
        Some("RegentsCloak-Aztec/0.12"),
        "Private Funds Tor circuit is required for zk.money L1 lookups (clearnet fallback blocked).",
        |e| e,
        |e| format!("Could not initialize Tor HTTP client: {e}"),
    )?;
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_call",
        "params": [{ "to": to, "data": calldata_hex }, "latest"],
    });
    let resp = client
        .post(rpc_url.as_str())
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Tor L1 eth_call failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("L1 RPC returned HTTP {}.", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed reading L1 RPC body: {e}"))?;
    if bytes.len() > MAX_RPC_RESPONSE_BYTES {
        return Err("L1 RPC response exceeded 1 MiB safety limit.".into());
    }
    let parsed: Value =
        serde_json::from_slice(&bytes).map_err(|_| "L1 RPC returned invalid JSON.".to_owned())?;
    if let Some(msg) = parsed
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
    {
        return Err(format!("L1 RPC error: {msg}"));
    }
    let hex_str = parsed
        .get("result")
        .and_then(Value::as_str)
        .ok_or_else(|| "L1 RPC missing result hex.".to_owned())?;
    hex::decode(hex_str.trim().trim_start_matches("0x"))
        .map_err(|_| "L1 RPC returned invalid hex result.".to_owned())
}

/// Resolves a `yourname.zk.money` handle on Ethereum L1 strictly over Tor.
pub async fn resolve_zkmoney_handle_tor(
    tor: &TorSocksResolver,
    raw_handle: &str,
    rpc_url_opt: Option<&str>,
) -> Result<ZkMoneyHandleLookup, String> {
    let bare = normalize_zkmoney_tag(raw_handle, ZkMoneyProfile::ENS_DOMAIN).ok_or_else(|| {
        "Handle must be 1–31 lowercase letters, digits, or single hyphens.".to_owned()
    })?;
    let handle = display_zkmoney_handle(&bare, ZkMoneyProfile::ENS_DOMAIN);
    let node = ens_namehash(&handle);
    let name_hash_hex = format!("0x{}", hex::encode(node));
    let rpc_url =
        validate_l1_rpc_url(rpc_url_opt.unwrap_or(ZkMoneyProfile::DEFAULT_MAINNET_L1_RPC_URL))?;
    let sel_owner = selector_hex("ownerOf(bytes32)");
    let owner_call = format!("0x{sel_owner}{}", hex::encode(node));
    let owner_raw = eth_call_via_tor(tor, &rpc_url, ZkMoneyProfile::NAME_REGISTRY, &owner_call)
        .await
        .unwrap_or_default();
    if owner_raw.len() < 32 || owner_raw[12..32].iter().all(|&b| b == 0) {
        return Ok(ZkMoneyHandleLookup::Available {
            bare_tag: bare,
            handle,
            name_hash_hex,
        });
    }
    let owner_hex = format!("0x{}", hex::encode(&owner_raw[12..32]));
    let padded_owner = format!("{:0>64}", hex::encode(&owner_raw[12..32]));
    let sel_record = selector_hex("getUserRecord(address)");
    let rec_call = format!("0x{sel_record}{padded_owner}");
    let rec_raw = match eth_call_via_tor(
        tor,
        &rpc_url,
        ZkMoneyProfile::ACCOUNT_METADATA_REGISTRY,
        &rec_call,
    )
    .await
    {
        Ok(b) if b.len() >= 160 && !b[..32].iter().all(|&x| x == 0) => b,
        _ => {
            return Ok(ZkMoneyHandleLookup::ClaimedUnregistered {
                bare_tag: bare,
                handle,
                l1_oxide_account: owner_hex,
                name_hash_hex,
            });
        }
    };
    let l2_address = format!("0x{}", hex::encode(&rec_raw[..32]));
    let rollup_version = u256_be_slice_to_decimal(&rec_raw[32..64])
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let has_sipa_stealth_key = !rec_raw[64..96].iter().all(|&b| b == 0);
    Ok(ZkMoneyHandleLookup::Resolved {
        bare_tag: bare,
        handle,
        l1_oxide_account: owner_hex,
        l2_address,
        rollup_version,
        has_sipa_stealth_key,
        is_current_rollup: rollup_version == ZkMoneyProfile::ROLLUP_VERSION,
    })
}

/// Verifies Oxide AWS Nitro Enclave `TeeRegistry.PCR0_HASH()` and DAI portal capacity over Tor.
pub async fn verify_oxide_enclave_and_portal_tor(
    tor: &TorSocksResolver,
    rpc_url_opt: Option<&str>,
) -> Result<ZkMoneyOxideVerification, String> {
    let rpc_url =
        validate_l1_rpc_url(rpc_url_opt.unwrap_or(ZkMoneyProfile::DEFAULT_MAINNET_L1_RPC_URL))?;
    let pcr_raw = eth_call_via_tor(
        tor,
        &rpc_url,
        ZkMoneyProfile::TEE_REGISTRY,
        &format!("0x{}", selector_hex("PCR0_HASH()")),
    )
    .await?;
    if pcr_raw.len() < 32 {
        return Err("Oxide TeeRegistry returned truncated PCR0_HASH().".into());
    }
    let on_chain = format!("0x{}", hex::encode(&pcr_raw[..32]));
    let expected = ZkMoneyProfile::expected_pcr0_hash_hex();
    let read_u256 = |sig: &str| {
        let call = format!("0x{}", selector_hex(sig));
        let url = rpc_url.clone();
        async move {
            eth_call_via_tor(tor, &url, ZkMoneyProfile::DAI_PORTAL_ADDRESS, &call)
                .await
                .ok()
                .filter(|b| b.len() >= 32)
                .and_then(|b| u256_be_slice_to_decimal(&b[..32]))
        }
    };
    let portal_rollup_version = read_u256("rollupVersion()")
        .await
        .and_then(|s| s.parse::<u64>().ok());
    let portal_tx_cap_atomic = read_u256("txAmountCap()").await;
    let portal_available_atomic = read_u256("currentAvailable()").await;
    let portal_global_limit_atomic = read_u256("globalLimit()").await;
    Ok(ZkMoneyOxideVerification {
        verified_at_unix: Utc::now().timestamp(),
        pcr0_matches_on_chain: on_chain.eq_ignore_ascii_case(&expected),
        on_chain_pcr0_hash_hex: on_chain,
        expected_pcr0_hash_hex: expected,
        portal_rollup_version,
        portal_tx_cap_atomic,
        portal_available_atomic,
        portal_global_limit_atomic,
    })
}

const MAX_AZTEC_BROKER_BODY_BYTES: usize = 4 * 1024 * 1024;
const BLOCKED_BROKER_HEADERS: &[&str] = &[
    "host",
    "cookie",
    "authorization",
    "proxy-authorization",
    "proxy-connection",
    "x-forwarded-for",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecBrokerHttpOutcome {
    pub status: u16,
    pub body_base64: String,
    pub sha256_hex: String,
}

/// Executes a host-proxied `broker_http` request for the zero-network `cloak-aztec-helper`.
/// - `aztec-testnet`: HTTPS public host ONLY, strictly routed via Private Funds Tor (no clearnet).
/// - `aztec-sandbox`: permits `http://127.0.0.1:<port>` loopback ONLY (no external clearnet).
/// - Refuses all 3xx redirects, embedded URL credentials, metadata/private IPs, and forbidden headers.
pub async fn execute_aztec_broker_http(
    tor: Option<&TorSocksResolver>,
    network: AztecNetwork,
    role: &str,
    method: &str,
    raw_url: &str,
    headers: &BTreeMap<String, String>,
    body_base64: Option<&str>,
) -> Result<AztecBrokerHttpOutcome, String> {
    if !matches!(
        role,
        "aztec_sync" | "aztec_submit" | "aztec_fpc" | "aztec_l1_read" | "aztec_l1_submit"
    ) {
        return Err(format!("Unsupported Aztec broker role '{role}'."));
    }
    let http_method = match method.trim().to_ascii_uppercase().as_str() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        other => return Err(format!("Unsupported Aztec broker HTTP method '{other}'.")),
    };
    let parsed = Url::parse(raw_url.trim()).map_err(|e| format!("Invalid broker URL: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Broker URL must not contain embedded credentials.".into());
    }
    let raw_host = parsed
        .host_str()
        .ok_or_else(|| "Broker URL missing host.".to_owned())?;
    let host = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let is_loopback = parsed.scheme() == "http" && host == "127.0.0.1";
    let client = if is_loopback && network == AztecNetwork::Sandbox {
        build_strict_loopback_client(Some(Duration::from_secs(5)), RPC_TIMEOUT)
            .map_err(|e| format!("Failed creating sandbox loopback client: {e}"))?
    } else {
        if parsed.scheme() != "https" {
            return Err("Aztec testnet broker requires HTTPS.".into());
        }
        if is_always_blocked_metadata_host(&host)
            || host == "localhost"
            || host.ends_with(".local")
            || host.ends_with(".internal")
        {
            return Err(format!("Blocked non-public broker host '{host}'."));
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && is_non_public_ip(ip)
        {
            return Err(format!("Blocked non-public broker IP '{ip}'."));
        }
        let tor_ref = tor.ok_or_else(|| {
            "Private Funds Tor circuit is required for Aztec network traffic (clearnet fallback blocked)."
                .to_owned()
        })?;
        tor_ref.build_http_client(
            true,
            RPC_TIMEOUT,
            Some("RegentsCloak-AztecBroker/0.12"),
            "Private Funds Tor circuit is unavailable; refusing clearnet fallback.",
            |e| e,
            |e| format!("Failed creating Aztec Tor broker client: {e}"),
        )?
    };

    let mut req = client.request(http_method, parsed.as_str());
    for (k, v) in headers {
        let low = k.trim().to_ascii_lowercase();
        if low.is_empty() || BLOCKED_BROKER_HEADERS.contains(&low.as_str()) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(low.as_bytes()),
            reqwest::header::HeaderValue::from_str(v.trim()),
        ) {
            req = req.header(name, val);
        }
    }
    if let Some(b64) = body_base64.filter(|s| !s.is_empty()) {
        let body = B64
            .decode(b64)
            .map_err(|_| "Invalid base64 bodyBase64 in broker_http request.".to_owned())?;
        if body.len() > MAX_AZTEC_BROKER_BODY_BYTES {
            return Err("broker_http request body exceeds 4 MiB limit.".into());
        }
        req = req.body(body);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("Aztec broker transport failed: {e}"))?;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Err(format!("Refused HTTP {status} redirect in Aztec broker."));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed reading Aztec broker response: {e}"))?;
    if bytes.len() > MAX_AZTEC_BROKER_BODY_BYTES {
        return Err("Aztec broker response exceeded 4 MiB limit.".into());
    }
    let sha256_hex = hex::encode(Sha256::digest(&bytes));
    Ok(AztecBrokerHttpOutcome {
        status,
        body_base64: B64.encode(&bytes),
        sha256_hex,
    })
}
