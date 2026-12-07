//! RailOxide Plan — Phase 3B: Windows Multi-Chain RAILGUN + Verified Private Swaps
//! (CoW Protocol / Across / Circle CCTP) & 1-Click "Fund Private AI From Shielded Pool".
//! Enforces fail-closed quote verification independently of `cloak-wallet`:
//! EIP-55 checksums, exact 18-decimal integer arithmetic, canonical `\u{1F}` SHA-256 binding,
//! SecurityProfile & isolated Tor circuit gates, Chainlink freshness/skew/divergence, and replay ledger.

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
const DECIMAL_SCALE: u32 = 18;
const DECIMAL_UNIT: u128 = 1_000_000_000_000_000_000;

#[allow(unused_imports)]
pub use cloak_core::keccak256;

/// Computes canonical EIP-55 mixed-case checksum for a valid 40-hex EVM address.
pub fn to_eip55_checksum(address: &str) -> Option<String> {
    let trimmed = address.trim();
    let hex_part = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))?;
    if hex_part.len() != 40 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    Some(cloak_core::to_eip55_checksum(&hex::decode(hex_part).ok()?))
}

/// Validates `0x` + 40 hex chars; mixed-case addresses MUST match exact EIP-55 checksum.
pub fn is_valid_eip55_address(address: &str, allow_zero: bool) -> bool {
    let trimmed = address.trim();
    let Some(hex_part) = trimmed.strip_prefix("0x") else { return false; };
    if hex_part.len() != 40 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) { return false; }
    if !allow_zero && hex_part.bytes().all(|b| b == b'0') { return false; }
    let has_lower = hex_part.bytes().any(|b| b.is_ascii_lowercase());
    let has_upper = hex_part.bytes().any(|b| b.is_ascii_uppercase());
    if has_lower && has_upper {
        return to_eip55_checksum(trimmed).as_deref() == Some(trimmed);
    }
    true
}

pub fn normalize_eip55_address(address: &str, allow_zero: bool) -> Option<String> {
    is_valid_eip55_address(address, allow_zero).then(|| address.trim().to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// Exact Non-Float Fixed-Point Decimal Arithmetic (18-decimal precision)
// ---------------------------------------------------------------------------

pub fn parse_decimal_e18(raw: &str) -> Option<u128> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with(['-', '+']) { return None; }
    let mut parts = trimmed.split('.');
    let whole_str = parts.next()?;
    let frac_str = parts.next();
    if parts.next().is_some() || (whole_str.is_empty() && frac_str.unwrap_or("").is_empty()) { return None; }
    if !whole_str.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let whole = if whole_str.is_empty() { 0 } else { whole_str.parse::<u128>().ok()? };
    let mut frac = 0u128;
    if let Some(f) = frac_str {
        if !f.bytes().all(|b| b.is_ascii_digit()) { return None; }
        let mut digits_used = 0u32;
        for b in f.bytes() {
            if digits_used < DECIMAL_SCALE {
                frac = frac.checked_mul(10)?.checked_add(u128::from(b - b'0'))?;
                digits_used += 1;
            }
        }
        for _ in digits_used..DECIMAL_SCALE { frac = frac.checked_mul(10)?; }
    }
    whole.checked_mul(DECIMAL_UNIT)?.checked_add(frac)
}

fn mul_div_u128(a: u128, b: u128, denom: u128) -> Option<u128> {
    if denom == 0 { return None; }
    let (a_lo, a_hi, b_lo, b_hi) = (a & 0xFFFF_FFFF_FFFF_FFFF, a >> 64, b & 0xFFFF_FFFF_FFFF_FFFF, b >> 64);
    let (p0, p1, p2, p3) = (a_lo * b_lo, a_lo * b_hi, a_hi * b_lo, a_hi * b_hi);
    let mid = (p0 >> 64) + (p1 & 0xFFFF_FFFF_FFFF_FFFF) + (p2 & 0xFFFF_FFFF_FFFF_FFFF);
    let lo = (p0 & 0xFFFF_FFFF_FFFF_FFFF) | (mid << 64);
    let hi = p3 + (p1 >> 64) + (p2 >> 64) + (mid >> 64);
    if hi >= denom { return None; }
    if hi == 0 { return Some(lo / denom); }
    let (mut rem_hi, mut rem_lo, mut quot) = (hi, lo, 0u128);
    for _ in 0..128 {
        let carry = rem_hi >> 127;
        rem_hi = (rem_hi << 1) | (rem_lo >> 127);
        rem_lo <<= 1;
        quot <<= 1;
        if carry != 0 || rem_hi >= denom { rem_hi = rem_hi.wrapping_sub(denom); quot |= 1; }
    }
    Some(quot)
}

fn mul_e18(a: u128, b: u128) -> Option<u128> { mul_div_u128(a, b, DECIMAL_UNIT) }

fn shortfall_bps_ceil(fair: u128, actual: u128) -> Option<i32> {
    if fair == 0 { return None; }
    if actual >= fair { return Some(0); }
    let shortfall = fair - actual;
    let bps_floor = mul_div_u128(shortfall, 10_000, fair)?;
    let exact_prod = mul_div_u128(shortfall, 10_000, 1)?;
    let bps = match bps_floor.checked_mul(fair) {
        Some(c) if c < exact_prod => bps_floor.saturating_add(1),
        None => bps_floor.saturating_add(1),
        _ => bps_floor,
    };
    Some(i32::try_from(bps).unwrap_or(i32::MAX))
}

fn format_e18_compact(val: u128) -> String {
    let (whole, frac) = (val / DECIMAL_UNIT, val % DECIMAL_UNIT);
    if frac == 0 { return whole.to_string(); }
    let frac_str = format!("{frac:018}");
    let trimmed = frac_str.trim_end_matches('0');
    let capped = trimmed[..trimmed.len().min(6)].trim_end_matches('0');
    if capped.is_empty() { whole.to_string() } else { format!("{whole}.{capped}") }
}

fn normalize_loose_key(raw: &str) -> String {
    raw.chars().filter(|c| !matches!(c, '_' | '-' | ' ')).map(|c| c.to_ascii_lowercase()).collect()
}

fn non_empty_trim(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn default_true() -> bool { true }

// ---------------------------------------------------------------------------
// Canonical Multi-Chain & Bridge Rail Models (Matches macOS Phase 3A)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u64)]
pub enum ShieldedChainId {
    Ethereum = 1, Arbitrum = 42_161, Polygon = 137, Base = 8_453,
    Tempo = 4_217, Arc = 5_042, Sepolia = 11_155_111, LocalTestchain = 31_337,
}

impl ShieldedChainId {
    pub fn raw_id(self) -> u64 { self as u64 }
    pub fn from_u64(id: u64) -> Option<Self> {
        match id {
            1 => Some(Self::Ethereum), 42_161 => Some(Self::Arbitrum), 137 => Some(Self::Polygon),
            8_453 => Some(Self::Base), 4_217 => Some(Self::Tempo), 5_042 => Some(Self::Arc),
            11_155_111 => Some(Self::Sepolia), 31_337 => Some(Self::LocalTestchain), _ => None,
        }
    }
    pub fn from_str_loose(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Ok(num) = trimmed.parse::<u64>() { return Self::from_u64(num); }
        match normalize_loose_key(trimmed).as_str() {
            "ethereum" | "mainnet" | "eth" => Some(Self::Ethereum),
            "arbitrum" | "arbitrumone" | "arb" => Some(Self::Arbitrum),
            "polygon" | "matic" | "pol" => Some(Self::Polygon),
            "base" => Some(Self::Base), "tempo" => Some(Self::Tempo), "arc" => Some(Self::Arc),
            "sepolia" => Some(Self::Sepolia),
            "localtestchain" | "testchain" | "anvil" | "local" => Some(Self::LocalTestchain),
            _ => None,
        }
    }
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ethereum => "Ethereum", Self::Arbitrum => "Arbitrum", Self::Polygon => "Polygon",
            Self::Base => "Base", Self::Tempo => "Tempo", Self::Arc => "Arc",
            Self::Sepolia => "Sepolia", Self::LocalTestchain => "Local test chain",
        }
    }
    pub fn native_symbol(self) -> &'static str {
        match self {
            Self::Polygon => "POL", Self::Tempo => "USDC.e", Self::Arc => "USDC",
            Self::Ethereum | Self::Arbitrum | Self::Base | Self::Sepolia | Self::LocalTestchain => "ETH",
        }
    }
    pub fn is_testnet(self) -> bool { matches!(self, Self::Sepolia | Self::LocalTestchain) }
    pub fn has_native_railgun_pool(self) -> bool {
        matches!(self, Self::Ethereum | Self::Arbitrum | Self::Polygon | Self::Sepolia | Self::LocalTestchain)
    }
}

