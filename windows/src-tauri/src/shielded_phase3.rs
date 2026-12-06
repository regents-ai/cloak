//! RailOxide Plan — Phase 3B: Windows Multi-Chain RAILGUN + Verified Private Swaps
//! (CoW Protocol / Across / Circle CCTP) & 1-Click "Fund Private AI From Shielded Pool".
//!
//! Deep-module seam that sits strictly inside `windows/src-tauri/src/` and enforces
//! fail-closed quote verification independently of the `cloak-wallet` sidecar:
//! - Pure-Rust Ethereum Keccak-256 (0x01 domain separator) + strict EIP-55 validation.
//! - Exact integer decimal comparison (zero floating-point money/oracle rounding).
//! - Canonical `\u{1F}`-delimited SHA-256 quote binding (`cloak.private_swap_quote.v1`
//!   and `cloak.private_ai_fund_quote.v1`), matching macOS Phase 3A byte-for-byte.
//! - Fail-closed verification BEFORE any execute call is forwarded:
//!   - SecurityProfile enforcement (`LocalOnly` hard block, `AnonCloud` zkAPI+Tor lock)
//!   - Chain ID, token symbol/address, and exact sell/source amount match
//!   - Slippage & price impact ceilings + `minBuy` / `minReceived` floor checks
//!   - Chainlink oracle EIP-55 feed address, freshness, future-skew, and rate divergence
//!   - Isolated Tor circuit requirement
//!   - Expiration + single-use replay protection (`consumed_quote_hashes`)
//!   - Fresh ephemeral AI deposit address uniqueness + zero collision with public EOAs

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cloak_core::{SecurityProfile as CoreSecurityProfile, write_owner_only_atomically};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::shielded_wallet::Phase2DataStatus;

const CANONICAL_FIELD_SEPARATOR: &str = "\u{1F}";
const MAX_ORACLE_FUTURE_SKEW_SECS: i64 = 60;
const HARD_MAX_SLIPPAGE_BPS: i32 = 300;
const MAX_PRICE_IMPACT_BPS: i32 = 500;
const MAX_ORACLE_DEVIATION_BPS: i32 = 250;
const MAX_AI_FEE_RATIO_BPS: i32 = 1500;
const MAX_AI_ORACLE_SPREAD_BPS: i32 = 250;

// ---------------------------------------------------------------------------
// Pure-Rust Ethereum Keccak-256 & Strict EIP-55 Checksum Validator
// ---------------------------------------------------------------------------

const KECCAK_ROUND_CONSTANTS: [u64; 24] = [
    0x0000_0000_0000_0001,
    0x0000_0000_0000_8082,
    0x8000_0000_0000_808A,
    0x8000_0000_8000_8000,
    0x0000_0000_0000_808B,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8009,
    0x0000_0000_0000_008A,
    0x0000_0000_0000_0088,
    0x0000_0000_8000_8009,
    0x0000_0000_8000_000A,
    0x0000_0000_8000_808B,
    0x8000_0000_0000_008B,
    0x8000_0000_0000_8089,
    0x8000_0000_0000_8003,
    0x8000_0000_0000_8002,
    0x8000_0000_0000_0080,
    0x0000_0000_0000_800A,
    0x8000_0000_8000_000A,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8080,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8008,
];

const KECCAK_ROTATIONS: [u32; 25] = [
    0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56, 14,
];

fn keccak_f1600(a: &mut [u64; 25]) {
    let mut c = [0u64; 5];
    let mut d = [0u64; 5];
    let mut b = [0u64; 25];

    for &rc in &KECCAK_ROUND_CONSTANTS {
        for x in 0..5 {
            c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20];
        }
        for x in 0..5 {
            d[x] = c[(x + 4) % 5] ^ c[(x + 1) % 5].rotate_left(1);
        }
        for x in 0..5 {
            for y in 0..5 {
                a[x + 5 * y] ^= d[x];
            }
        }
        for x in 0..5 {
            for y in 0..5 {
                let idx = x + 5 * y;
                let new_x = y;
                let new_y = (2 * x + 3 * y) % 5;
                b[new_x + 5 * new_y] = a[idx].rotate_left(KECCAK_ROTATIONS[idx]);
            }
        }
        for y in 0..5 {
            let row = 5 * y;
            for x in 0..5 {
                a[row + x] = b[row + x] ^ ((!b[row + ((x + 1) % 5)]) & b[row + ((x + 2) % 5)]);
            }
        }
        a[0] ^= rc;
    }
}

/// Computes Ethereum Keccak-256 (padding `0x01`, NOT NIST SHA3 `0x06`).
pub fn keccak256(input: &[u8]) -> [u8; 32] {
    const RATE: usize = 136;
    let mut state = [0u64; 25];
    let mut padded = input.to_vec();
    let rem = padded.len() % RATE;
    let pad_len = RATE - rem;
    if pad_len == 1 {
        padded.push(0x81);
    } else {
        padded.push(0x01);
        padded.resize(padded.len() + pad_len - 2, 0x00);
        padded.push(0x80);
    }

    for chunk in padded.chunks_exact(RATE) {
        for (lane, word_bytes) in chunk.chunks_exact(8).enumerate() {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(word_bytes);
            state[lane] ^= u64::from_le_bytes(arr);
        }
        keccak_f1600(&mut state);
    }

    let mut out = [0u8; 32];
    for lane in 0..4 {
        out[lane * 8..(lane + 1) * 8].copy_from_slice(&state[lane].to_le_bytes());
    }
    out
}

