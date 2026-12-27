//! Verified `zk.money` v6 + Oxide protocol constants, tag/ENS codec, strict CBOR link
//! inspection/encoding, funding cap quotes, and Tor-enforced L1 `eth_call` verification.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::aztec::action_graph::AztecNetwork;
use crate::credentials::keccak256;
use crate::integration_kit::{
    BoundedHttpError, EvmRpcClient, IntegrationHttp, encode_call_words, encode_hex_0x, strip_0x,
    u256_be_to_decimal,
};
use crate::taskmarket_tempo::TorSocksResolver;

const MAX_FRAGMENT_CHARS: usize = 2_048;
const MAX_CBOR_BYTES: usize = 1_536;
const MAX_CBOR_ITEMS: usize = 32;
const MAX_RPC_RESPONSE_BYTES: usize = 1 << 20;
const MAX_AZTEC_BROKER_BODY_BYTES: usize = 4 * 1024 * 1024;
const RPC_TIMEOUT: Duration = Duration::from_secs(20);
const BLOCKED_BROKER_HEADERS: &[&str] = &[
    "host",
    "cookie",
    "authorization",
    "proxy-authorization",
    "proxy-connection",
    "x-forwarded-for",
];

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
    pub const EXPECTED_PCR0_HEX: &'static str = "4d28e5b10f51d67b1383f1cf738b567fe9e19efa6043d847\
        0a5dad299d2e30c9e76e7493c0df7bb5e9c2cc2156348b73";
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
        encode_hex_0x(&keccak256(
            &hex::decode(Self::EXPECTED_PCR0_HEX).unwrap_or_default(),
        ))
    }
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
    let valid = !tag.is_empty()
        && tag.len() <= ZkMoneyProfile::MAX_TAG_LENGTH
        && !tag.starts_with('-')
        && !tag.ends_with('-')
        && !tag.contains("--")
        && tag
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    valid.then_some(tag)
}

pub fn display_zkmoney_handle(bare_tag: &str, domain: &str) -> String {
    format!("{bare_tag}.{domain}")
}

/// Computes standard ENS `namehash` (`Keccak-256`).
pub fn ens_namehash(fqdn: &str) -> [u8; 32] {
    let mut node = [0u8; 32];
    for label in fqdn
        .trim()
        .trim_matches('.')
        .to_ascii_lowercase()
        .rsplit('.')
    {
        if label.is_empty() {
            continue;
        }
        let mut buf = [0u8; 64];
        buf[..32].copy_from_slice(&node);
        buf[32..].copy_from_slice(&keccak256(label.as_bytes()));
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
    let cleaned: String = raw?
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(160).collect())
}

pub fn is_target_network_compatible(link_network: &str, active_network: &str) -> bool {
    let l = link_network.trim().to_ascii_lowercase();
    let a = active_network.trim().to_ascii_lowercase();
    match (l.as_str(), a.as_str()) {
        ("mainnet" | "prod-v6" | "aztec-mainnet", "mainnet" | "aztec-mainnet")
        | ("testnet" | "aztec-testnet" | "devnet", "testnet" | "aztec-testnet")
        | ("sandbox" | "aztec-sandbox" | "local", "sandbox" | "aztec-sandbox") => true,
        _ => l == a,
    }
}