impl Serialize for ShieldedChainId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_u64(self.raw_id()) }
}
impl<'de> Deserialize<'de> for ShieldedChainId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::Number(n) => n.as_u64().and_then(Self::from_u64).ok_or_else(|| serde::de::Error::custom(format!("unsupported chainId {n}"))),
            serde_json::Value::String(s) => Self::from_str_loose(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown chainId '{s}'"))),
            other => Err(serde::de::Error::custom(format!("expected chainId number or string, got {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShieldedBridgeRail { Cow, Across, Cctp, Direct }

impl ShieldedBridgeRail {
    pub fn as_str(self) -> &'static str {
        match self { Self::Cow => "cow", Self::Across => "across", Self::Cctp => "cctp", Self::Direct => "direct" }
    }
}
impl Serialize for ShieldedBridgeRail {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self.as_str()) }
}
impl<'de> Deserialize<'de> for ShieldedBridgeRail {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        match normalize_loose_key(&raw).as_str() {
            "cow" | "cowswap" | "cowprotocol" => Ok(Self::Cow),
            "across" | "acrossprotocol" => Ok(Self::Across),
            "cctp" | "circlecctp" => Ok(Self::Cctp),
            "direct" | "railgun" | "native" => Ok(Self::Direct),
            _ => Err(serde::de::Error::custom(format!("unknown bridge rail '{raw}'"))),
        }
    }
}

camel_struct!(pub struct SupportedChainInfoDto {
    #[serde(alias = "chain_id", alias = "chainID")] pub chain_id: ShieldedChainId,
    pub name: String,
    #[serde(alias = "native_symbol")] pub native_symbol: String,
    #[serde(default, alias = "is_testnet")] pub is_testnet: bool,
    #[serde(default, alias = "has_native_railgun_pool")] pub has_native_railgun_pool: bool,
    #[serde(default, alias = "available_rails")] pub available_rails: Vec<ShieldedBridgeRail>,
    #[serde(default, alias = "supported_tokens")] pub supported_tokens: Vec<String>,
    #[serde(default = "default_true")] pub enabled: bool,
});
camel_struct!(pub struct SupportedChainsResponseDto {
    pub status: Phase2DataStatus, pub reason: Option<String>,
    pub chains: Vec<SupportedChainInfoDto>, pub is_fallback_catalog: bool,
});

pub fn fallback_supported_chains() -> Vec<SupportedChainInfoDto> {
    use ShieldedBridgeRail::{Across, Cctp, Cow, Direct};
    use ShieldedChainId::*;
    let rows: &[(ShieldedChainId, &[ShieldedBridgeRail], &[&str])] = &[
        (Ethereum, &[Direct, Cow, Across, Cctp], &["ETH", "WETH", "USDC", "DAI"]),
        (Arbitrum, &[Direct, Cow, Across, Cctp], &["ETH", "WETH", "USDC", "USDT"]),
        (Polygon, &[Direct, Across, Cctp], &["POL", "USDC", "WETH"]),
        (Base, &[Cow, Across, Cctp], &["ETH", "USDC"]),
        (Arc, &[Cctp, Across], &["USDC"]),
        (Tempo, &[Across], &["USDC.e"]),
        (Sepolia, &[Direct, Cow], &["ETH", "WETH", "USDC"]),
    ];
    rows.iter().map(|&(chain_id, rails, tokens)| SupportedChainInfoDto {
        chain_id, name: chain_id.display_name().into(), native_symbol: chain_id.native_symbol().into(),
        is_testnet: chain_id.is_testnet(), has_native_railgun_pool: chain_id.has_native_railgun_pool(),
        available_rails: rails.to_vec(), supported_tokens: tokens.iter().map(|&t| t.into()).collect(), enabled: true,
    }).collect()
}

// ---------------------------------------------------------------------------
// Chainlink Oracle & Private Swap DTOs + Verifier
// ---------------------------------------------------------------------------

camel_struct!(pub struct ChainlinkOracleReferenceDto {
    #[serde(alias = "feed_address")] pub feed_address: String,
    #[serde(alias = "pair_label")] pub pair_label: String,
    #[serde(alias = "reference_rate_decimal")] pub reference_rate_decimal: String,
    #[serde(alias = "updated_at_unix")] pub updated_at_unix: i64,
    #[serde(alias = "heartbeat_seconds")] pub heartbeat_seconds: i64,
    #[serde(default, alias = "round_id")] pub round_id: Option<String>,
});

impl ChainlinkOracleReferenceDto {
    pub fn future_skew_seconds(&self, now_unix: i64) -> i64 { (self.updated_at_unix - now_unix).max(0) }
    pub fn is_future_skewed(&self, now_unix: i64) -> bool { self.updated_at_unix > now_unix + MAX_ORACLE_FUTURE_SKEW_SECS }
    pub fn age_seconds(&self, now_unix: i64) -> i64 { (now_unix - self.updated_at_unix).max(0) }
    pub fn is_stale(&self, now_unix: i64) -> bool { self.heartbeat_seconds <= 0 || self.age_seconds(now_unix) > self.heartbeat_seconds }
}

camel_struct!(pub struct PrivateSwapQuoteRequestDto {
    #[serde(alias = "source_chain_id")] pub source_chain_id: ShieldedChainId,
    #[serde(alias = "destination_chain_id")] pub destination_chain_id: ShieldedChainId,
    #[serde(alias = "sell_token_symbol")] pub sell_token_symbol: String,
    #[serde(default, alias = "sell_token_address")] pub sell_token_address: Option<String>,
    #[serde(alias = "buy_token_symbol")] pub buy_token_symbol: String,
    #[serde(default, alias = "buy_token_address")] pub buy_token_address: Option<String>,
    #[serde(alias = "sell_amount_decimal")] pub sell_amount_decimal: String,
    #[serde(alias = "max_slippage_bps")] pub max_slippage_bps: i32,
    #[serde(default, alias = "preferred_rail")] pub preferred_rail: Option<ShieldedBridgeRail>,
    #[serde(default, alias = "recipient_address")] pub recipient_address: Option<String>,
});

camel_struct!(pub struct PrivateSwapQuoteDto {
    #[serde(alias = "quote_id")] pub quote_id: String,
    pub rail: ShieldedBridgeRail,
    #[serde(alias = "source_chain_id")] pub source_chain_id: ShieldedChainId,
    #[serde(alias = "destination_chain_id")] pub destination_chain_id: ShieldedChainId,
    #[serde(alias = "sell_token_symbol")] pub sell_token_symbol: String,
    #[serde(default, alias = "sell_token_address")] pub sell_token_address: Option<String>,
    #[serde(alias = "buy_token_symbol")] pub buy_token_symbol: String,
    #[serde(default, alias = "buy_token_address")] pub buy_token_address: Option<String>,
    #[serde(alias = "sell_amount_decimal")] pub sell_amount_decimal: String,
    #[serde(alias = "expected_buy_amount_decimal")] pub expected_buy_amount_decimal: String,
    #[serde(alias = "min_buy_amount_decimal")] pub min_buy_amount_decimal: String,
    #[serde(alias = "fee_decimal")] pub fee_decimal: String,
    #[serde(alias = "slippage_bps")] pub slippage_bps: i32,
    #[serde(alias = "price_impact_bps")] pub price_impact_bps: i32,
    #[serde(alias = "chainlink_oracle")] pub chainlink_oracle: ChainlinkOracleReferenceDto,
    #[serde(default, alias = "isolated_tor_circuit_id")] pub isolated_tor_circuit_id: Option<String>,
    #[serde(default, alias = "router_address")] pub router_address: Option<String>,
    #[serde(default, alias = "recipient_address")] pub recipient_address: Option<String>,
    #[serde(alias = "expires_at_unix")] pub expires_at_unix: i64,
    #[serde(alias = "exact_quote_sha256")] pub exact_quote_sha256: String,
});