/// Computes canonical EIP-55 mixed-case checksum for a valid 40-hex EVM address.
pub fn to_eip55_checksum(address: &str) -> Option<String> {
    let trimmed = address.trim();
    let hex_part = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))?;
    if hex_part.len() != 40 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let lower = hex_part.to_ascii_lowercase();
    let hash_hex = hex::encode(keccak256(lower.as_bytes()));
    let mut out = String::with_capacity(42);
    out.push_str("0x");
    for (ch, h) in lower.chars().zip(hash_hex.chars()) {
        if ch.is_ascii_alphabetic() && h.to_digit(16).unwrap_or(0) >= 8 {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Validates an Ethereum address (`0x` + 40 hex chars).
/// All-lowercase or all-uppercase addresses are accepted as unchecksummed;
/// any mixed-case address MUST match its exact EIP-55 Keccak-256 checksum.
pub fn is_valid_eip55_address(address: &str, allow_zero: bool) -> bool {
    let trimmed = address.trim();
    let Some(hex_part) = trimmed.strip_prefix("0x") else {
        return false;
    };
    if hex_part.len() != 40 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let lower = hex_part.to_ascii_lowercase();
    if !allow_zero && lower.bytes().all(|b| b == b'0') {
        return false;
    }
    let has_lower = hex_part.bytes().any(|b| b.is_ascii_lowercase());
    let has_upper = hex_part.bytes().any(|b| b.is_ascii_uppercase());
    if has_lower && has_upper {
        let Some(expected) = to_eip55_checksum(trimmed) else {
            return false;
        };
        return trimmed == expected;
    }
    true
}

pub fn normalize_eip55_address(address: &str, allow_zero: bool) -> Option<String> {
    if !is_valid_eip55_address(address, allow_zero) {
        return None;
    }
    Some(address.trim().to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// Exact Non-Float Fixed-Point Decimal Arithmetic (18-decimal precision)
// ---------------------------------------------------------------------------

const DECIMAL_SCALE: u32 = 18;
const DECIMAL_UNIT: u128 = 1_000_000_000_000_000_000;

/// Parses a POSIX decimal string (`"123.45"`, `"0.01"`, `"50"`) into an exact
/// 18-decimal fixed-point `u128`. Rejects negatives, exponents, NaN, and whitespace junk.
pub fn parse_decimal_e18(raw: &str) -> Option<u128> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.starts_with('+') {
        return None;
    }
    let mut parts = trimmed.split('.');
    let whole_str = parts.next()?;
    let frac_str = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if whole_str.is_empty() && frac_str.unwrap_or("").is_empty() {
        return None;
    }
    if !whole_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole: u128 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse::<u128>().ok()?
    };

    let mut frac: u128 = 0;
    if let Some(f) = frac_str {
        if !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut digits_used = 0u32;
        for b in f.bytes() {
            if digits_used < DECIMAL_SCALE {
                frac = frac.checked_mul(10)?.checked_add(u128::from(b - b'0'))?;
                digits_used += 1;
            }
        }
        for _ in digits_used..DECIMAL_SCALE {
            frac = frac.checked_mul(10)?;
        }
    }

    whole.checked_mul(DECIMAL_UNIT)?.checked_add(frac)
}

/// Multiplies two 18-decimal values (`a * b / 10^18`) using 256-bit intermediate product.
fn mul_div_u128(a: u128, b: u128, denom: u128) -> Option<u128> {
    if denom == 0 {
        return None;
    }
    // Split a and b into 64-bit limbs for exact 256-bit product: hi * 2^128 + lo.
    let a_lo = a & 0xFFFF_FFFF_FFFF_FFFF;
    let a_hi = a >> 64;
    let b_lo = b & 0xFFFF_FFFF_FFFF_FFFF;
    let b_hi = b >> 64;

    let p0 = a_lo * b_lo;
    let p1 = a_lo * b_hi;
    let p2 = a_hi * b_lo;
    let p3 = a_hi * b_hi;

    let mid = (p0 >> 64) + (p1 & 0xFFFF_FFFF_FFFF_FFFF) + (p2 & 0xFFFF_FFFF_FFFF_FFFF);
    let lo = (p0 & 0xFFFF_FFFF_FFFF_FFFF) | (mid << 64);
    let hi = p3 + (p1 >> 64) + (p2 >> 64) + (mid >> 64);

    if hi >= denom {
        return None; // quotient would overflow u128
    }
    if hi == 0 {
        return Some(lo / denom);
    }

    // Long division of (hi, lo) by denom (128 iterations, strictly constant small work).
    let mut rem_hi = hi;
    let mut rem_lo = lo;
    let mut quot = 0u128;
    for _ in 0..128 {
        let carry = rem_hi >> 127;
        rem_hi = (rem_hi << 1) | (rem_lo >> 127);
        rem_lo <<= 1;
        quot <<= 1;
        if carry != 0 || rem_hi >= denom {
            rem_hi = rem_hi.wrapping_sub(denom);
            quot |= 1;
        }
    }
    Some(quot)
}

fn mul_e18(a: u128, b: u128) -> Option<u128> {
    mul_div_u128(a, b, DECIMAL_UNIT)
}

/// Computes `ceil((shortfall * 10_000) / reference)` in basis points, safely in 256-bit math.
fn shortfall_bps_ceil(fair: u128, actual: u128) -> Option<i32> {
    if fair == 0 {
        return None;
    }
    if actual >= fair {
        return Some(0);
    }
    let shortfall = fair - actual;
    // ceil(shortfall * 10_000 / fair) = floor((shortfall * 10_000 + fair - 1) / fair)
    let bps_floor = mul_div_u128(shortfall, 10_000, fair)?;
    // Check remainder: if bps_floor * fair < shortfall * 10_000, add 1.
    let exact_prod = mul_div_u128(shortfall, 10_000, 1)?;
    let covered = bps_floor.checked_mul(fair);
    let bps = match covered {
        Some(c) if c < exact_prod => bps_floor.saturating_add(1),
        None => bps_floor.saturating_add(1),
        _ => bps_floor,
    };
    Some(i32::try_from(bps).unwrap_or(i32::MAX))
}

fn format_e18_compact(val: u128) -> String {
    let whole = val / DECIMAL_UNIT;
    let frac = val % DECIMAL_UNIT;
    if frac == 0 {
        return whole.to_string();
    }
    let frac_str = format!("{frac:018}");
    let trimmed = frac_str.trim_end_matches('0');
    let capped = if trimmed.len() > 6 {
        &trimmed[..6]
    } else {
        trimmed
    };
    let capped = capped.trim_end_matches('0');
    if capped.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{capped}")
    }
}

// ---------------------------------------------------------------------------
// Canonical Multi-Chain & Bridge Rail Models (Matches macOS Phase 3A)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u64)]
pub enum ShieldedChainId {
    Ethereum = 1,
    Arbitrum = 42_161,
    Polygon = 137,
    Base = 8_453,
    Tempo = 4_217,
    Arc = 5_042,
    Sepolia = 11_155_111,
    LocalTestchain = 31_337,
}

impl ShieldedChainId {
    pub fn raw_id(self) -> u64 {
        self as u64
    }

    pub fn from_u64(id: u64) -> Option<Self> {
        match id {
            1 => Some(Self::Ethereum),
            42_161 => Some(Self::Arbitrum),
            137 => Some(Self::Polygon),
            8_453 => Some(Self::Base),
            4_217 => Some(Self::Tempo),
            5_042 => Some(Self::Arc),
            11_155_111 => Some(Self::Sepolia),
            31_337 => Some(Self::LocalTestchain),
            _ => None,
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Ok(num) = trimmed.parse::<u64>() {
            return Self::from_u64(num);
        }
        let norm: String = trimmed
            .chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match norm.as_str() {
            "ethereum" | "mainnet" | "eth" => Some(Self::Ethereum),
            "arbitrum" | "arbitrumone" | "arb" => Some(Self::Arbitrum),
            "polygon" | "matic" | "pol" => Some(Self::Polygon),
            "base" => Some(Self::Base),
            "tempo" => Some(Self::Tempo),
            "arc" => Some(Self::Arc),
            "sepolia" => Some(Self::Sepolia),
            "localtestchain" | "testchain" | "anvil" | "local" => Some(Self::LocalTestchain),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ethereum => "Ethereum",
            Self::Arbitrum => "Arbitrum",
            Self::Polygon => "Polygon",
            Self::Base => "Base",
            Self::Tempo => "Tempo",
            Self::Arc => "Arc",
            Self::Sepolia => "Sepolia",
            Self::LocalTestchain => "Local test chain",
        }
    }

    pub fn native_symbol(self) -> &'static str {
        match self {
            Self::Ethereum | Self::Arbitrum | Self::Base | Self::Sepolia | Self::LocalTestchain => {
                "ETH"
            }
            Self::Polygon => "POL",
            Self::Tempo => "USDC.e",
            Self::Arc => "USDC",
        }
    }

    pub fn is_testnet(self) -> bool {
        matches!(self, Self::Sepolia | Self::LocalTestchain)
    }

    pub fn has_native_railgun_pool(self) -> bool {
        matches!(
            self,
            Self::Ethereum | Self::Arbitrum | Self::Polygon | Self::Sepolia | Self::LocalTestchain
        )
    }
}

impl Serialize for ShieldedChainId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.raw_id())
    }
}