pub fn is_handle_send_compatible(handle_domain: &str, active_network: &str) -> bool {
    let d = handle_domain.trim().to_ascii_lowercase();
    match active_network.trim().to_ascii_lowercase().as_str() {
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
    let host = parsed.host_str()?.to_ascii_lowercase();
    if parsed.scheme() != "https" || !matches!(host.as_str(), "wallet.zk.money" | "zk.money") {
        return None;
    }
    let fragment = parsed
        .fragment()
        .filter(|f| !f.is_empty() && f.len() <= MAX_FRAGMENT_CHARS)?;
    match parsed.path().trim_end_matches('/') {
        "/request" => decode_request_fragment(fragment).map(ZkMoneyInspectedLink::PaymentRequest),
        "/paylink" | "/claim" => {
            decode_paylink_fragment(fragment).map(ZkMoneyInspectedLink::Paylink)
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum CborVal {
    Uint(u64),
    Bytes(Vec<u8>),
    Text(String),
}

pub(crate) fn cbor_read_arg(data: &[u8], idx: &mut usize, addl: u8) -> Option<u64> {
    let take = |n: usize, idx: &mut usize| -> Option<&[u8]> {
        let s = data.get(*idx..idx.checked_add(n)?)?;
        *idx += n;
        Some(s)
    };
    match addl {
        0..=23 => Some(u64::from(addl)),
        24 => Some(u64::from(take(1, idx)?[0])),
        25 => Some(u64::from(u16::from_be_bytes(
            take(2, idx)?.try_into().ok()?,
        ))),
        26 => Some(u64::from(u32::from_be_bytes(
            take(4, idx)?.try_into().ok()?,
        ))),
        27 => Some(u64::from_be_bytes(take(8, idx)?.try_into().ok()?)),
        _ => None,
    }
}

pub(crate) fn cbor_write_head(out: &mut Vec<u8>, major: u8, val: u64) {
    let m = major << 5;
    if val <= 23 {
        out.push(m | (val as u8));
    } else if val <= u64::from(u8::MAX) {
        out.extend_from_slice(&[m | 24, val as u8]);
    } else if val <= u64::from(u16::MAX) {
        out.push(m | 25);
        out.extend_from_slice(&(val as u16).to_be_bytes());
    } else if val <= u64::from(u32::MAX) {
        out.push(m | 26);
        out.extend_from_slice(&(val as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend_from_slice(&val.to_be_bytes());
    }
}

fn read_cbor_val(data: &[u8], idx: &mut usize) -> Option<CborVal> {
    let head = *data.get(*idx)?;
    *idx += 1;
    let arg = cbor_read_arg(data, idx, head & 0x1f)?;
    match head >> 5 {
        0 => Some(CborVal::Uint(arg)),
        major @ (2 | 3) => {
            let end = idx.checked_add(usize::try_from(arg).ok()?)?;
            let slice = data.get(*idx..end)?;
            *idx = end;
            if major == 2 {
                Some(CborVal::Bytes(slice.to_vec()))
            } else {
                Some(CborVal::Text(String::from_utf8(slice.to_vec()).ok()?))
            }
        }
        _ => None,
    }
}

fn decode_cbor_int_map(data: &[u8]) -> Option<Vec<(u64, CborVal)>> {
    if data.is_empty() || data.len() > MAX_CBOR_BYTES {
        return None;
    }
    let mut idx = 1usize;
    let head = data[0];
    if (head >> 5) != 5 {
        return None;
    }
    let count = usize::try_from(cbor_read_arg(data, &mut idx, head & 0x1f)?).ok()?;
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
        out.push((k, read_cbor_val(data, &mut idx)?));
    }
    (idx == data.len()).then_some(out)
}

fn encode_cbor_int_map(entries: &[(u64, CborVal)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    cbor_write_head(&mut out, 5, entries.len() as u64);
    for (k, v) in entries {
        cbor_write_head(&mut out, 0, *k);
        match v {
            CborVal::Uint(u) => cbor_write_head(&mut out, 0, *u),
            CborVal::Bytes(b) => {
                cbor_write_head(&mut out, 2, b.len() as u64);
                out.extend_from_slice(b);
            }
            CborVal::Text(t) => {
                cbor_write_head(&mut out, 3, t.len() as u64);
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

fn cbor_bytes(map: &[(u64, CborVal)], key: u64) -> Option<&[u8]> {
    map.iter().find_map(|(k, v)| match (*k == key, v) {
        (true, CborVal::Bytes(b)) => Some(b.as_slice()),
        _ => None,
    })
}

fn cbor_text(map: &[(u64, CborVal)], key: u64) -> Option<&str> {
    map.iter().find_map(|(k, v)| match (*k == key, v) {
        (true, CborVal::Text(t)) => Some(t.as_str()),
        _ => None,
    })
}

fn cbor_bytes32_hex(map: &[(u64, CborVal)], key: u64) -> Option<String> {
    cbor_bytes(map, key)
        .filter(|b| b.len() == 32)
        .map(encode_hex_0x)
}

pub fn decode_request_fragment(fragment: &str) -> Option<ZkMoneyPaymentRequest> {
    let raw = B64URL.decode(fragment.trim().trim_end_matches('=')).ok()?;
    let map = decode_cbor_int_map(&raw)?;
    let format = u8::try_from(cbor_uint(&map, 0)?)
        .ok()
        .filter(|f| (1..=3).contains(f))?;
    let req_id = cbor_bytes(&map, 1).filter(|b| b.len() == 16 || b.len() == 32)?;
    let requester_tag = normalize_zkmoney_tag(cbor_text(&map, 2)?, ZkMoneyProfile::ENS_DOMAIN)?;
    let amount_atomic = match &map.iter().find(|(k, _)| *k == 3)?.1 {
        CborVal::Uint(u) => u.to_string(),
        CborVal::Bytes(b) if !b.is_empty() && b.len() <= 16 => u256_be_to_decimal(b),
        CborVal::Text(t) => t.trim().parse::<u128>().ok()?.to_string(),
        _ => return None,
    };
    let token_decimals = cbor_uint(&map, 5)
        .and_then(|d| u8::try_from(d).ok())
        .filter(|&d| d <= 36)
        .unwrap_or(18);
    let network_id = cbor_text(&map, 10)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 32)
        .unwrap_or_else(|| "mainnet".into());
    Some(ZkMoneyPaymentRequest {
        format,
        request_id_hex: encode_hex_0x(req_id),
        requester_tag,
        amount_atomic,
        token_symbol: cbor_text(&map, 4).map(|s| s.trim().to_owned()),
        token_decimals,
        token_address: cbor_bytes32_hex(&map, 6),
        requester_address: cbor_bytes32_hex(&map, 11),
        sipa_address: cbor_bytes32_hex(&map, 9),
        sanitized_note: sanitize_zkmoney_note(cbor_text(&map, 7)),
        expires_at_unix_ms: cbor_uint(&map, 8).and_then(|u| i64::try_from(u).ok()),
        network_id,
    })
}

pub struct V3RequestLinkInput<'a> {
    pub requester_tag: &'a str,
    pub amount_atomic: u128,
    pub token_symbol: &'a str,
    pub token_decimals: u8,
    pub note: Option<&'a str>,
    pub network_id: &'a str,
    pub requester_address_hex: Option<&'a str>,
    pub expires_at_unix_ms: Option<i64>,
}

pub fn encode_v3_request_link(input: &V3RequestLinkInput<'_>) -> Option<String> {
    let bare = normalize_zkmoney_tag(input.requester_tag, ZkMoneyProfile::ENS_DOMAIN)?;
    if input.amount_atomic == 0 || input.token_decimals > 36 {
        return None;
    }
    let mut entries = vec![
        (0, CborVal::Uint(3)),
        (1, CborVal::Bytes(uuid::Uuid::new_v4().as_bytes().to_vec())),
        (2, CborVal::Text(bare)),
        (
            3,
            CborVal::Bytes(input.amount_atomic.to_be_bytes().to_vec()),
        ),
        (4, CborVal::Text(input.token_symbol.trim().to_owned())),
        (5, CborVal::Uint(u64::from(input.token_decimals))),
    ];
    if let Some(clean_note) = sanitize_zkmoney_note(input.note) {
        entries.push((7, CborVal::Text(clean_note)));
    }
    if let Some(exp) = input.expires_at_unix_ms.filter(|&v| v > 0) {
        entries.push((8, CborVal::Uint(exp as u64)));
    }
    let net = input.network_id.trim().to_ascii_lowercase();
    if !net.is_empty() && net.len() <= 32 {
        entries.push((10, CborVal::Text(net.clone())));
    }
    let requester_address_hex = input.requester_address_hex;
    if let Some(addr_hex) = requester_address_hex {
        let raw = hex::decode(strip_0x(addr_hex)).ok()?;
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
    let class_id_hex = cbor_bytes32_hex(&map, 1)?;
    let rollup_version = cbor_uint(&map, 3).unwrap_or(0);
    Some(ZkMoneyPaylinkInspection {
        paylink_type,
        class_id_hex,
        chain_id: cbor_uint(&map, 2).unwrap_or(ZkMoneyProfile::L1_CHAIN_ID),
        rollup_version,
        fallback_key_hash_hex: cbor_bytes32_hex(&map, 4)?,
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
        let (whole_str, frac_str) = trimmed.split_once('.').unwrap_or((trimmed, ""));
        if whole_str.is_empty()
            || !whole_str.bytes().all(|b| b.is_ascii_digit())
            || !frac_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("Enter a positive decimal funding amount.".into());
        }
        let decimals = usize::from(asset.decimals());
        if frac_str.len() > decimals {
            return Err(format!(
                "{} supports at most {decimals} decimal places.",
                asset.symbol()
            ));
        }
        let scale = 10u128.pow(u32::from(asset.decimals()));
        let whole = whole_str
            .parse::<u128>()
            .map_err(|_| "Funding amount is too large.".to_owned())?;
        let frac = if decimals == 0 {
            0
        } else {
            format!("{frac_str:0<decimals$}")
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
        let within_early = atomic <= u128::from(ZkMoneyProfile::EARLY_LAUNCH_CAP_USD) * scale;
        let within_policy = atomic <= u128::from(ZkMoneyProfile::PUBLIC_TX_LIMIT_USD) * scale;
        let within_portal = portal_tx_cap_atomic
            .and_then(|c| c.trim().parse::<u128>().ok())
            .map(|cap| {
                let dai_wei = if asset == ZkMoneyFundingAsset::Dai {
                    atomic
                } else {
                    atomic.saturating_mul(10u128.pow(12))
                };
                dai_wei <= cap
            });
        let swap_note = if asset == ZkMoneyFundingAsset::Dai {
            format!(
                "DAI enters the Oxide DAI portal ({}) as private Oxide DAI (OXDAI) notes on Aztec v6.",
                ZkMoneyProfile::DAI_PORTAL_ADDRESS
            )
        } else {
            format!(
                "{} is swapped to private Oxide DAI (OXDAI) on Ethereum via Oxide \
                 SwapEscrowFactory + Curve 3Pool before entering Aztec.",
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

fn build_l1_tor_rpc(
    tor: &TorSocksResolver,
    rpc_url_opt: Option<&str>,
) -> Result<EvmRpcClient, String> {
    let url = IntegrationHttp::validate_https_url(
        rpc_url_opt.unwrap_or(ZkMoneyProfile::DEFAULT_MAINNET_L1_RPC_URL),
        false,
    )?;
    let client = tor.build_http_client(
        true,
        RPC_TIMEOUT,
        Some("RegentsCloak-Aztec/0.12"),
        "Private Funds Tor circuit is required for zk.money L1 lookups (clearnet fallback blocked).",
        |e| e,
        |e| format!("Could not initialize Tor HTTP client: {e}"),
    )?;
    Ok(EvmRpcClient::single(url.as_str(), client, None)
        .with_max_response_bytes(MAX_RPC_RESPONSE_BYTES))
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
    let name_hash_hex = encode_hex_0x(&node);
    let rpc = build_l1_tor_rpc(tor, rpc_url_opt)?;
    let owner_call = encode_call_words("ownerOf(bytes32)", &[node]);
    let owner_raw = rpc
        .eth_call(
            ZkMoneyProfile::NAME_REGISTRY,
            &owner_call,
            None,
            "L1 ownerOf",
        )
        .await
        .map(|(_, b)| b)
        .unwrap_or_default();
    if owner_raw.len() < 32 || owner_raw[12..32].iter().all(|&b| b == 0) {
        return Ok(ZkMoneyHandleLookup::Available {
            bare_tag: bare,
            handle,
            name_hash_hex,
        });
    }
    let owner_hex = encode_hex_0x(&owner_raw[12..32]);
    let mut owner_word = [0u8; 32];
    owner_word[12..32].copy_from_slice(&owner_raw[12..32]);
    let rec_call = encode_call_words("getUserRecord(address)", &[owner_word]);
    let rec_raw = match rpc
        .eth_call(
            ZkMoneyProfile::ACCOUNT_METADATA_REGISTRY,
            &rec_call,
            None,
            "L1 getUserRecord",
        )
        .await
    {
        Ok((_, b)) if b.len() >= 160 && !b[..32].iter().all(|&x| x == 0) => b,
        _ => {
            return Ok(ZkMoneyHandleLookup::ClaimedUnregistered {
                bare_tag: bare,
                handle,
                l1_oxide_account: owner_hex,
                name_hash_hex,
            });
        }
    };
    let rollup_version = u256_be_to_decimal(&rec_raw[32..64])
        .parse::<u64>()
        .unwrap_or(0);
    Ok(ZkMoneyHandleLookup::Resolved {
        bare_tag: bare,
        handle,
        l1_oxide_account: owner_hex,
        l2_address: encode_hex_0x(&rec_raw[..32]),
        rollup_version,
        has_sipa_stealth_key: !rec_raw[64..96].iter().all(|&b| b == 0),
        is_current_rollup: rollup_version == ZkMoneyProfile::ROLLUP_VERSION,
    })
}

/// Verifies Oxide AWS Nitro Enclave `TeeRegistry.PCR0_HASH()` and DAI portal capacity over Tor.
pub async fn verify_oxide_enclave_and_portal_tor(
    tor: &TorSocksResolver,
    rpc_url_opt: Option<&str>,
) -> Result<ZkMoneyOxideVerification, String> {
    let rpc = build_l1_tor_rpc(tor, rpc_url_opt)?;
    let (_, pcr_raw) = rpc
        .eth_call(
            ZkMoneyProfile::TEE_REGISTRY,
            &encode_call_words("PCR0_HASH()", &[]),
            None,
            "L1 PCR0_HASH",
        )
        .await
        .map_err(|e| e.to_string())?;
    if pcr_raw.len() < 32 {
        return Err("Oxide TeeRegistry returned truncated PCR0_HASH().".into());
    }
    let on_chain = encode_hex_0x(&pcr_raw[..32]);
    let expected = ZkMoneyProfile::expected_pcr0_hash_hex();
    let read_u256 = |sig: &'static str| {
        let call = encode_call_words(sig, &[]);
        let rpc_ref = &rpc;
        async move {
            rpc_ref
                .eth_call(ZkMoneyProfile::DAI_PORTAL_ADDRESS, &call, None, sig)
                .await
                .ok()
                .map(|(_, b)| b)
                .filter(|b| b.len() >= 32)
                .map(|b| u256_be_to_decimal(&b[..32]))
        }
    };
    let portal_rollup_version = read_u256("rollupVersion()")
        .await
        .and_then(|s| s.parse().ok());
    Ok(ZkMoneyOxideVerification {
        verified_at_unix: Utc::now().timestamp(),
        pcr0_matches_on_chain: on_chain.eq_ignore_ascii_case(&expected),
        on_chain_pcr0_hash_hex: on_chain,
        expected_pcr0_hash_hex: expected,
        portal_rollup_version,
        portal_tx_cap_atomic: read_u256("txAmountCap()").await,
        portal_available_atomic: read_u256("currentAvailable()").await,
        portal_global_limit_atomic: read_u256("globalLimit()").await,
    })
}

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
    let allow_sandbox_loopback = network == AztecNetwork::Sandbox;
    let parsed = IntegrationHttp::validate_https_url(raw_url, allow_sandbox_loopback)?;
    let is_loopback = parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1");
    let client = if is_loopback && allow_sandbox_loopback {
        IntegrationHttp::loopback(Some(Duration::from_secs(5)), RPC_TIMEOUT, None)
            .map_err(|e| format!("Failed creating sandbox loopback client: {e}"))?
    } else {
        if parsed.scheme() != "https" {
            return Err("Aztec testnet broker requires HTTPS.".into());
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
    let mut resp = req
        .send()
        .await
        .map_err(|e| format!("Aztec broker transport failed: {e}"))?;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Err(format!("Refused HTTP {status} redirect in Aztec broker."));
    }
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_AZTEC_BROKER_BODY_BYTES)
        .await
        .map_err(|e| match e {
            BoundedHttpError::Oversized => {
                "Aztec broker response exceeded 4 MiB limit.".to_string()
            }
            BoundedHttpError::Transport => "Failed reading Aztec broker response.".to_string(),
        })?;
    Ok(AztecBrokerHttpOutcome {
        status,
        body_base64: B64.encode(&bytes),
        sha256_hex: hex::encode(Sha256::digest(&bytes)),
    })
}