fn opt_lower(s: &Option<String>) -> String { s.as_deref().unwrap_or("").to_ascii_lowercase() }

fn canonical_sha256(fields: &[String]) -> String {
    hex::encode(Sha256::digest(fields.join(CANONICAL_FIELD_SEPARATOR).as_bytes()))
}

impl PrivateSwapQuoteDto {
    /// Canonical SHA-256 hex digest matching macOS Phase 3A (`cloak.private_swap_quote.v1`).
    pub fn compute_canonical_sha256(&self) -> String {
        let o = &self.chainlink_oracle;
        canonical_sha256(&[
            "cloak.private_swap_quote.v1".into(), self.quote_id.clone(), self.rail.as_str().into(),
            self.source_chain_id.raw_id().to_string(), self.destination_chain_id.raw_id().to_string(),
            self.sell_token_symbol.to_ascii_uppercase(), opt_lower(&self.sell_token_address),
            self.buy_token_symbol.to_ascii_uppercase(), opt_lower(&self.buy_token_address),
            self.sell_amount_decimal.trim().into(), self.expected_buy_amount_decimal.trim().into(),
            self.min_buy_amount_decimal.trim().into(), self.fee_decimal.trim().into(),
            self.slippage_bps.to_string(), self.price_impact_bps.to_string(),
            o.feed_address.to_ascii_lowercase(), o.pair_label.clone(), o.reference_rate_decimal.trim().into(),
            o.updated_at_unix.to_string(), o.heartbeat_seconds.to_string(), o.round_id.clone().unwrap_or_default(),
            self.isolated_tor_circuit_id.clone().unwrap_or_default(),
            opt_lower(&self.router_address), opt_lower(&self.recipient_address), self.expires_at_unix.to_string(),
        ])
    }
}

camel_struct!(pub struct Phase3RejectionItemDto { pub code: String, pub message: String });
camel_struct!(pub struct PrivateSwapVerificationDto {
    pub approved: bool, pub reasons: Vec<Phase3RejectionItemDto>,
    pub verified_quote_sha256: Option<String>, pub oracle_deviation_bps: Option<i32>,
});
camel_struct!(pub struct PrivateSwapQuoteResponseDto {
    pub status: Phase2DataStatus, pub reason: Option<String>,
    pub quote: Option<PrivateSwapQuoteDto>, pub verification: Option<PrivateSwapVerificationDto>,
});
camel_struct!(pub struct PrivateSwapExecuteRequestDto {
    #[serde(alias = "quote_id")] pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")] pub exact_quote_sha256: String,
    #[serde(default, alias = "isolated_tor_circuit_id")] pub isolated_tor_circuit_id: Option<String>,
});
camel_struct!(pub struct PrivateSwapExecuteResponseDto {
    #[serde(alias = "quote_id")] pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")] pub exact_quote_sha256: String,
    #[serde(alias = "tx_hash")] pub tx_hash: String,
    pub status: String,
    #[serde(alias = "submitted_at_unix")] pub submitted_at_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "destination_deposit_address")]
    pub destination_deposit_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "activation_tx_hash")]
    pub activation_tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "activation_status")]
    pub activation_status: Option<String>,
});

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
            hard_max_slippage_bps: HARD_MAX_SLIPPAGE_BPS, max_price_impact_bps: MAX_PRICE_IMPACT_BPS,
            max_oracle_deviation_bps: MAX_ORACLE_DEVIATION_BPS, require_isolated_tor_circuit: true,
        }
    }
}

fn push_reason(reasons: &mut Vec<Phase3RejectionItemDto>, code: &str, message: impl Into<String>) {
    reasons.push(Phase3RejectionItemDto { code: code.into(), message: message.into() });
}

fn valid_tor_circuit_id(circuit: Option<&str>) -> bool {
    let t = circuit.unwrap_or("").trim();
    t.len() >= 8 && !t.chars().any(char::is_whitespace)
}

fn check_oracle_freshness(oracle: &ChainlinkOracleReferenceDto, now_unix: i64, reasons: &mut Vec<Phase3RejectionItemDto>) {
    if !is_valid_eip55_address(&oracle.feed_address, false) {
        push_reason(reasons, "invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for chainlinkOracle.feedAddress ({}).", oracle.feed_address));
    }
    if oracle.is_future_skewed(now_unix) {
        push_reason(reasons, "oracle_future_skew", format!("Chainlink oracle timestamp is {}s in the future and cannot be trusted.", oracle.future_skew_seconds(now_unix)));
    } else if oracle.is_stale(now_unix) {
        push_reason(reasons, "oracle_stale", format!("Chainlink oracle is stale ({}s old; max heartbeat {}s).", oracle.age_seconds(now_unix), oracle.heartbeat_seconds));
    }
}

#[allow(clippy::too_many_arguments)]
fn check_expiry_hash_replay(
    now_unix: i64, expires_at_unix: i64, expired_msg: &str, expected_hash: &str, provided_hash: &str,
    consumed: &HashSet<String>, replay_msg: &str, reasons: &mut Vec<Phase3RejectionItemDto>,
) {
    if now_unix >= expires_at_unix { push_reason(reasons, "quote_expired", expired_msg); }
    if provided_hash.trim().to_ascii_lowercase() != expected_hash {
        push_reason(reasons, "quote_hash_mismatch", "Quote integrity digest (exactQuoteSha256) does not match the quoted terms.");
    } else if consumed.contains(expected_hash) {
        push_reason(reasons, "quote_already_consumed", replay_msg);
    }
}

fn check_opt_addr_eq(req: Option<&str>, got: Option<&str>) -> bool {
    let Some(r) = non_empty_trim(req) else { return true; };
    non_empty_trim(got).is_some_and(|g| g.eq_ignore_ascii_case(r))
}