impl<'de> Deserialize<'de> for ShieldedChainId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let val = serde_json::Value::deserialize(deserializer)?;
        match val {
            serde_json::Value::Number(n) => n
                .as_u64()
                .and_then(Self::from_u64)
                .ok_or_else(|| serde::de::Error::custom(format!("unsupported chainId {n}"))),
            serde_json::Value::String(s) => Self::from_str_loose(&s)
                .ok_or_else(|| serde::de::Error::custom(format!("unknown chainId '{s}'"))),
            other => Err(serde::de::Error::custom(format!(
                "expected chainId number or string, got {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShieldedBridgeRail {
    Cow,
    Across,
    Cctp,
    Direct,
}

impl ShieldedBridgeRail {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cow => "cow",
            Self::Across => "across",
            Self::Cctp => "cctp",
            Self::Direct => "direct",
        }
    }
}

impl Serialize for ShieldedBridgeRail {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ShieldedBridgeRail {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let norm: String = raw
            .chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match norm.as_str() {
            "cow" | "cowswap" | "cowprotocol" => Ok(Self::Cow),
            "across" | "acrossprotocol" => Ok(Self::Across),
            "cctp" | "circlecctp" => Ok(Self::Cctp),
            "direct" | "railgun" | "native" => Ok(Self::Direct),
            _ => Err(serde::de::Error::custom(format!(
                "unknown bridge rail '{raw}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportedChainInfoDto {
    #[serde(alias = "chain_id", alias = "chainID")]
    pub chain_id: ShieldedChainId,
    pub name: String,
    #[serde(alias = "native_symbol")]
    pub native_symbol: String,
    #[serde(default, alias = "is_testnet")]
    pub is_testnet: bool,
    #[serde(default, alias = "has_native_railgun_pool")]
    pub has_native_railgun_pool: bool,
    #[serde(default, alias = "available_rails")]
    pub available_rails: Vec<ShieldedBridgeRail>,
    #[serde(default, alias = "supported_tokens")]
    pub supported_tokens: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportedChainsResponseDto {
    pub status: Phase2DataStatus,
    pub reason: Option<String>,
    pub chains: Vec<SupportedChainInfoDto>,
    pub is_fallback_catalog: bool,
}

/// Canonical read-only chain capability table matching Cloak's multi-chain plan.
/// Surfaced alongside `status: Unavailable` when `cloak-wallet` does not yet expose `supported_chains`.
pub fn fallback_supported_chains() -> Vec<SupportedChainInfoDto> {
    let build = |chain_id: ShieldedChainId,
                 available_rails: Vec<ShieldedBridgeRail>,
                 supported_tokens: Vec<&str>| SupportedChainInfoDto {
        chain_id,
        name: chain_id.display_name().to_string(),
        native_symbol: chain_id.native_symbol().to_string(),
        is_testnet: chain_id.is_testnet(),
        has_native_railgun_pool: chain_id.has_native_railgun_pool(),
        available_rails,
        supported_tokens: supported_tokens.into_iter().map(String::from).collect(),
        enabled: true,
    };

    vec![
        build(
            ShieldedChainId::Ethereum,
            vec![
                ShieldedBridgeRail::Direct,
                ShieldedBridgeRail::Cow,
                ShieldedBridgeRail::Across,
                ShieldedBridgeRail::Cctp,
            ],
            vec!["ETH", "WETH", "USDC", "DAI"],
        ),
        build(
            ShieldedChainId::Arbitrum,
            vec![
                ShieldedBridgeRail::Direct,
                ShieldedBridgeRail::Cow,
                ShieldedBridgeRail::Across,
                ShieldedBridgeRail::Cctp,
            ],
            vec!["ETH", "WETH", "USDC", "USDT"],
        ),
        build(
            ShieldedChainId::Polygon,
            vec![
                ShieldedBridgeRail::Direct,
                ShieldedBridgeRail::Across,
                ShieldedBridgeRail::Cctp,
            ],
            vec!["POL", "USDC", "WETH"],
        ),
        build(
            ShieldedChainId::Base,
            vec![
                ShieldedBridgeRail::Cow,
                ShieldedBridgeRail::Across,
                ShieldedBridgeRail::Cctp,
            ],
            vec!["ETH", "USDC"],
        ),
        build(
            ShieldedChainId::Arc,
            vec![ShieldedBridgeRail::Cctp, ShieldedBridgeRail::Across],
            vec!["USDC"],
        ),
        build(
            ShieldedChainId::Tempo,
            vec![ShieldedBridgeRail::Across],
            vec!["USDC.e"],
        ),
        build(
            ShieldedChainId::Sepolia,
            vec![ShieldedBridgeRail::Direct, ShieldedBridgeRail::Cow],
            vec!["ETH", "WETH", "USDC"],
        ),
    ]
}

// ---------------------------------------------------------------------------
// Chainlink Oracle Reference
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainlinkOracleReferenceDto {
    #[serde(alias = "feed_address")]
    pub feed_address: String,
    #[serde(alias = "pair_label")]
    pub pair_label: String,
    #[serde(alias = "reference_rate_decimal")]
    pub reference_rate_decimal: String,
    #[serde(alias = "updated_at_unix")]
    pub updated_at_unix: i64,
    #[serde(alias = "heartbeat_seconds")]
    pub heartbeat_seconds: i64,
    #[serde(default, alias = "round_id")]
    pub round_id: Option<String>,
}

impl ChainlinkOracleReferenceDto {
    pub fn future_skew_seconds(&self, now_unix: i64) -> i64 {
        (self.updated_at_unix - now_unix).max(0)
    }

    pub fn is_future_skewed(&self, now_unix: i64) -> bool {
        self.updated_at_unix > now_unix + MAX_ORACLE_FUTURE_SKEW_SECS
    }

    pub fn age_seconds(&self, now_unix: i64) -> i64 {
        (now_unix - self.updated_at_unix).max(0)
    }

    pub fn is_stale(&self, now_unix: i64) -> bool {
        if self.heartbeat_seconds <= 0 {
            return true;
        }
        self.age_seconds(now_unix) > self.heartbeat_seconds
    }
}

// ---------------------------------------------------------------------------
// Private Swaps (CoW Protocol / Across / CCTP) DTOs & Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapQuoteRequestDto {
    #[serde(alias = "source_chain_id")]
    pub source_chain_id: ShieldedChainId,
    #[serde(alias = "destination_chain_id")]
    pub destination_chain_id: ShieldedChainId,
    #[serde(alias = "sell_token_symbol")]
    pub sell_token_symbol: String,
    #[serde(default, alias = "sell_token_address")]
    pub sell_token_address: Option<String>,
    #[serde(alias = "buy_token_symbol")]
    pub buy_token_symbol: String,
    #[serde(default, alias = "buy_token_address")]
    pub buy_token_address: Option<String>,
    #[serde(alias = "sell_amount_decimal")]
    pub sell_amount_decimal: String,
    #[serde(alias = "max_slippage_bps")]
    pub max_slippage_bps: i32,
    #[serde(default, alias = "preferred_rail")]
    pub preferred_rail: Option<ShieldedBridgeRail>,
    #[serde(default, alias = "recipient_address")]
    pub recipient_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapQuoteDto {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    pub rail: ShieldedBridgeRail,
    #[serde(alias = "source_chain_id")]
    pub source_chain_id: ShieldedChainId,
    #[serde(alias = "destination_chain_id")]
    pub destination_chain_id: ShieldedChainId,
    #[serde(alias = "sell_token_symbol")]
    pub sell_token_symbol: String,
    #[serde(default, alias = "sell_token_address")]
    pub sell_token_address: Option<String>,
    #[serde(alias = "buy_token_symbol")]
    pub buy_token_symbol: String,
    #[serde(default, alias = "buy_token_address")]
    pub buy_token_address: Option<String>,
    #[serde(alias = "sell_amount_decimal")]
    pub sell_amount_decimal: String,
    #[serde(alias = "expected_buy_amount_decimal")]
    pub expected_buy_amount_decimal: String,
    #[serde(alias = "min_buy_amount_decimal")]
    pub min_buy_amount_decimal: String,
    #[serde(alias = "fee_decimal")]
    pub fee_decimal: String,
    #[serde(alias = "slippage_bps")]
    pub slippage_bps: i32,
    #[serde(alias = "price_impact_bps")]
    pub price_impact_bps: i32,
    #[serde(alias = "chainlink_oracle")]
    pub chainlink_oracle: ChainlinkOracleReferenceDto,
    #[serde(default, alias = "isolated_tor_circuit_id")]
    pub isolated_tor_circuit_id: Option<String>,
    #[serde(default, alias = "router_address")]
    pub router_address: Option<String>,
    #[serde(default, alias = "recipient_address")]
    pub recipient_address: Option<String>,
    #[serde(alias = "expires_at_unix")]
    pub expires_at_unix: i64,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
}

impl PrivateSwapQuoteDto {
    /// Canonical SHA-256 hex digest matching macOS Phase 3A (`cloak.private_swap_quote.v1`).
    pub fn compute_canonical_sha256(&self) -> String {
        let fields = [
            "cloak.private_swap_quote.v1".to_string(),
            self.quote_id.clone(),
            self.rail.as_str().to_string(),
            self.source_chain_id.raw_id().to_string(),
            self.destination_chain_id.raw_id().to_string(),
            self.sell_token_symbol.to_ascii_uppercase(),
            self.sell_token_address
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase(),
            self.buy_token_symbol.to_ascii_uppercase(),
            self.buy_token_address
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase(),
            self.sell_amount_decimal.trim().to_string(),
            self.expected_buy_amount_decimal.trim().to_string(),
            self.min_buy_amount_decimal.trim().to_string(),
            self.fee_decimal.trim().to_string(),
            self.slippage_bps.to_string(),
            self.price_impact_bps.to_string(),
            self.chainlink_oracle.feed_address.to_ascii_lowercase(),
            self.chainlink_oracle.pair_label.clone(),
            self.chainlink_oracle
                .reference_rate_decimal
                .trim()
                .to_string(),
            self.chainlink_oracle.updated_at_unix.to_string(),
            self.chainlink_oracle.heartbeat_seconds.to_string(),
            self.chainlink_oracle.round_id.clone().unwrap_or_default(),
            self.isolated_tor_circuit_id.clone().unwrap_or_default(),
            self.router_address
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase(),
            self.recipient_address
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase(),
            self.expires_at_unix.to_string(),
        ];
        let payload = fields.join(CANONICAL_FIELD_SEPARATOR);
        hex::encode(Sha256::digest(payload.as_bytes()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase3RejectionItemDto {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapVerificationDto {
    pub approved: bool,
    pub reasons: Vec<Phase3RejectionItemDto>,
    pub verified_quote_sha256: Option<String>,
    pub oracle_deviation_bps: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapQuoteResponseDto {
    pub status: Phase2DataStatus,
    pub reason: Option<String>,
    pub quote: Option<PrivateSwapQuoteDto>,
    pub verification: Option<PrivateSwapVerificationDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapExecuteRequestDto {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(default, alias = "isolated_tor_circuit_id")]
    pub isolated_tor_circuit_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSwapExecuteResponseDto {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(alias = "tx_hash")]
    pub tx_hash: String,
    pub status: String,
    #[serde(alias = "submitted_at_unix")]
    pub submitted_at_unix: i64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "destination_deposit_address"
    )]
    pub destination_deposit_address: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "activation_tx_hash"
    )]
    pub activation_tx_hash: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "activation_status"
    )]
    pub activation_status: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct SwapVerificationPolicy {
    pub hard_max_slippage_bps: i32,
    pub max_price_impact_bps: i32,
    pub max_oracle_deviation_bps: i32,
    pub require_isolated_tor_circuit: bool,
}

impl Default for SwapVerificationPolicy {
    fn default() -> Self {
        Self {
            hard_max_slippage_bps: HARD_MAX_SLIPPAGE_BPS,
            max_price_impact_bps: MAX_PRICE_IMPACT_BPS,
            max_oracle_deviation_bps: MAX_ORACLE_DEVIATION_BPS,
            require_isolated_tor_circuit: true,
        }
    }
}

fn push_reason(reasons: &mut Vec<Phase3RejectionItemDto>, code: &str, message: impl Into<String>) {
    reasons.push(Phase3RejectionItemDto {
        code: code.to_string(),
        message: message.into(),
    });
}

fn valid_tor_circuit_id(circuit: Option<&str>) -> bool {
    let trimmed = circuit.unwrap_or("").trim();
    trimmed.len() >= 8 && !trimmed.chars().any(char::is_whitespace)
}

/// Independent Rust-side fail-closed verifier for CoW / Across / CCTP private swap quotes.
pub fn verify_private_swap_quote(
    quote: &PrivateSwapQuoteDto,
    request: &PrivateSwapQuoteRequestDto,
    profile: CoreSecurityProfile,
    token_tor_enabled: bool,
    consumed_quote_hashes: &HashSet<String>,
    now_unix: i64,
    policy: SwapVerificationPolicy,
) -> PrivateSwapVerificationDto {
    let mut reasons = Vec::new();
    let mut oracle_deviation_bps = None;

    // 1. SecurityProfile enforcement.
    if !profile.allows_any_cloud() {
        push_reason(
            &mut reasons,
            "profile_blocked",
            "Swaps are blocked under 'Local PC only'. Switch Allowed connections in General.",
        );
    }

    // 2. Chain & token matching.
    if quote.source_chain_id != request.source_chain_id {
        push_reason(
            &mut reasons,
            "source_chain_mismatch",
            format!(
                "Quote source chain ({}) does not match requested chain ({}).",
                quote.source_chain_id.display_name(),
                request.source_chain_id.display_name()
            ),
        );
    }
    if quote.destination_chain_id != request.destination_chain_id {
        push_reason(
            &mut reasons,
            "destination_chain_mismatch",
            format!(
                "Quote destination chain ({}) does not match requested chain ({}).",
                quote.destination_chain_id.display_name(),
                request.destination_chain_id.display_name()
            ),
        );
    }
    if !quote
        .sell_token_symbol
        .eq_ignore_ascii_case(request.sell_token_symbol.trim())
    {
        push_reason(
            &mut reasons,
            "sell_token_mismatch",
            format!(
                "Quote sell token ({}) does not match requested token ({}).",
                quote.sell_token_symbol, request.sell_token_symbol
            ),
        );
    }
    if !quote
        .buy_token_symbol
        .eq_ignore_ascii_case(request.buy_token_symbol.trim())
    {
        push_reason(
            &mut reasons,
            "buy_token_mismatch",
            format!(
                "Quote buy token ({}) does not match requested token ({}).",
                quote.buy_token_symbol, request.buy_token_symbol
            ),
        );
    }
    if let Some(req_addr) = request.sell_token_address.as_deref()
        && !req_addr.trim().is_empty()
        && quote
            .sell_token_address
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            != Some(req_addr.trim().to_ascii_lowercase())
    {
        push_reason(
            &mut reasons,
            "sell_token_address_mismatch",
            "Quote sell token contract address does not match the requested asset.",
        );
    }
    if let Some(req_addr) = request.buy_token_address.as_deref()
        && !req_addr.trim().is_empty()
        && quote
            .buy_token_address
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            != Some(req_addr.trim().to_ascii_lowercase())
    {
        push_reason(
            &mut reasons,
            "buy_token_address_mismatch",
            "Quote buy token contract address does not match the requested asset.",
        );
    }

    // 3. Strict EIP-55 address validation on all present addresses.
    for (field, maybe_addr) in [
        ("sellTokenAddress", quote.sell_token_address.as_deref()),
        ("buyTokenAddress", quote.buy_token_address.as_deref()),
        ("routerAddress", quote.router_address.as_deref()),
        ("recipientAddress", quote.recipient_address.as_deref()),
    ] {
        if let Some(addr) = maybe_addr
            && !addr.trim().is_empty()
            && !is_valid_eip55_address(addr, false)
        {
            push_reason(
                &mut reasons,
                "invalid_eip55_address",
                format!("Invalid or bad EIP-55 checksum for {field} ({addr})."),
            );
        }
    }
    if let Some(req_recip) = request.recipient_address.as_deref()
        && !req_recip.trim().is_empty()
        && quote
            .recipient_address
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            != Some(req_recip.trim().to_ascii_lowercase())
    {
        push_reason(
            &mut reasons,
            "recipient_mismatch",
            "Quote recipient address does not match the requested recipient.",
        );
    }

    // 4. Exact fixed-point numeric parsing & sell amount match.
    let req_sell = parse_decimal_e18(&request.sell_amount_decimal);
    let quote_sell = parse_decimal_e18(&quote.sell_amount_decimal);
    let expected_buy = parse_decimal_e18(&quote.expected_buy_amount_decimal);
    let min_buy = parse_decimal_e18(&quote.min_buy_amount_decimal);
    let fee = parse_decimal_e18(&quote.fee_decimal);

    match (req_sell, quote_sell) {
        (Some(rs), Some(qs)) if rs > 0 && qs > 0 => {
            if rs != qs {
                push_reason(
                    &mut reasons,
                    "sell_amount_mismatch",
                    format!(
                        "Quote sell amount ({}) does not match requested amount ({}).",
                        quote.sell_amount_decimal, request.sell_amount_decimal
                    ),
                );
            }
        }
        _ => push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Sell amount must be a positive decimal number.",
        ),
    }
    if expected_buy.is_none_or(|v| v == 0) {
        push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Expected buy amount must be a positive decimal number.",
        );
    }
    if min_buy.is_none_or(|v| v == 0) {
        push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Minimum received amount must be a positive decimal number.",
        );
    }
    if fee.is_none() {
        push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Fee amount must be a non-negative decimal number.",
        );
    }

    // 5. Slippage ceiling, price impact ceiling, and minBuy floor.
    let effective_ceiling_bps = request
        .max_slippage_bps
        .clamp(0, policy.hard_max_slippage_bps);
    if request.max_slippage_bps < 0 || request.max_slippage_bps > policy.hard_max_slippage_bps {
        push_reason(
            &mut reasons,
            "slippage_exceeds_ceiling",
            format!(
                "Requested slippage ({:.2}%) exceeds Cloak's {:.2}% hard ceiling.",
                f64::from(request.max_slippage_bps) / 100.0,
                f64::from(policy.hard_max_slippage_bps) / 100.0
            ),
        );
    }
    if quote.slippage_bps < 0 || quote.slippage_bps > effective_ceiling_bps {
        push_reason(
            &mut reasons,
            "slippage_exceeds_ceiling",
            format!(
                "Quote slippage ({:.2}%) exceeds allowed ceiling ({:.2}%).",
                f64::from(quote.slippage_bps) / 100.0,
                f64::from(effective_ceiling_bps) / 100.0
            ),
        );
    }
    if quote.price_impact_bps < 0 || quote.price_impact_bps > policy.max_price_impact_bps {
        push_reason(
            &mut reasons,
            "price_impact_exceeds_ceiling",
            format!(
                "Price impact ({:.2}%) exceeds Cloak's {:.2}% safety ceiling.",
                f64::from(quote.price_impact_bps) / 100.0,
                f64::from(policy.max_price_impact_bps) / 100.0
            ),
        );
    }
    if let (Some(exp), Some(min_b)) = (expected_buy, min_buy)
        && exp > 0
        && min_b > 0
    {
        let keep_bps = u128::try_from(10_000 - effective_ceiling_bps).unwrap_or(0);
        if let Some(floor) = mul_div_u128(exp, keep_bps, 10_000)
            && min_b < floor
        {
            push_reason(
                &mut reasons,
                "min_buy_below_slippage_floor",
                format!(
                    "Minimum received ({}) is below the slippage floor ({}).",
                    quote.min_buy_amount_decimal,
                    format_e18_compact(floor)
                ),
            );
        }
    }

    // 6. Chainlink oracle validation: EIP-55 feed, freshness, future skew, downward divergence.
    let oracle = &quote.chainlink_oracle;
    if !is_valid_eip55_address(&oracle.feed_address, false) {
        push_reason(
            &mut reasons,
            "invalid_eip55_address",
            format!(
                "Invalid or bad EIP-55 checksum for chainlinkOracle.feedAddress ({}).",
                oracle.feed_address
            ),
        );
    }
    if oracle.is_future_skewed(now_unix) {
        push_reason(
            &mut reasons,
            "oracle_future_skew",
            format!(
                "Chainlink oracle timestamp is {}s in the future and cannot be trusted.",
                oracle.future_skew_seconds(now_unix)
            ),
        );
    } else if oracle.is_stale(now_unix) {
        push_reason(
            &mut reasons,
            "oracle_stale",
            format!(
                "Chainlink oracle is stale ({}s old; max heartbeat {}s).",
                oracle.age_seconds(now_unix),
                oracle.heartbeat_seconds
            ),
        );
    }

    if let Some(rate) = parse_decimal_e18(&oracle.reference_rate_decimal)
        && rate > 0
    {
        if let (Some(qs), Some(exp)) = (quote_sell, expected_buy)
            && qs > 0
            && exp > 0
            && let Some(fair_buy) = mul_e18(qs, rate)
            && let Some(dev_bps) = shortfall_bps_ceil(fair_buy, exp)
        {
            oracle_deviation_bps = Some(dev_bps);
            if dev_bps > policy.max_oracle_deviation_bps {
                push_reason(
                    &mut reasons,
                    "oracle_rate_divergence",
                    format!(
                        "Quoted output diverges {:.2}% below Chainlink reference rate (max {:.2}%).",
                        f64::from(dev_bps) / 100.0,
                        f64::from(policy.max_oracle_deviation_bps) / 100.0
                    ),
                );
            }
        }
    } else {
        push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Chainlink reference rate must be a positive decimal number.",
        );
    }

    // 7. Isolated Tor circuit enforcement.
    let must_require_tor = profile.enforces_tor_and_cover()
        || token_tor_enabled
        || policy.require_isolated_tor_circuit;
    if must_require_tor && !valid_tor_circuit_id(quote.isolated_tor_circuit_id.as_deref()) {
        push_reason(
            &mut reasons,
            "missing_isolated_tor_circuit",
            "An isolated Tor circuit is required before executing a private swap.",
        );
    }

    // 8. Expiration check.
    if now_unix >= quote.expires_at_unix {
        push_reason(
            &mut reasons,
            "quote_expired",
            "This swap quote has expired. Request a fresh quote before confirming.",
        );
    }

    // 9. Canonical SHA-256 digest binding & single-use replay guard.
    let expected_hash = quote.compute_canonical_sha256();
    let provided_hash = quote.exact_quote_sha256.trim().to_ascii_lowercase();
    if provided_hash != expected_hash {
        push_reason(
            &mut reasons,
            "quote_hash_mismatch",
            "Quote integrity digest (exactQuoteSha256) does not match the quoted terms.",
        );
    } else if consumed_quote_hashes.contains(&expected_hash) {
        push_reason(
            &mut reasons,
            "quote_already_consumed",
            "This quote hash was already submitted. Request a fresh quote.",
        );
    }

    let approved = reasons.is_empty();
    PrivateSwapVerificationDto {
        approved,
        reasons,
        verified_quote_sha256: approved.then_some(expected_hash),
        oracle_deviation_bps,
    }
}

// ---------------------------------------------------------------------------
// 1-Click "Fund Private AI From Shielded Pool" DTOs & Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrivateAiFundingTarget {
    ZkapiEth,
    VeniceBaseUsdc,
    BoundlessTempoUsdce,
}

impl PrivateAiFundingTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ZkapiEth => "zkapiEth",
            Self::VeniceBaseUsdc => "veniceBaseUsdc",
            Self::BoundlessTempoUsdce => "boundlessTempoUsdce",
        }
    }

    pub fn destination_chain_id(self) -> ShieldedChainId {
        match self {
            Self::ZkapiEth => ShieldedChainId::Ethereum,
            Self::VeniceBaseUsdc => ShieldedChainId::Base,
            Self::BoundlessTempoUsdce => ShieldedChainId::Tempo,
        }
    }

    pub fn destination_token_symbol(self) -> &'static str {
        match self {
            Self::ZkapiEth => "ETH",
            Self::VeniceBaseUsdc => "USDC",
            Self::BoundlessTempoUsdce => "USDC.e",
        }
    }

    pub fn is_allowed(self, profile: CoreSecurityProfile) -> bool {
        match self {
            Self::ZkapiEth => profile.allows_zkapi(),
            Self::VeniceBaseUsdc | Self::BoundlessTempoUsdce => profile.allows_token_inference(),
        }
    }
}

impl Serialize for PrivateAiFundingTarget {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PrivateAiFundingTarget {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let norm: String = raw
            .chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match norm.as_str() {
            "zkapieth" | "zkapi" => Ok(Self::ZkapiEth),
            "venicebaseusdc" | "veniceusdc" | "venice" => Ok(Self::VeniceBaseUsdc),
            "boundlesstempousdce" | "boundlessusdce" | "tempo" | "boundless" => {
                Ok(Self::BoundlessTempoUsdce)
            }
            _ => Err(serde::de::Error::custom(format!(
                "unknown PrivateAiFundingTarget '{raw}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAiFundQuoteRequestDto {
    pub target: PrivateAiFundingTarget,
    #[serde(alias = "source_chain_id")]
    pub source_chain_id: ShieldedChainId,
    #[serde(alias = "source_token_symbol")]
    pub source_token_symbol: String,
    #[serde(default, alias = "source_token_address")]
    pub source_token_address: Option<String>,
    #[serde(alias = "source_amount_decimal")]
    pub source_amount_decimal: String,
    #[serde(alias = "max_slippage_bps")]
    pub max_slippage_bps: i32,
    #[serde(default = "default_true", alias = "require_isolated_tor_circuit")]
    pub require_isolated_tor_circuit: bool,
    /// Optional Phase 4 destination deposit address (EIP-55, distinct from main EOA)
    /// for automatic provider activation after ephemeral vault funding.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "destination_deposit_address"
    )]
    pub destination_deposit_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAiFundQuoteDto {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    pub target: PrivateAiFundingTarget,
    #[serde(alias = "source_chain_id")]
    pub source_chain_id: ShieldedChainId,
    #[serde(alias = "destination_chain_id")]
    pub destination_chain_id: ShieldedChainId,
    #[serde(alias = "source_token_symbol")]
    pub source_token_symbol: String,
    #[serde(default, alias = "source_token_address")]
    pub source_token_address: Option<String>,
    #[serde(alias = "source_amount_decimal")]
    pub source_amount_decimal: String,
    #[serde(alias = "destination_token_symbol")]
    pub destination_token_symbol: String,
    #[serde(alias = "fresh_ephemeral_address")]
    pub fresh_ephemeral_address: String,
    #[serde(alias = "address_index")]
    pub address_index: u32,
    #[serde(alias = "isolated_tor_circuit_id")]
    pub isolated_tor_circuit_id: String,
    #[serde(alias = "route_summary")]
    pub route_summary: String,
    #[serde(alias = "estimated_ai_credits_usd")]
    pub estimated_ai_credits_usd: String,
    #[serde(alias = "min_received_decimal")]
    pub min_received_decimal: String,
    #[serde(alias = "fee_decimal")]
    pub fee_decimal: String,
    #[serde(alias = "chainlink_reference_rate_decimal")]
    pub chainlink_reference_rate_decimal: String,
    #[serde(alias = "chainlink_oracle")]
    pub chainlink_oracle: ChainlinkOracleReferenceDto,
    #[serde(alias = "expires_at_unix")]
    pub expires_at_unix: i64,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(default, alias = "privacy_guarantees")]
    pub privacy_guarantees: Vec<String>,
    #[serde(default, alias = "residual_risks")]
    pub residual_risks: Vec<String>,
    /// Optional Phase 4 provider deposit address bound as field #25 when non-empty.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "destination_deposit_address"
    )]
    pub destination_deposit_address: Option<String>,
}

impl PrivateAiFundQuoteDto {
    /// Canonical SHA-256 hex digest matching macOS Phase 3A & Phase 4B (`cloak.private_ai_fund_quote.v1`).
    /// Keeps the exact 24-field vector when `destination_deposit_address` is absent/empty, and
    /// appends `destination_deposit_address.to_ascii_lowercase()` as field #25 when present.
    pub fn compute_canonical_sha256(&self) -> String {
        let mut fields = vec![
            "cloak.private_ai_fund_quote.v1".to_string(),
            self.quote_id.clone(),
            self.target.as_str().to_string(),
            self.source_chain_id.raw_id().to_string(),
            self.destination_chain_id.raw_id().to_string(),
            self.source_token_symbol.to_ascii_uppercase(),
            self.source_token_address
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase(),
            self.source_amount_decimal.trim().to_string(),
            self.destination_token_symbol.to_ascii_uppercase(),
            self.fresh_ephemeral_address.to_ascii_lowercase(),
            self.address_index.to_string(),
            self.isolated_tor_circuit_id.trim().to_string(),
            self.route_summary.clone(),
            self.estimated_ai_credits_usd.trim().to_string(),
            self.min_received_decimal.trim().to_string(),
            self.fee_decimal.trim().to_string(),
            self.chainlink_reference_rate_decimal.trim().to_string(),
            self.chainlink_oracle.feed_address.to_ascii_lowercase(),
            self.chainlink_oracle.pair_label.clone(),
            self.chainlink_oracle
                .reference_rate_decimal
                .trim()
                .to_string(),
            self.chainlink_oracle.updated_at_unix.to_string(),
            self.chainlink_oracle.heartbeat_seconds.to_string(),
            self.chainlink_oracle.round_id.clone().unwrap_or_default(),
            self.expires_at_unix.to_string(),
        ];
        if let Some(dest) = self
            .destination_deposit_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fields.push(dest.to_ascii_lowercase());
        }
        let payload = fields.join(CANONICAL_FIELD_SEPARATOR);
        hex::encode(Sha256::digest(payload.as_bytes()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAiFundVerificationDto {
    pub approved: bool,
    pub reasons: Vec<Phase3RejectionItemDto>,
    pub verified_quote_sha256: Option<String>,
    pub normalized_ephemeral_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAiFundQuoteResponseDto {
    pub status: Phase2DataStatus,
    pub reason: Option<String>,
    pub quote: Option<PrivateAiFundQuoteDto>,
    pub verification: Option<PrivateAiFundVerificationDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAiFundExecuteRequestDto {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(alias = "fresh_ephemeral_address")]
    pub fresh_ephemeral_address: String,
    #[serde(alias = "isolated_tor_circuit_id")]
    pub isolated_tor_circuit_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAiFundExecuteResponseDto {
    #[serde(alias = "quote_id")]
    pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")]
    pub exact_quote_sha256: String,
    #[serde(alias = "fresh_ephemeral_address")]
    pub fresh_ephemeral_address: String,
    #[serde(alias = "tx_hash")]
    pub tx_hash: String,
    pub status: String,
    #[serde(alias = "submitted_at_unix")]
    pub submitted_at_unix: i64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "destination_deposit_address"
    )]
    pub destination_deposit_address: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "activation_tx_hash"
    )]
    pub activation_tx_hash: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "activation_status"
    )]
    pub activation_status: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct AiFundVerificationPolicy {
    pub hard_max_slippage_bps: i32,
    pub max_fee_ratio_bps: i32,
    pub max_oracle_spread_bps: i32,
    pub require_isolated_tor_circuit: bool,
}

impl Default for AiFundVerificationPolicy {
    fn default() -> Self {
        Self {
            hard_max_slippage_bps: HARD_MAX_SLIPPAGE_BPS,
            max_fee_ratio_bps: MAX_AI_FEE_RATIO_BPS,
            max_oracle_spread_bps: MAX_AI_ORACLE_SPREAD_BPS,
            require_isolated_tor_circuit: true,
        }
    }
}

/// Independent Rust-side fail-closed verifier for 1-click "Fund Private AI From Shielded Pool".
#[allow(clippy::too_many_arguments)]
pub fn verify_private_ai_fund_quote(
    quote: &PrivateAiFundQuoteDto,
    request: &PrivateAiFundQuoteRequestDto,
    profile: CoreSecurityProfile,
    token_tor_enabled: bool,
    previously_used_ephemeral_addresses: &HashSet<String>,
    known_public_eoas: &HashSet<String>,
    consumed_quote_hashes: &HashSet<String>,
    now_unix: i64,
    policy: AiFundVerificationPolicy,
) -> PrivateAiFundVerificationDto {
    let mut reasons = Vec::new();

    // 1. SecurityProfile enforcement.
    if !request.target.is_allowed(profile) {
        push_reason(
            &mut reasons,
            "profile_blocked",
            "This AI funding rail is blocked by your current Allowed connections profile.",
        );
    }

    // 2. Isolated Tor circuit enforcement.
    let must_isolate_tor = profile.enforces_tor_and_cover()
        || token_tor_enabled
        || request.require_isolated_tor_circuit
        || policy.require_isolated_tor_circuit;
    if must_isolate_tor && !valid_tor_circuit_id(Some(&quote.isolated_tor_circuit_id)) {
        push_reason(
            &mut reasons,
            "missing_isolated_tor_circuit",
            "An isolated Tor circuit is required for Private AI funding.",
        );
    }

    // 3. Fresh ephemeral address validation: strict EIP-55 + zero reuse + zero EOA collision.
    let normalized_ephemeral = normalize_eip55_address(&quote.fresh_ephemeral_address, false);
    if let Some(ref norm) = normalized_ephemeral {
        if previously_used_ephemeral_addresses.contains(norm) {
            push_reason(
                &mut reasons,
                "ephemeral_address_reused",
                format!(
                    "Ephemeral deposit address {} was already used. Every Private AI funding event requires a fresh one-time address.",
                    quote.fresh_ephemeral_address
                ),
            );
        }
        if known_public_eoas.contains(norm) {
            push_reason(
                &mut reasons,
                "ephemeral_address_matches_public_eoa",
                "Refused: ephemeral deposit address matches one of your public wallet addresses.",
            );
        }
    } else {
        push_reason(
            &mut reasons,
            "invalid_eip55_address",
            format!(
                "Invalid or bad EIP-55 checksum for freshEphemeralAddress ({}).",
                quote.fresh_ephemeral_address
            ),
        );
    }

    // 4. Target, chain, token, and amount matching.
    if quote.target != request.target {
        push_reason(
            &mut reasons,
            "target_mismatch",
            "Quote AI target does not match the requested AI provider.",
        );
    }
    if quote.source_chain_id != request.source_chain_id {
        push_reason(
            &mut reasons,
            "source_chain_mismatch",
            "Quote source chain does not match the requested chain.",
        );
    }
    if quote.destination_chain_id != request.target.destination_chain_id() {
        push_reason(
            &mut reasons,
            "destination_chain_mismatch",
            format!(
                "Quote destination chain ({}) does not match {}'s canonical chain ({}).",
                quote.destination_chain_id.display_name(),
                request.target.as_str(),
                request.target.destination_chain_id().display_name()
            ),
        );
    }
    if !quote
        .source_token_symbol
        .eq_ignore_ascii_case(request.source_token_symbol.trim())
    {
        push_reason(
            &mut reasons,
            "source_token_mismatch",
            "Quote source token does not match the requested source asset.",
        );
    }
    if !quote
        .destination_token_symbol
        .eq_ignore_ascii_case(request.target.destination_token_symbol())
    {
        push_reason(
            &mut reasons,
            "destination_token_mismatch",
            "Quote destination token does not match the selected AI rail.",
        );
    }
    if let Some(addr) = quote.source_token_address.as_deref()
        && !addr.trim().is_empty()
        && !is_valid_eip55_address(addr, false)
    {
        push_reason(
            &mut reasons,
            "invalid_eip55_address",
            format!("Invalid or bad EIP-55 checksum for sourceTokenAddress ({addr})."),
        );
    }

    // 4b. Optional Phase 4 destinationDepositAddress validation (strict EIP-55, != main EOA, matches request).
    if let Some(dest) = quote
        .destination_deposit_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(norm_dest) = normalize_eip55_address(dest, false) {
            if known_public_eoas.contains(&norm_dest) {
                push_reason(
                    &mut reasons,
                    "destination_deposit_matches_public_eoa",
                    "Refused: destination deposit address matches one of your public wallet addresses.",
                );
            }
            if let Some(req_dest) = request
                .destination_deposit_address
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !dest.eq_ignore_ascii_case(req_dest)
            {
                push_reason(
                    &mut reasons,
                    "destination_deposit_mismatch",
                    "Quote destination deposit address does not match the requested provider deposit address.",
                );
            }
        } else {
            push_reason(
                &mut reasons,
                "invalid_eip55_address",
                format!("Invalid or bad EIP-55 checksum for destinationDepositAddress ({dest})."),
            );
        }
    } else if let Some(req_dest) = request
        .destination_deposit_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        push_reason(
            &mut reasons,
            "destination_deposit_mismatch",
            format!("Quote omitted requested destinationDepositAddress ({req_dest})."),
        );
    }

    // 5. Exact amounts, fee cap, and Chainlink oracle + safety floor check.
    let req_amount = parse_decimal_e18(&request.source_amount_decimal);
    let quote_amount = parse_decimal_e18(&quote.source_amount_decimal);
    let min_received = parse_decimal_e18(&quote.min_received_decimal);
    let fee = parse_decimal_e18(&quote.fee_decimal);

    match (req_amount, quote_amount) {
        (Some(ra), Some(qa)) if ra > 0 && qa > 0 => {
            if ra != qa {
                push_reason(
                    &mut reasons,
                    "source_amount_mismatch",
                    "Quote source amount does not match the requested amount.",
                );
            }
        }
        _ => push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Source amount must be a positive decimal number.",
        ),
    }
    if min_received.is_none_or(|v| v == 0) {
        push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Minimum received amount must be a positive decimal number.",
        );
    }
    if fee.is_none() {
        push_reason(
            &mut reasons,
            "invalid_numeric_field",
            "Fee amount must be a non-negative decimal number.",
        );
    }
    if request.max_slippage_bps < 0 || request.max_slippage_bps > policy.hard_max_slippage_bps {
        push_reason(
            &mut reasons,
            "slippage_exceeds_ceiling",
            format!(
                "Requested slippage ({:.2}%) exceeds Cloak's {:.2}% hard ceiling.",
                f64::from(request.max_slippage_bps) / 100.0,
                f64::from(policy.hard_max_slippage_bps) / 100.0
            ),
        );
    }
    if let (Some(qa), Some(f)) = (quote_amount, fee)
        && qa > 0
        && let Some(fee_bps) = mul_div_u128(f, 10_000, qa)
        && i32::try_from(fee_bps).unwrap_or(i32::MAX) > policy.max_fee_ratio_bps
    {
        push_reason(
            &mut reasons,
            "fee_exceeds_ceiling",
            format!(
                "Estimated funding fee exceeds Cloak's {:.2}% safety cap.",
                f64::from(policy.max_fee_ratio_bps) / 100.0
            ),
        );
    }

    let oracle = &quote.chainlink_oracle;
    if !is_valid_eip55_address(&oracle.feed_address, false) {
        push_reason(
            &mut reasons,
            "invalid_eip55_address",
            format!(
                "Invalid or bad EIP-55 checksum for chainlinkOracle.feedAddress ({}).",
                oracle.feed_address
            ),
        );
    }
    if oracle.is_future_skewed(now_unix) {
        push_reason(
            &mut reasons,
            "oracle_future_skew",
            format!(
                "Chainlink oracle timestamp is {}s in the future and cannot be trusted.",
                oracle.future_skew_seconds(now_unix)
            ),
        );
    } else if oracle.is_stale(now_unix) {
        push_reason(
            &mut reasons,
            "oracle_stale",
            format!(
                "Chainlink oracle is stale ({}s old; max heartbeat {}s).",
                oracle.age_seconds(now_unix),
                oracle.heartbeat_seconds
            ),
        );
    }

    let oracle_rate = parse_decimal_e18(&oracle.reference_rate_decimal);
    let top_rate = parse_decimal_e18(&quote.chainlink_reference_rate_decimal);
    if oracle_rate.is_none_or(|r| r == 0) || top_rate != oracle_rate {
        push_reason(
            &mut reasons,
            "oracle_rate_mismatch",
            "Chainlink reference rate is missing or inconsistent with the oracle attestation.",
        );
    } else if let (Some(qa), Some(f), Some(rate), Some(min_r)) =
        (quote_amount, fee, oracle_rate, min_received)
        && qa > f
    {
        let net_source = qa - f;
        if let Some(fair_dest) = mul_e18(net_source, rate) {
            let tol_bps = request
                .max_slippage_bps
                .clamp(0, policy.hard_max_slippage_bps)
                .saturating_add(policy.max_oracle_spread_bps);
            let keep_bps = u128::try_from((10_000 - tol_bps).max(0)).unwrap_or(0);
            if let Some(floor) = mul_div_u128(fair_dest, keep_bps, 10_000)
                && min_r < floor
            {
                push_reason(
                    &mut reasons,
                    "min_received_below_oracle_floor",
                    format!(
                        "Minimum received ({}) is below the Chainlink + fee/slippage safety floor ({}).",
                        quote.min_received_decimal,
                        format_e18_compact(floor)
                    ),
                );
            }
        }
    }

    // 6. Expiration.
    if now_unix >= quote.expires_at_unix {
        push_reason(
            &mut reasons,
            "quote_expired",
            "This Private AI funding quote has expired. Request a fresh quote before confirming.",
        );
    }

    // 7. Canonical SHA-256 digest binding & single-use replay guard.
    let expected_hash = quote.compute_canonical_sha256();
    let provided_hash = quote.exact_quote_sha256.trim().to_ascii_lowercase();
    if provided_hash != expected_hash {
        push_reason(
            &mut reasons,
            "quote_hash_mismatch",
            "Quote integrity digest (exactQuoteSha256) does not match the quoted terms.",
        );
    } else if consumed_quote_hashes.contains(&expected_hash) {
        push_reason(
            &mut reasons,
            "quote_already_consumed",
            "This funding quote was already submitted. Request a fresh quote.",
        );
    }

    let approved = reasons.is_empty();
    PrivateAiFundVerificationDto {
        approved,
        reasons,
        verified_quote_sha256: approved.then_some(expected_hash),
        normalized_ephemeral_address: approved.then_some(normalized_ephemeral).flatten(),
    }
}