/// Independent Rust-side fail-closed verifier for CoW / Across / CCTP private swap quotes.
pub fn verify_private_swap_quote(
    quote: &PrivateSwapQuoteDto, request: &PrivateSwapQuoteRequestDto, profile: CoreSecurityProfile,
    token_tor_enabled: bool, consumed_quote_hashes: &HashSet<String>, now_unix: i64, policy: SwapVerificationPolicy,
) -> PrivateSwapVerificationDto {
    let mut reasons = Vec::new();
    let mut oracle_deviation_bps = None;

    if !profile.allows_any_cloud() {
        push_reason(&mut reasons, "profile_blocked", "Swaps are blocked under 'Local PC only'. Switch Allowed connections in General.");
    }
    if quote.source_chain_id != request.source_chain_id {
        push_reason(&mut reasons, "source_chain_mismatch", format!("Quote source chain ({}) does not match requested chain ({}).", quote.source_chain_id.display_name(), request.source_chain_id.display_name()));
    }
    if quote.destination_chain_id != request.destination_chain_id {
        push_reason(&mut reasons, "destination_chain_mismatch", format!("Quote destination chain ({}) does not match requested chain ({}).", quote.destination_chain_id.display_name(), request.destination_chain_id.display_name()));
    }
    if !quote.sell_token_symbol.eq_ignore_ascii_case(request.sell_token_symbol.trim()) {
        push_reason(&mut reasons, "sell_token_mismatch", format!("Quote sell token ({}) does not match requested token ({}).", quote.sell_token_symbol, request.sell_token_symbol));
    }
    if !quote.buy_token_symbol.eq_ignore_ascii_case(request.buy_token_symbol.trim()) {
        push_reason(&mut reasons, "buy_token_mismatch", format!("Quote buy token ({}) does not match requested token ({}).", quote.buy_token_symbol, request.buy_token_symbol));
    }
    if !check_opt_addr_eq(request.sell_token_address.as_deref(), quote.sell_token_address.as_deref()) {
        push_reason(&mut reasons, "sell_token_address_mismatch", "Quote sell token contract address does not match the requested asset.");
    }
    if !check_opt_addr_eq(request.buy_token_address.as_deref(), quote.buy_token_address.as_deref()) {
        push_reason(&mut reasons, "buy_token_address_mismatch", "Quote buy token contract address does not match the requested asset.");
    }
    for (field, maybe_addr) in [
        ("sellTokenAddress", quote.sell_token_address.as_deref()),
        ("buyTokenAddress", quote.buy_token_address.as_deref()),
        ("routerAddress", quote.router_address.as_deref()),
        ("recipientAddress", quote.recipient_address.as_deref()),
    ] {
        if let Some(addr) = maybe_addr && !addr.trim().is_empty() && !is_valid_eip55_address(addr, false) {
            push_reason(&mut reasons, "invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for {field} ({addr})."));
        }
    }
    if !check_opt_addr_eq(request.recipient_address.as_deref(), quote.recipient_address.as_deref()) {
        push_reason(&mut reasons, "recipient_mismatch", "Quote recipient address does not match the requested recipient.");
    }

    let (req_sell, quote_sell) = (parse_decimal_e18(&request.sell_amount_decimal), parse_decimal_e18(&quote.sell_amount_decimal));
    let (expected_buy, min_buy, fee) = (parse_decimal_e18(&quote.expected_buy_amount_decimal), parse_decimal_e18(&quote.min_buy_amount_decimal), parse_decimal_e18(&quote.fee_decimal));
    match (req_sell, quote_sell) {
        (Some(rs), Some(qs)) if rs > 0 && qs > 0 => if rs != qs {
            push_reason(&mut reasons, "sell_amount_mismatch", format!("Quote sell amount ({}) does not match requested amount ({}).", quote.sell_amount_decimal, request.sell_amount_decimal));
        },
        _ => push_reason(&mut reasons, "invalid_numeric_field", "Sell amount must be a positive decimal number."),
    }
    if expected_buy.is_none_or(|v| v == 0) { push_reason(&mut reasons, "invalid_numeric_field", "Expected buy amount must be a positive decimal number."); }
    if min_buy.is_none_or(|v| v == 0) { push_reason(&mut reasons, "invalid_numeric_field", "Minimum received amount must be a positive decimal number."); }
    if fee.is_none() { push_reason(&mut reasons, "invalid_numeric_field", "Fee amount must be a non-negative decimal number."); }

    let effective_ceiling_bps = request.max_slippage_bps.clamp(0, policy.hard_max_slippage_bps);
    if request.max_slippage_bps < 0 || request.max_slippage_bps > policy.hard_max_slippage_bps {
        push_reason(&mut reasons, "slippage_exceeds_ceiling", format!("Requested slippage ({:.2}%) exceeds Cloak's {:.2}% hard ceiling.", f64::from(request.max_slippage_bps) / 100.0, f64::from(policy.hard_max_slippage_bps) / 100.0));
    }
    if quote.slippage_bps < 0 || quote.slippage_bps > effective_ceiling_bps {
        push_reason(&mut reasons, "slippage_exceeds_ceiling", format!("Quote slippage ({:.2}%) exceeds allowed ceiling ({:.2}%).", f64::from(quote.slippage_bps) / 100.0, f64::from(effective_ceiling_bps) / 100.0));
    }
    if quote.price_impact_bps < 0 || quote.price_impact_bps > policy.max_price_impact_bps {
        push_reason(&mut reasons, "price_impact_exceeds_ceiling", format!("Price impact ({:.2}%) exceeds Cloak's {:.2}% safety ceiling.", f64::from(quote.price_impact_bps) / 100.0, f64::from(policy.max_price_impact_bps) / 100.0));
    }
    if let (Some(exp), Some(min_b)) = (expected_buy, min_buy) && exp > 0 && min_b > 0 {
        let keep_bps = u128::try_from(10_000 - effective_ceiling_bps).unwrap_or(0);
        if let Some(floor) = mul_div_u128(exp, keep_bps, 10_000) && min_b < floor {
            push_reason(&mut reasons, "min_buy_below_slippage_floor", format!("Minimum received ({}) is below the slippage floor ({}).", quote.min_buy_amount_decimal, format_e18_compact(floor)));
        }
    }

    check_oracle_freshness(&quote.chainlink_oracle, now_unix, &mut reasons);
    if let Some(rate) = parse_decimal_e18(&quote.chainlink_oracle.reference_rate_decimal) && rate > 0 {
        if let (Some(qs), Some(exp)) = (quote_sell, expected_buy) && qs > 0 && exp > 0
            && let Some(fair_buy) = mul_e18(qs, rate) && let Some(dev_bps) = shortfall_bps_ceil(fair_buy, exp)
        {
            oracle_deviation_bps = Some(dev_bps);
            if dev_bps > policy.max_oracle_deviation_bps {
                push_reason(&mut reasons, "oracle_rate_divergence", format!("Quoted output diverges {:.2}% below Chainlink reference rate (max {:.2}%).", f64::from(dev_bps) / 100.0, f64::from(policy.max_oracle_deviation_bps) / 100.0));
            }
        }
    } else {
        push_reason(&mut reasons, "invalid_numeric_field", "Chainlink reference rate must be a positive decimal number.");
    }

    if (profile.enforces_tor_and_cover() || token_tor_enabled || policy.require_isolated_tor_circuit)
        && !valid_tor_circuit_id(quote.isolated_tor_circuit_id.as_deref())
    {
        push_reason(&mut reasons, "missing_isolated_tor_circuit", "An isolated Tor circuit is required before executing a private swap.");
    }

    let expected_hash = quote.compute_canonical_sha256();
    check_expiry_hash_replay(
        now_unix, quote.expires_at_unix, "This swap quote has expired. Request a fresh quote before confirming.",
        &expected_hash, &quote.exact_quote_sha256, consumed_quote_hashes,
        "This quote hash was already submitted. Request a fresh quote.", &mut reasons,
    );

    let approved = reasons.is_empty();
    PrivateSwapVerificationDto { approved, reasons, verified_quote_sha256: approved.then_some(expected_hash), oracle_deviation_bps }
}

// ---------------------------------------------------------------------------
// 1-Click "Fund Private AI From Shielded Pool" DTOs & Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrivateAiFundingTarget { ZkapiEth, VeniceBaseUsdc, BoundlessTempoUsdce }

impl PrivateAiFundingTarget {
    pub fn as_str(self) -> &'static str {
        match self { Self::ZkapiEth => "zkapiEth", Self::VeniceBaseUsdc => "veniceBaseUsdc", Self::BoundlessTempoUsdce => "boundlessTempoUsdce" }
    }
    pub fn destination_chain_id(self) -> ShieldedChainId {
        match self { Self::ZkapiEth => ShieldedChainId::Ethereum, Self::VeniceBaseUsdc => ShieldedChainId::Base, Self::BoundlessTempoUsdce => ShieldedChainId::Tempo }
    }
    pub fn destination_token_symbol(self) -> &'static str {
        match self { Self::ZkapiEth => "ETH", Self::VeniceBaseUsdc => "USDC", Self::BoundlessTempoUsdce => "USDC.e" }
    }
    pub fn is_allowed(self, profile: CoreSecurityProfile) -> bool {
        match self { Self::ZkapiEth => profile.allows_zkapi(), Self::VeniceBaseUsdc | Self::BoundlessTempoUsdce => profile.allows_token_inference() }
    }
}
impl Serialize for PrivateAiFundingTarget {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self.as_str()) }
}
impl<'de> Deserialize<'de> for PrivateAiFundingTarget {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        match normalize_loose_key(&raw).as_str() {
            "zkapieth" | "zkapi" => Ok(Self::ZkapiEth),
            "venicebaseusdc" | "veniceusdc" | "venice" => Ok(Self::VeniceBaseUsdc),
            "boundlesstempousdce" | "boundlessusdce" | "tempo" | "boundless" => Ok(Self::BoundlessTempoUsdce),
            _ => Err(serde::de::Error::custom(format!("unknown PrivateAiFundingTarget '{raw}'"))),
        }
    }
}