// ---------------------------------------------------------------------------
// Persisted Single-Use Replay & Ephemeral Address Ledger (Owner-Only Disk)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPhase3Ledger {
    #[serde(default)]
    consumed_quote_hashes: Vec<String>,
    #[serde(default)]
    used_ephemeral_addresses: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CachedSwapQuote {
    pub request: PrivateSwapQuoteRequestDto,
    pub quote: PrivateSwapQuoteDto,
}

#[derive(Debug, Clone)]
pub struct CachedAiFundQuote {
    pub request: PrivateAiFundQuoteRequestDto,
    pub quote: PrivateAiFundQuoteDto,
}

struct LedgerInner {
    consumed_quote_hashes: HashSet<String>,
    used_ephemeral_addresses: HashSet<String>,
    pending_swaps: HashMap<String, CachedSwapQuote>,
    pending_ai_funds: HashMap<String, CachedAiFundQuote>,
}

/// Manages single-use quote binding, replay protection, and monotonic non-reuse
/// of ephemeral Private AI deposit addresses across restarts.
pub struct Phase3ExecutionLedger {
    file_path: PathBuf,
    inner: Mutex<LedgerInner>,
}

impl Phase3ExecutionLedger {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("Shielded Wallet").join("phase3-ledger.json");
        let persisted: PersistedPhase3Ledger = fs::read(&file_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();

        let consumed_quote_hashes = persisted
            .consumed_quote_hashes
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        let used_ephemeral_addresses = persisted
            .used_ephemeral_addresses
            .into_iter()
            .map(|a| a.trim().to_ascii_lowercase())
            .filter(|a| !a.is_empty())
            .collect();

        Self {
            file_path,
            inner: Mutex::new(LedgerInner {
                consumed_quote_hashes,
                used_ephemeral_addresses,
                pending_swaps: HashMap::new(),
                pending_ai_funds: HashMap::new(),
            }),
        }
    }

    pub fn consumed_quote_hashes(&self) -> HashSet<String> {
        self.inner
            .lock()
            .map(|g| g.consumed_quote_hashes.clone())
            .unwrap_or_default()
    }

    pub fn used_ephemeral_addresses(&self) -> HashSet<String> {
        self.inner
            .lock()
            .map(|g| g.used_ephemeral_addresses.clone())
            .unwrap_or_default()
    }

    pub fn cache_swap_quote(
        &self,
        request: PrivateSwapQuoteRequestDto,
        quote: PrivateSwapQuoteDto,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard
                .pending_swaps
                .insert(quote.quote_id.clone(), CachedSwapQuote { request, quote });
        }
    }

    pub fn get_swap_quote(&self, quote_id: &str) -> Option<CachedSwapQuote> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.pending_swaps.get(quote_id).cloned())
    }

    pub fn cache_ai_fund_quote(
        &self,
        request: PrivateAiFundQuoteRequestDto,
        quote: PrivateAiFundQuoteDto,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard
                .pending_ai_funds
                .insert(quote.quote_id.clone(), CachedAiFundQuote { request, quote });
        }
    }

    pub fn get_ai_fund_quote(&self, quote_id: &str) -> Option<CachedAiFundQuote> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.pending_ai_funds.get(quote_id).cloned())
    }

    pub fn mark_swap_consumed(&self, quote_id: &str, quote_sha256: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.pending_swaps.remove(quote_id);
            guard
                .consumed_quote_hashes
                .insert(quote_sha256.trim().to_ascii_lowercase());
            self.persist_locked(&guard);
        }
    }

    pub fn mark_ai_fund_consumed(
        &self,
        quote_id: &str,
        quote_sha256: &str,
        ephemeral_address: &str,
    ) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.pending_ai_funds.remove(quote_id);
            guard
                .consumed_quote_hashes
                .insert(quote_sha256.trim().to_ascii_lowercase());
            guard
                .used_ephemeral_addresses
                .insert(ephemeral_address.trim().to_ascii_lowercase());
            self.persist_locked(&guard);
        }
    }

    pub fn clear_pending(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.pending_swaps.clear();
            guard.pending_ai_funds.clear();
        }
    }

    fn persist_locked(&self, guard: &LedgerInner) {
        let mut hashes: Vec<String> = guard.consumed_quote_hashes.iter().cloned().collect();
        hashes.sort();
        let mut addrs: Vec<String> = guard.used_ephemeral_addresses.iter().cloned().collect();
        addrs.sort();
        let payload = PersistedPhase3Ledger {
            consumed_quote_hashes: hashes,
            used_ephemeral_addresses: addrs,
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
            let _ = write_owner_only_atomically(&self.file_path, &bytes);
        }
    }
}