camel_struct!(pub struct PrivateAiFundQuoteRequestDto {
    pub target: PrivateAiFundingTarget,
    #[serde(alias = "source_chain_id")] pub source_chain_id: ShieldedChainId,
    #[serde(alias = "source_token_symbol")] pub source_token_symbol: String,
    #[serde(default, alias = "source_token_address")] pub source_token_address: Option<String>,
    #[serde(alias = "source_amount_decimal")] pub source_amount_decimal: String,
    #[serde(alias = "max_slippage_bps")] pub max_slippage_bps: i32,
    #[serde(default = "default_true", alias = "require_isolated_tor_circuit")] pub require_isolated_tor_circuit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "destination_deposit_address")]
    pub destination_deposit_address: Option<String>,
});

camel_struct!(pub struct PrivateAiFundQuoteDto {
    #[serde(alias = "quote_id")] pub quote_id: String,
    pub target: PrivateAiFundingTarget,
    #[serde(alias = "source_chain_id")] pub source_chain_id: ShieldedChainId,
    #[serde(alias = "destination_chain_id")] pub destination_chain_id: ShieldedChainId,
    #[serde(alias = "source_token_symbol")] pub source_token_symbol: String,
    #[serde(default, alias = "source_token_address")] pub source_token_address: Option<String>,
    #[serde(alias = "source_amount_decimal")] pub source_amount_decimal: String,
    #[serde(alias = "destination_token_symbol")] pub destination_token_symbol: String,
    #[serde(alias = "fresh_ephemeral_address")] pub fresh_ephemeral_address: String,
    #[serde(alias = "address_index")] pub address_index: u32,
    #[serde(alias = "isolated_tor_circuit_id")] pub isolated_tor_circuit_id: String,
    #[serde(alias = "route_summary")] pub route_summary: String,
    #[serde(alias = "estimated_ai_credits_usd")] pub estimated_ai_credits_usd: String,
    #[serde(alias = "min_received_decimal")] pub min_received_decimal: String,
    #[serde(alias = "fee_decimal")] pub fee_decimal: String,
    #[serde(alias = "chainlink_reference_rate_decimal")] pub chainlink_reference_rate_decimal: String,
    #[serde(alias = "chainlink_oracle")] pub chainlink_oracle: ChainlinkOracleReferenceDto,
    #[serde(alias = "expires_at_unix")] pub expires_at_unix: i64,
    #[serde(alias = "exact_quote_sha256")] pub exact_quote_sha256: String,
    #[serde(default, alias = "privacy_guarantees")] pub privacy_guarantees: Vec<String>,
    #[serde(default, alias = "residual_risks")] pub residual_risks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "destination_deposit_address")]
    pub destination_deposit_address: Option<String>,
});

impl PrivateAiFundQuoteDto {
    /// Canonical SHA-256 hex digest matching macOS Phase 3A & 4B (`cloak.private_ai_fund_quote.v1`).
    /// 24-field vector when `destination_deposit_address` is absent/empty; appends lowercase dest as field #25 otherwise.
    pub fn compute_canonical_sha256(&self) -> String {
        let o = &self.chainlink_oracle;
        let mut fields = vec![
            "cloak.private_ai_fund_quote.v1".into(), self.quote_id.clone(), self.target.as_str().into(),
            self.source_chain_id.raw_id().to_string(), self.destination_chain_id.raw_id().to_string(),
            self.source_token_symbol.to_ascii_uppercase(), opt_lower(&self.source_token_address),
            self.source_amount_decimal.trim().into(), self.destination_token_symbol.to_ascii_uppercase(),
            self.fresh_ephemeral_address.to_ascii_lowercase(), self.address_index.to_string(),
            self.isolated_tor_circuit_id.trim().into(), self.route_summary.clone(),
            self.estimated_ai_credits_usd.trim().into(), self.min_received_decimal.trim().into(),
            self.fee_decimal.trim().into(), self.chainlink_reference_rate_decimal.trim().into(),
            o.feed_address.to_ascii_lowercase(), o.pair_label.clone(), o.reference_rate_decimal.trim().into(),
            o.updated_at_unix.to_string(), o.heartbeat_seconds.to_string(), o.round_id.clone().unwrap_or_default(),
            self.expires_at_unix.to_string(),
        ];
        if let Some(dest) = non_empty_trim(self.destination_deposit_address.as_deref()) {
            fields.push(dest.to_ascii_lowercase());
        }
        canonical_sha256(&fields)
    }
}

camel_struct!(pub struct PrivateAiFundVerificationDto {
    pub approved: bool, pub reasons: Vec<Phase3RejectionItemDto>,
    pub verified_quote_sha256: Option<String>, pub normalized_ephemeral_address: Option<String>,
});
camel_struct!(pub struct PrivateAiFundQuoteResponseDto {
    pub status: Phase2DataStatus, pub reason: Option<String>,
    pub quote: Option<PrivateAiFundQuoteDto>, pub verification: Option<PrivateAiFundVerificationDto>,
});
camel_struct!(pub struct PrivateAiFundExecuteRequestDto {
    #[serde(alias = "quote_id")] pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")] pub exact_quote_sha256: String,
    #[serde(alias = "fresh_ephemeral_address")] pub fresh_ephemeral_address: String,
    #[serde(alias = "isolated_tor_circuit_id")] pub isolated_tor_circuit_id: String,
});
camel_struct!(pub struct PrivateAiFundExecuteResponseDto {
    #[serde(alias = "quote_id")] pub quote_id: String,
    #[serde(alias = "exact_quote_sha256")] pub exact_quote_sha256: String,
    #[serde(alias = "fresh_ephemeral_address")] pub fresh_ephemeral_address: String,
    #[serde(alias = "tx_hash")] pub tx_hash: String,
    pub status: String,
    #[serde(alias = "submitted_at_unix")] pub submitted_at_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "destination_deposit_address")]
    pub destination_deposit_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "activation_tx_hash")]
    pub activation_tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "activation_status")]
    pub activation_status: Option<String>,
});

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
            hard_max_slippage_bps: HARD_MAX_SLIPPAGE_BPS, max_fee_ratio_bps: MAX_AI_FEE_RATIO_BPS,
            max_oracle_spread_bps: MAX_AI_ORACLE_SPREAD_BPS, require_isolated_tor_circuit: true,
        }
    }
}

/// Independent Rust-side fail-closed verifier for 1-click "Fund Private AI From Shielded Pool".
#[allow(clippy::too_many_arguments)]
pub fn verify_private_ai_fund_quote(
    quote: &PrivateAiFundQuoteDto, request: &PrivateAiFundQuoteRequestDto, profile: CoreSecurityProfile,
    token_tor_enabled: bool, previously_used_ephemeral_addresses: &HashSet<String>,
    known_public_eoas: &HashSet<String>, consumed_quote_hashes: &HashSet<String>,
    now_unix: i64, policy: AiFundVerificationPolicy,
) -> PrivateAiFundVerificationDto {
    let mut reasons = Vec::new();
    if !request.target.is_allowed(profile) {
        push_reason(&mut reasons, "profile_blocked", "This AI funding rail is blocked by your current Allowed connections profile.");
    }
    if (profile.enforces_tor_and_cover() || token_tor_enabled || request.require_isolated_tor_circuit || policy.require_isolated_tor_circuit)
        && !valid_tor_circuit_id(Some(&quote.isolated_tor_circuit_id))
    {
        push_reason(&mut reasons, "missing_isolated_tor_circuit", "An isolated Tor circuit is required for Private AI funding.");
    }

    let normalized_ephemeral = normalize_eip55_address(&quote.fresh_ephemeral_address, false);
    if let Some(ref norm) = normalized_ephemeral {
        if previously_used_ephemeral_addresses.contains(norm) {
            push_reason(&mut reasons, "ephemeral_address_reused", format!("Ephemeral deposit address {} was already used. Every Private AI funding event requires a fresh one-time address.", quote.fresh_ephemeral_address));
        }
        if known_public_eoas.contains(norm) {
            push_reason(&mut reasons, "ephemeral_address_matches_public_eoa", "Refused: ephemeral deposit address matches one of your public wallet addresses.");
        }
    } else {
        push_reason(&mut reasons, "invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for freshEphemeralAddress ({}).", quote.fresh_ephemeral_address));
    }

    if quote.target != request.target { push_reason(&mut reasons, "target_mismatch", "Quote AI target does not match the requested AI provider."); }
    if quote.source_chain_id != request.source_chain_id { push_reason(&mut reasons, "source_chain_mismatch", "Quote source chain does not match the requested chain."); }
    if quote.destination_chain_id != request.target.destination_chain_id() {
        push_reason(&mut reasons, "destination_chain_mismatch", format!("Quote destination chain ({}) does not match {}'s canonical chain ({}).", quote.destination_chain_id.display_name(), request.target.as_str(), request.target.destination_chain_id().display_name()));
    }
    if !quote.source_token_symbol.eq_ignore_ascii_case(request.source_token_symbol.trim()) {
        push_reason(&mut reasons, "source_token_mismatch", "Quote source token does not match the requested source asset.");
    }
    if !quote.destination_token_symbol.eq_ignore_ascii_case(request.target.destination_token_symbol()) {
        push_reason(&mut reasons, "destination_token_mismatch", "Quote destination token does not match the selected AI rail.");
    }
    if let Some(addr) = non_empty_trim(quote.source_token_address.as_deref()) && !is_valid_eip55_address(addr, false) {
        push_reason(&mut reasons, "invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for sourceTokenAddress ({addr})."));
    }

    // Optional Phase 4 destinationDepositAddress validation (strict EIP-55, != main EOA, matches request).
    if let Some(dest) = non_empty_trim(quote.destination_deposit_address.as_deref()) {
        if let Some(norm_dest) = normalize_eip55_address(dest, false) {
            if known_public_eoas.contains(&norm_dest) {
                push_reason(&mut reasons, "destination_deposit_matches_public_eoa", "Refused: destination deposit address matches one of your public wallet addresses.");
            }
            if let Some(req_dest) = non_empty_trim(request.destination_deposit_address.as_deref()) && !dest.eq_ignore_ascii_case(req_dest) {
                push_reason(&mut reasons, "destination_deposit_mismatch", "Quote destination deposit address does not match the requested provider deposit address.");
            }
        } else {
            push_reason(&mut reasons, "invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for destinationDepositAddress ({dest})."));
        }
    } else if let Some(req_dest) = non_empty_trim(request.destination_deposit_address.as_deref()) {
        push_reason(&mut reasons, "destination_deposit_mismatch", format!("Quote omitted requested destinationDepositAddress ({req_dest})."));
    }

    let (req_amount, quote_amount) = (parse_decimal_e18(&request.source_amount_decimal), parse_decimal_e18(&quote.source_amount_decimal));
    let (min_received, fee) = (parse_decimal_e18(&quote.min_received_decimal), parse_decimal_e18(&quote.fee_decimal));
    match (req_amount, quote_amount) {
        (Some(ra), Some(qa)) if ra > 0 && qa > 0 => if ra != qa { push_reason(&mut reasons, "source_amount_mismatch", "Quote source amount does not match the requested amount."); },
        _ => push_reason(&mut reasons, "invalid_numeric_field", "Source amount must be a positive decimal number."),
    }
    if min_received.is_none_or(|v| v == 0) { push_reason(&mut reasons, "invalid_numeric_field", "Minimum received amount must be a positive decimal number."); }
    if fee.is_none() { push_reason(&mut reasons, "invalid_numeric_field", "Fee amount must be a non-negative decimal number."); }
    if request.max_slippage_bps < 0 || request.max_slippage_bps > policy.hard_max_slippage_bps {
        push_reason(&mut reasons, "slippage_exceeds_ceiling", format!("Requested slippage ({:.2}%) exceeds Cloak's {:.2}% hard ceiling.", f64::from(request.max_slippage_bps) / 100.0, f64::from(policy.hard_max_slippage_bps) / 100.0));
    }
    if let (Some(qa), Some(f)) = (quote_amount, fee) && qa > 0
        && let Some(fee_bps) = mul_div_u128(f, 10_000, qa) && i32::try_from(fee_bps).unwrap_or(i32::MAX) > policy.max_fee_ratio_bps
    {
        push_reason(&mut reasons, "fee_exceeds_ceiling", format!("Estimated funding fee exceeds Cloak's {:.2}% safety cap.", f64::from(policy.max_fee_ratio_bps) / 100.0));
    }

    check_oracle_freshness(&quote.chainlink_oracle, now_unix, &mut reasons);
    let (oracle_rate, top_rate) = (parse_decimal_e18(&quote.chainlink_oracle.reference_rate_decimal), parse_decimal_e18(&quote.chainlink_reference_rate_decimal));
    if oracle_rate.is_none_or(|r| r == 0) || top_rate != oracle_rate {
        push_reason(&mut reasons, "oracle_rate_mismatch", "Chainlink reference rate is missing or inconsistent with the oracle attestation.");
    } else if let (Some(qa), Some(f), Some(rate), Some(min_r)) = (quote_amount, fee, oracle_rate, min_received) && qa > f {
        if let Some(fair_dest) = mul_e18(qa - f, rate) {
            let tol_bps = request.max_slippage_bps.clamp(0, policy.hard_max_slippage_bps).saturating_add(policy.max_oracle_spread_bps);
            let keep_bps = u128::try_from((10_000 - tol_bps).max(0)).unwrap_or(0);
            if let Some(floor) = mul_div_u128(fair_dest, keep_bps, 10_000) && min_r < floor {
                push_reason(&mut reasons, "min_received_below_oracle_floor", format!("Minimum received ({}) is below the Chainlink + fee/slippage safety floor ({}).", quote.min_received_decimal, format_e18_compact(floor)));
            }
        }
    }

    let expected_hash = quote.compute_canonical_sha256();
    check_expiry_hash_replay(
        now_unix, quote.expires_at_unix, "This Private AI funding quote has expired. Request a fresh quote before confirming.",
        &expected_hash, &quote.exact_quote_sha256, consumed_quote_hashes,
        "This funding quote was already submitted. Request a fresh quote.", &mut reasons,
    );

    let approved = reasons.is_empty();
    PrivateAiFundVerificationDto {
        approved, reasons,
        verified_quote_sha256: approved.then_some(expected_hash),
        normalized_ephemeral_address: approved.then_some(normalized_ephemeral).flatten(),
    }
}

// ---------------------------------------------------------------------------
// Persisted Single-Use Replay & Ephemeral Address Ledger (Owner-Only Disk)
// ---------------------------------------------------------------------------

camel_struct!(@default struct PersistedPhase3Ledger {
    #[serde(default)] consumed_quote_hashes: Vec<String>,
    #[serde(default)] used_ephemeral_addresses: Vec<String>,
});

#[derive(Debug, Clone)]
pub struct CachedSwapQuote { pub request: PrivateSwapQuoteRequestDto, pub quote: PrivateSwapQuoteDto }
#[derive(Debug, Clone)]
pub struct CachedAiFundQuote { pub request: PrivateAiFundQuoteRequestDto, pub quote: PrivateAiFundQuoteDto }