// ---------------------------------------------------------------------------
// Comprehensive Fail-Closed Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const ZERO_EVM_ADDRESS: &str = "0x0000000000000000000000000000000000000000";
    const ETH_USD_CHAINLINK_FEED: &str = "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419";
    const USDC_MAINNET: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
    const WETH_MAINNET: &str = "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2";
    const COW_SETTLEMENT: &str = "0x9008D19f58AAbD9eD0D60971565AA8510560ab41";
    const FRESH_EPHEMERAL: &str = "0x742d35Cc6634C0532925a3b844Bc454e4438f44e";
    const USER_PUBLIC_EOA: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";

    fn sample_swap_request() -> PrivateSwapQuoteRequestDto {
        PrivateSwapQuoteRequestDto {
            source_chain_id: ShieldedChainId::Ethereum,
            destination_chain_id: ShieldedChainId::Base,
            sell_token_symbol: "USDC".to_string(),
            sell_token_address: Some(USDC_MAINNET.to_string()),
            buy_token_symbol: "ETH".to_string(),
            buy_token_address: Some(WETH_MAINNET.to_string()),
            sell_amount_decimal: "2500".to_string(),
            max_slippage_bps: 50,
            preferred_rail: Some(ShieldedBridgeRail::Across),
            recipient_address: None,
        }
    }

    fn sample_swap_quote(now_unix: i64) -> PrivateSwapQuoteDto {
        let mut q = PrivateSwapQuoteDto {
            quote_id: "swap-q-1".to_string(),
            rail: ShieldedBridgeRail::Across,
            source_chain_id: ShieldedChainId::Ethereum,
            destination_chain_id: ShieldedChainId::Base,
            sell_token_symbol: "USDC".to_string(),
            sell_token_address: Some(USDC_MAINNET.to_string()),
            buy_token_symbol: "ETH".to_string(),
            buy_token_address: Some(WETH_MAINNET.to_string()),
            sell_amount_decimal: "2500".to_string(),
            expected_buy_amount_decimal: "0.998".to_string(),
            min_buy_amount_decimal: "0.994".to_string(),
            fee_decimal: "3.50".to_string(),
            slippage_bps: 40,
            price_impact_bps: 18,
            chainlink_oracle: ChainlinkOracleReferenceDto {
                feed_address: ETH_USD_CHAINLINK_FEED.to_string(),
                pair_label: "USDC / ETH".to_string(),
                reference_rate_decimal: "0.0004".to_string(),
                updated_at_unix: now_unix - 120,
                heartbeat_seconds: 3600,
                round_id: Some("18446744073709551617".to_string()),
            },
            isolated_tor_circuit_id: Some("tor-circ-9f8e7d6c".to_string()),
            router_address: Some(COW_SETTLEMENT.to_string()),
            recipient_address: None,
            expires_at_unix: now_unix + 120,
            exact_quote_sha256: String::new(),
        };
        q.exact_quote_sha256 = q.compute_canonical_sha256();
        q
    }

    fn sample_ai_request() -> PrivateAiFundQuoteRequestDto {
        PrivateAiFundQuoteRequestDto {
            target: PrivateAiFundingTarget::VeniceBaseUsdc,
            source_chain_id: ShieldedChainId::Ethereum,
            source_token_symbol: "USDC".to_string(),
            source_token_address: Some(USDC_MAINNET.to_string()),
            source_amount_decimal: "25".to_string(),
            max_slippage_bps: 50,
            require_isolated_tor_circuit: true,
            destination_deposit_address: None,
        }
    }

    fn sample_ai_quote(now_unix: i64) -> PrivateAiFundQuoteDto {
        let mut q = PrivateAiFundQuoteDto {
            quote_id: "ai-q-1".to_string(),
            target: PrivateAiFundingTarget::VeniceBaseUsdc,
            source_chain_id: ShieldedChainId::Ethereum,
            destination_chain_id: ShieldedChainId::Base,
            source_token_symbol: "USDC".to_string(),
            source_token_address: Some(USDC_MAINNET.to_string()),
            source_amount_decimal: "25".to_string(),
            destination_token_symbol: "USDC".to_string(),
            fresh_ephemeral_address: FRESH_EPHEMERAL.to_string(),
            address_index: 7,
            isolated_tor_circuit_id: "tor-ai-1a2b3c4d".to_string(),
            route_summary: "Ethereum Shielded USDC -> Across -> Base Ephemeral USDC".to_string(),
            estimated_ai_credits_usd: "24.65".to_string(),
            min_received_decimal: "24.50".to_string(),
            fee_decimal: "0.35".to_string(),
            chainlink_reference_rate_decimal: "1.0".to_string(),
            chainlink_oracle: ChainlinkOracleReferenceDto {
                feed_address: ETH_USD_CHAINLINK_FEED.to_string(),
                pair_label: "USDC / USD".to_string(),
                reference_rate_decimal: "1.0".to_string(),
                updated_at_unix: now_unix - 60,
                heartbeat_seconds: 3600,
                round_id: Some("991".to_string()),
            },
            expires_at_unix: now_unix + 120,
            exact_quote_sha256: String::new(),
            privacy_guarantees: vec![
                "Funded from shielded RAILGUN pool over an isolated Tor circuit.".to_string(),
            ],
            residual_risks: vec![
                "Exact deposit timing and amount remain visible on the public Base destination."
                    .to_string(),
            ],
            destination_deposit_address: None,
        };
        q.exact_quote_sha256 = q.compute_canonical_sha256();
        q
    }

    #[test]
    fn keccak256_and_eip55_match_ethereum_vectors() {
        assert_eq!(
            hex::encode(keccak256(b"")),
            "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"
        );
        assert_eq!(
            hex::encode(keccak256(b"abc")),
            "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45"
        );
        assert!(is_valid_eip55_address(ETH_USD_CHAINLINK_FEED, false));
        assert!(is_valid_eip55_address(USDC_MAINNET, false));
        assert!(is_valid_eip55_address(USER_PUBLIC_EOA, false));
        assert!(is_valid_eip55_address(
            &USDC_MAINNET.to_ascii_lowercase(),
            false
        ));
        // Corrupted single-case character must fail EIP-55 check.
        let bad_case = "0xa0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
        assert!(!is_valid_eip55_address(bad_case, false));
        // Zero address refused by default.
        assert!(!is_valid_eip55_address(ZERO_EVM_ADDRESS, false));
        assert!(is_valid_eip55_address(ZERO_EVM_ADDRESS, true));
    }

    #[test]
    fn swap_verifier_approves_valid_quote_and_rejects_every_tamper_class() {
        let now = 1_780_000_000;
        let req = sample_swap_request();
        let good = sample_swap_quote(now);
        let empty = HashSet::new();

        let res = verify_private_swap_quote(
            &good,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(res.approved, "unexpected rejection: {:?}", res.reasons);
        assert_eq!(
            res.verified_quote_sha256.as_deref(),
            Some(good.exact_quote_sha256.as_str())
        );

        // LocalOnly hard-blocks.
        let blocked = verify_private_swap_quote(
            &good,
            &req,
            CoreSecurityProfile::LocalOnly,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!blocked.approved);
        assert!(blocked.reasons.iter().any(|r| r.code == "profile_blocked"));

        // Slippage overrun rejected.
        let mut high_slip = good.clone();
        high_slip.slippage_bps = 120;
        high_slip.exact_quote_sha256 = high_slip.compute_canonical_sha256();
        let res = verify_private_swap_quote(
            &high_slip,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(
            res.reasons
                .iter()
                .any(|r| r.code == "slippage_exceeds_ceiling")
        );

        // Stale Chainlink oracle rejected.
        let mut stale = good.clone();
        stale.chainlink_oracle.updated_at_unix = now - 7200;
        stale.exact_quote_sha256 = stale.compute_canonical_sha256();
        let res = verify_private_swap_quote(
            &stale,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(res.reasons.iter().any(|r| r.code == "oracle_stale"));

        // Future-skewed Chainlink oracle rejected.
        let mut future = good.clone();
        future.chainlink_oracle.updated_at_unix = now + 300;
        future.exact_quote_sha256 = future.compute_canonical_sha256();
        let res = verify_private_swap_quote(
            &future,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(res.reasons.iter().any(|r| r.code == "oracle_future_skew"));

        // Oracle rate divergence (>2.5%) rejected.
        let mut bad_rate = good.clone();
        bad_rate.expected_buy_amount_decimal = "0.90".to_string();
        bad_rate.min_buy_amount_decimal = "0.896".to_string();
        bad_rate.exact_quote_sha256 = bad_rate.compute_canonical_sha256();
        let res = verify_private_swap_quote(
            &bad_rate,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(
            res.reasons
                .iter()
                .any(|r| r.code == "oracle_rate_divergence")
        );

        // Missing Tor isolated circuit rejected.
        let mut no_tor = good.clone();
        no_tor.isolated_tor_circuit_id = None;
        no_tor.exact_quote_sha256 = no_tor.compute_canonical_sha256();
        let res = verify_private_swap_quote(
            &no_tor,
            &req,
            CoreSecurityProfile::AnonCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(
            res.reasons
                .iter()
                .any(|r| r.code == "missing_isolated_tor_circuit")
        );

        // Tampered hash rejected.
        let mut bad_hash = good.clone();
        bad_hash.exact_quote_sha256 = "0".repeat(64);
        let res = verify_private_swap_quote(
            &bad_hash,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(res.reasons.iter().any(|r| r.code == "quote_hash_mismatch"));

        // Expired quote rejected.
        let res = verify_private_swap_quote(
            &good,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            now + 121,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(res.reasons.iter().any(|r| r.code == "quote_expired"));

        // Replay rejected once hash is consumed.
        let mut consumed = HashSet::new();
        consumed.insert(good.exact_quote_sha256.clone());
        let res = verify_private_swap_quote(
            &good,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &consumed,
            now,
            SwapVerificationPolicy::default(),
        );
        assert!(!res.approved);
        assert!(
            res.reasons
                .iter()
                .any(|r| r.code == "quote_already_consumed")
        );
    }

    #[test]
    fn ai_fund_verifier_enforces_ephemeral_uniqueness_eoa_separation_and_profiles() {
        let now = 1_780_000_000;
        let req = sample_ai_request();
        let good = sample_ai_quote(now);
        let empty = HashSet::new();
        let mut public_eoas = HashSet::new();
        public_eoas.insert(USER_PUBLIC_EOA.to_ascii_lowercase());

        // Valid Venice Base USDC quote under PrivateCloud passes.
        let ok = verify_private_ai_fund_quote(
            &good,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            &public_eoas,
            &empty,
            now,
            AiFundVerificationPolicy::default(),
        );
        assert!(ok.approved, "unexpected rejection: {:?}", ok.reasons);

        // AnonCloud blocks Venice Base USDC (only zkapiEth is allowed under AnonCloud).
        let anon_blocked = verify_private_ai_fund_quote(
            &good,
            &req,
            CoreSecurityProfile::AnonCloud,
            true,
            &empty,
            &public_eoas,
            &empty,
            now,
            AiFundVerificationPolicy::default(),
        );
        assert!(!anon_blocked.approved);
        assert!(
            anon_blocked
                .reasons
                .iter()
                .any(|r| r.code == "profile_blocked")
        );

        // Reused ephemeral address MUST be rejected.
        let mut used = HashSet::new();
        used.insert(FRESH_EPHEMERAL.to_ascii_lowercase());
        let reused = verify_private_ai_fund_quote(
            &good,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &used,
            &public_eoas,
            &empty,
            now,
            AiFundVerificationPolicy::default(),
        );
        assert!(!reused.approved);
        assert!(
            reused
                .reasons
                .iter()
                .any(|r| r.code == "ephemeral_address_reused")
        );

        // Ephemeral colliding with user's public EOA MUST be rejected.
        let mut eoa_collision = good.clone();
        eoa_collision.fresh_ephemeral_address = USER_PUBLIC_EOA.to_string();
        eoa_collision.exact_quote_sha256 = eoa_collision.compute_canonical_sha256();
        let collided = verify_private_ai_fund_quote(
            &eoa_collision,
            &req,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            &public_eoas,
            &empty,
            now,
            AiFundVerificationPolicy::default(),
        );
        assert!(!collided.approved);
        assert!(
            collided
                .reasons
                .iter()
                .any(|r| r.code == "ephemeral_address_matches_public_eoa")
        );

        // Persisted ledger round-trips consumed hashes and used ephemeral addresses across reopen.
        let dir = tempfile::tempdir().unwrap();
        let ledger = Phase3ExecutionLedger::open(dir.path());
        ledger.mark_ai_fund_consumed(&good.quote_id, &good.exact_quote_sha256, FRESH_EPHEMERAL);
        let reopened = Phase3ExecutionLedger::open(dir.path());
        assert!(
            reopened
                .consumed_quote_hashes()
                .contains(&good.exact_quote_sha256)
        );
        assert!(
            reopened
                .used_ephemeral_addresses()
                .contains(&FRESH_EPHEMERAL.to_ascii_lowercase())
        );

        // Phase 4: destinationDepositAddress appends field #25 to canonical hash and refuses main EOA.
        let provider_deposit = "0x9008D19f58AAbD9eD0D60971565AA8510560ab41";
        let hash_24 = good.compute_canonical_sha256();
        let mut req_p4 = sample_ai_request();
        req_p4.destination_deposit_address = Some(provider_deposit.to_string());
        let mut quote_p4 = good.clone();
        quote_p4.destination_deposit_address = Some(provider_deposit.to_string());
        let hash_25 = quote_p4.compute_canonical_sha256();
        assert_ne!(hash_24, hash_25);
        quote_p4.exact_quote_sha256 = hash_25;
        let ok_p4 = verify_private_ai_fund_quote(
            &quote_p4,
            &req_p4,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            &public_eoas,
            &empty,
            now,
            AiFundVerificationPolicy::default(),
        );
        assert!(
            ok_p4.approved,
            "unexpected Phase 4 rejection: {:?}",
            ok_p4.reasons
        );

        // Colliding destinationDepositAddress with user's public EOA is refused fail-closed.
        let mut req_eoa = sample_ai_request();
        req_eoa.destination_deposit_address = Some(USER_PUBLIC_EOA.to_string());
        let mut quote_eoa = good.clone();
        quote_eoa.destination_deposit_address = Some(USER_PUBLIC_EOA.to_string());
        quote_eoa.exact_quote_sha256 = quote_eoa.compute_canonical_sha256();
        let bad_p4 = verify_private_ai_fund_quote(
            &quote_eoa,
            &req_eoa,
            CoreSecurityProfile::PrivateCloud,
            true,
            &empty,
            &public_eoas,
            &empty,
            now,
            AiFundVerificationPolicy::default(),
        );
        assert!(!bad_p4.approved);
        assert!(
            bad_p4
                .reasons
                .iter()
                .any(|r| r.code == "destination_deposit_matches_public_eoa")
        );
    }
}