struct LedgerInner {
    consumed_quote_hashes: HashSet<String>,
    used_ephemeral_addresses: HashSet<String>,
    pending_swaps: HashMap<String, CachedSwapQuote>,
    pending_ai_funds: HashMap<String, CachedAiFundQuote>,
}

pub struct Phase3ExecutionLedger { file_path: PathBuf, inner: Mutex<LedgerInner> }

fn clean_set(items: Vec<String>) -> HashSet<String> {
    items.into_iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect()
}

impl Phase3ExecutionLedger {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("Shielded Wallet").join("phase3-ledger.json");
        let p: PersistedPhase3Ledger = fs::read(&file_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self {
            file_path,
            inner: Mutex::new(LedgerInner {
                consumed_quote_hashes: clean_set(p.consumed_quote_hashes),
                used_ephemeral_addresses: clean_set(p.used_ephemeral_addresses),
                pending_swaps: HashMap::new(), pending_ai_funds: HashMap::new(),
            }),
        }
    }
    pub fn consumed_quote_hashes(&self) -> HashSet<String> { self.inner.lock().map(|g| g.consumed_quote_hashes.clone()).unwrap_or_default() }
    pub fn used_ephemeral_addresses(&self) -> HashSet<String> { self.inner.lock().map(|g| g.used_ephemeral_addresses.clone()).unwrap_or_default() }
    pub fn cache_swap_quote(&self, request: PrivateSwapQuoteRequestDto, quote: PrivateSwapQuoteDto) {
        if let Ok(mut g) = self.inner.lock() { g.pending_swaps.insert(quote.quote_id.clone(), CachedSwapQuote { request, quote }); }
    }
    pub fn get_swap_quote(&self, quote_id: &str) -> Option<CachedSwapQuote> {
        self.inner.lock().ok().and_then(|g| g.pending_swaps.get(quote_id).cloned())
    }
    pub fn cache_ai_fund_quote(&self, request: PrivateAiFundQuoteRequestDto, quote: PrivateAiFundQuoteDto) {
        if let Ok(mut g) = self.inner.lock() { g.pending_ai_funds.insert(quote.quote_id.clone(), CachedAiFundQuote { request, quote }); }
    }
    pub fn get_ai_fund_quote(&self, quote_id: &str) -> Option<CachedAiFundQuote> {
        self.inner.lock().ok().and_then(|g| g.pending_ai_funds.get(quote_id).cloned())
    }
    pub fn mark_swap_consumed(&self, quote_id: &str, quote_sha256: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.pending_swaps.remove(quote_id);
            g.consumed_quote_hashes.insert(quote_sha256.trim().to_ascii_lowercase());
            self.persist_locked(&g);
        }
    }
    pub fn mark_ai_fund_consumed(&self, quote_id: &str, quote_sha256: &str, ephemeral_address: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.pending_ai_funds.remove(quote_id);
            g.consumed_quote_hashes.insert(quote_sha256.trim().to_ascii_lowercase());
            g.used_ephemeral_addresses.insert(ephemeral_address.trim().to_ascii_lowercase());
            self.persist_locked(&g);
        }
    }
    pub fn clear_pending(&self) {
        if let Ok(mut g) = self.inner.lock() { g.pending_swaps.clear(); g.pending_ai_funds.clear(); }
    }
    fn persist_locked(&self, g: &LedgerInner) {
        let mut hashes: Vec<String> = g.consumed_quote_hashes.iter().cloned().collect();
        let mut addrs: Vec<String> = g.used_ephemeral_addresses.iter().cloned().collect();
        hashes.sort(); addrs.sort();
        if let Ok(bytes) = serde_json::to_vec_pretty(&PersistedPhase3Ledger { consumed_quote_hashes: hashes, used_ephemeral_addresses: addrs }) {
            let _ = write_owner_only_atomically(&self.file_path, &bytes);
        }
    }
}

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
            source_chain_id: ShieldedChainId::Ethereum, destination_chain_id: ShieldedChainId::Base,
            sell_token_symbol: "USDC".into(), sell_token_address: Some(USDC_MAINNET.into()),
            buy_token_symbol: "ETH".into(), buy_token_address: Some(WETH_MAINNET.into()),
            sell_amount_decimal: "2500".into(), max_slippage_bps: 50,
            preferred_rail: Some(ShieldedBridgeRail::Across), recipient_address: None,
        }
    }

    fn sample_swap_quote(now_unix: i64) -> PrivateSwapQuoteDto {
        let mut q = PrivateSwapQuoteDto {
            quote_id: "swap-q-1".into(), rail: ShieldedBridgeRail::Across,
            source_chain_id: ShieldedChainId::Ethereum, destination_chain_id: ShieldedChainId::Base,
            sell_token_symbol: "USDC".into(), sell_token_address: Some(USDC_MAINNET.into()),
            buy_token_symbol: "ETH".into(), buy_token_address: Some(WETH_MAINNET.into()),
            sell_amount_decimal: "2500".into(), expected_buy_amount_decimal: "0.998".into(),
            min_buy_amount_decimal: "0.994".into(), fee_decimal: "3.50".into(),
            slippage_bps: 40, price_impact_bps: 18,
            chainlink_oracle: ChainlinkOracleReferenceDto {
                feed_address: ETH_USD_CHAINLINK_FEED.into(), pair_label: "USDC / ETH".into(),
                reference_rate_decimal: "0.0004".into(), updated_at_unix: now_unix - 120,
                heartbeat_seconds: 3600, round_id: Some("18446744073709551617".into()),
            },
            isolated_tor_circuit_id: Some("tor-circ-9f8e7d6c".into()), router_address: Some(COW_SETTLEMENT.into()),
            recipient_address: None, expires_at_unix: now_unix + 120, exact_quote_sha256: String::new(),
        };
        q.exact_quote_sha256 = q.compute_canonical_sha256();
        q
    }

    fn sample_ai_request() -> PrivateAiFundQuoteRequestDto {
        PrivateAiFundQuoteRequestDto {
            target: PrivateAiFundingTarget::VeniceBaseUsdc, source_chain_id: ShieldedChainId::Ethereum,
            source_token_symbol: "USDC".into(), source_token_address: Some(USDC_MAINNET.into()),
            source_amount_decimal: "25".into(), max_slippage_bps: 50,
            require_isolated_tor_circuit: true, destination_deposit_address: None,
        }
    }

    fn sample_ai_quote(now_unix: i64) -> PrivateAiFundQuoteDto {
        let mut q = PrivateAiFundQuoteDto {
            quote_id: "ai-q-1".into(), target: PrivateAiFundingTarget::VeniceBaseUsdc,
            source_chain_id: ShieldedChainId::Ethereum, destination_chain_id: ShieldedChainId::Base,
            source_token_symbol: "USDC".into(), source_token_address: Some(USDC_MAINNET.into()),
            source_amount_decimal: "25".into(), destination_token_symbol: "USDC".into(),
            fresh_ephemeral_address: FRESH_EPHEMERAL.into(), address_index: 7,
            isolated_tor_circuit_id: "tor-ai-1a2b3c4d".into(),
            route_summary: "Ethereum Shielded USDC -> Across -> Base Ephemeral USDC".into(),
            estimated_ai_credits_usd: "24.65".into(), min_received_decimal: "24.50".into(),
            fee_decimal: "0.35".into(), chainlink_reference_rate_decimal: "1.0".into(),
            chainlink_oracle: ChainlinkOracleReferenceDto {
                feed_address: ETH_USD_CHAINLINK_FEED.into(), pair_label: "USDC / USD".into(),
                reference_rate_decimal: "1.0".into(), updated_at_unix: now_unix - 60,
                heartbeat_seconds: 3600, round_id: Some("991".into()),
            },
            expires_at_unix: now_unix + 120, exact_quote_sha256: String::new(),
            privacy_guarantees: vec!["Funded from shielded RAILGUN pool over an isolated Tor circuit.".into()],
            residual_risks: vec!["Exact deposit timing and amount remain visible on the public Base destination.".into()],
            destination_deposit_address: None,
        };
        q.exact_quote_sha256 = q.compute_canonical_sha256();
        q
    }

    #[test]
    fn keccak256_and_eip55_match_ethereum_vectors() {
        assert_eq!(hex::encode(keccak256(b"")), "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470");
        assert_eq!(hex::encode(keccak256(b"abc")), "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45");
        assert!(is_valid_eip55_address(ETH_USD_CHAINLINK_FEED, false));
        assert!(is_valid_eip55_address(USDC_MAINNET, false));
        assert!(is_valid_eip55_address(USER_PUBLIC_EOA, false));
        assert!(is_valid_eip55_address(&USDC_MAINNET.to_ascii_lowercase(), false));
        assert!(!is_valid_eip55_address("0xa0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", false));
        assert!(!is_valid_eip55_address(ZERO_EVM_ADDRESS, false));
        assert!(is_valid_eip55_address(ZERO_EVM_ADDRESS, true));
    }

    #[test]
    fn swap_verifier_approves_valid_quote_and_rejects_every_tamper_class() {
        let now = 1_780_000_000;
        let (req, good, empty) = (sample_swap_request(), sample_swap_quote(now), HashSet::new());
        let check = |q: &PrivateSwapQuoteDto, p, c: &HashSet<String>, t| {
            verify_private_swap_quote(q, &req, p, true, c, t, SwapVerificationPolicy::default())
        };
        let rehash = |mut q: PrivateSwapQuoteDto, f: fn(&mut PrivateSwapQuoteDto)| { f(&mut q); q.exact_quote_sha256 = q.compute_canonical_sha256(); q };

        let res = check(&good, CoreSecurityProfile::PrivateCloud, &empty, now);
        assert!(res.approved, "unexpected rejection: {:?}", res.reasons);
        assert_eq!(res.verified_quote_sha256.as_deref(), Some(good.exact_quote_sha256.as_str()));

        let assert_rej = |r: PrivateSwapVerificationDto, code: &str| {
            assert!(!r.approved); assert!(r.reasons.iter().any(|x| x.code == code), "expected {code}, got {:?}", r.reasons);
        };
        assert_rej(check(&good, CoreSecurityProfile::LocalOnly, &empty, now), "profile_blocked");
        assert_rej(check(&rehash(good.clone(), |q| q.slippage_bps = 120), CoreSecurityProfile::PrivateCloud, &empty, now), "slippage_exceeds_ceiling");
        let mut stale = good.clone(); stale.chainlink_oracle.updated_at_unix = now - 7200; stale.exact_quote_sha256 = stale.compute_canonical_sha256();
        assert_rej(check(&stale, CoreSecurityProfile::PrivateCloud, &empty, now), "oracle_stale");
        let mut future = good.clone(); future.chainlink_oracle.updated_at_unix = now + 300; future.exact_quote_sha256 = future.compute_canonical_sha256();
        assert_rej(check(&future, CoreSecurityProfile::PrivateCloud, &empty, now), "oracle_future_skew");
        assert_rej(check(&rehash(good.clone(), |q| { q.expected_buy_amount_decimal = "0.90".into(); q.min_buy_amount_decimal = "0.896".into(); }), CoreSecurityProfile::PrivateCloud, &empty, now), "oracle_rate_divergence");
        assert_rej(check(&rehash(good.clone(), |q| q.isolated_tor_circuit_id = None), CoreSecurityProfile::AnonCloud, &empty, now), "missing_isolated_tor_circuit");
        let mut bad_hash = good.clone(); bad_hash.exact_quote_sha256 = "0".repeat(64);
        assert_rej(check(&bad_hash, CoreSecurityProfile::PrivateCloud, &empty, now), "quote_hash_mismatch");
        assert_rej(check(&good, CoreSecurityProfile::PrivateCloud, &empty, now + 121), "quote_expired");
        let consumed = HashSet::from([good.exact_quote_sha256.clone()]);
        assert_rej(check(&good, CoreSecurityProfile::PrivateCloud, &consumed, now), "quote_already_consumed");
    }

    #[test]
    fn ai_fund_verifier_enforces_ephemeral_uniqueness_eoa_separation_and_profiles() {
        let now = 1_780_000_000;
        let (req, good, empty) = (sample_ai_request(), sample_ai_quote(now), HashSet::new());
        let public_eoas = HashSet::from([USER_PUBLIC_EOA.to_ascii_lowercase()]);
        let check = |q: &PrivateAiFundQuoteDto, r: &PrivateAiFundQuoteRequestDto, p, used: &HashSet<String>| {
            verify_private_ai_fund_quote(q, r, p, true, used, &public_eoas, &empty, now, AiFundVerificationPolicy::default())
        };

        let ok = check(&good, &req, CoreSecurityProfile::PrivateCloud, &empty);
        assert!(ok.approved, "unexpected rejection: {:?}", ok.reasons);
        let anon_blocked = check(&good, &req, CoreSecurityProfile::AnonCloud, &empty);
        assert!(!anon_blocked.approved && anon_blocked.reasons.iter().any(|r| r.code == "profile_blocked"));
        let used = HashSet::from([FRESH_EPHEMERAL.to_ascii_lowercase()]);
        let reused = check(&good, &req, CoreSecurityProfile::PrivateCloud, &used);
        assert!(!reused.approved && reused.reasons.iter().any(|r| r.code == "ephemeral_address_reused"));

        let mut eoa_collision = good.clone();
        eoa_collision.fresh_ephemeral_address = USER_PUBLIC_EOA.into();
        eoa_collision.exact_quote_sha256 = eoa_collision.compute_canonical_sha256();
        let collided = check(&eoa_collision, &req, CoreSecurityProfile::PrivateCloud, &empty);
        assert!(!collided.approved && collided.reasons.iter().any(|r| r.code == "ephemeral_address_matches_public_eoa"));

        let dir = tempfile::tempdir().unwrap();
        let ledger = Phase3ExecutionLedger::open(dir.path());
        ledger.mark_ai_fund_consumed(&good.quote_id, &good.exact_quote_sha256, FRESH_EPHEMERAL);
        let reopened = Phase3ExecutionLedger::open(dir.path());
        assert!(reopened.consumed_quote_hashes().contains(&good.exact_quote_sha256));
        assert!(reopened.used_ephemeral_addresses().contains(&FRESH_EPHEMERAL.to_ascii_lowercase()));

        let provider_deposit = "0x9008D19f58AAbD9eD0D60971565AA8510560ab41";
        let hash_24 = good.compute_canonical_sha256();
        let mut req_p4 = sample_ai_request(); req_p4.destination_deposit_address = Some(provider_deposit.into());
        let mut quote_p4 = good.clone(); quote_p4.destination_deposit_address = Some(provider_deposit.into());
        let hash_25 = quote_p4.compute_canonical_sha256();
        assert_ne!(hash_24, hash_25);
        quote_p4.exact_quote_sha256 = hash_25;
        let ok_p4 = check(&quote_p4, &req_p4, CoreSecurityProfile::PrivateCloud, &empty);
        assert!(ok_p4.approved, "unexpected Phase 4 rejection: {:?}", ok_p4.reasons);

        let mut req_eoa = sample_ai_request(); req_eoa.destination_deposit_address = Some(USER_PUBLIC_EOA.into());
        let mut quote_eoa = good.clone(); quote_eoa.destination_deposit_address = Some(USER_PUBLIC_EOA.into());
        quote_eoa.exact_quote_sha256 = quote_eoa.compute_canonical_sha256();
        let bad_p4 = check(&quote_eoa, &req_eoa, CoreSecurityProfile::PrivateCloud, &empty);
        assert!(!bad_p4.approved && bad_p4.reasons.iter().any(|r| r.code == "destination_deposit_matches_public_eoa"));
    }
}
