//! RailOxide Plan — Phase 3B: Windows Multi-Chain RAILGUN + Verified Private Swaps
//! & 1-Click "Fund Private AI From Shielded Pool" independent fail-closed verifier.

use std::{collections::{HashMap, HashSet}, fs, path::{Path, PathBuf}, sync::Mutex};
use cloak_core::{SecurityProfile as CoreSecurityProfile, write_owner_only_atomically};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const CANONICAL_FIELD_SEPARATOR: &str = "\u{1F}";
const MAX_ORACLE_FUTURE_SKEW_SECS: i64 = 60;
const DECIMAL_SCALE: usize = 18;
const DECIMAL_UNIT: u128 = 1_000_000_000_000_000_000;

#[allow(unused_imports)]
pub use cloak_core::keccak256;
camel_enum!(pub enum Phase2DataStatus { Available, Empty, Unavailable });

fn hex_addr_body(address: &str, allow_upper: bool) -> Option<(&str, &str)> {
    let t = address.trim();
    let h = t.strip_prefix("0x").or_else(|| allow_upper.then(|| t.strip_prefix("0X")).flatten())?;
    (h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())).then_some((t, h))
}
pub fn to_eip55_checksum(address: &str) -> Option<String> { Some(cloak_core::to_eip55_checksum(&hex::decode(hex_addr_body(address, true)?.1).ok()?)) }
pub fn is_valid_eip55_address(address: &str, allow_zero: bool) -> bool {
    let Some((t, h)) = hex_addr_body(address, false) else { return false; };
    if !allow_zero && h.bytes().all(|b| b == b'0') { return false; }
    let mixed = h.bytes().any(|b| b.is_ascii_lowercase()) && h.bytes().any(|b| b.is_ascii_uppercase());
    !mixed || to_eip55_checksum(t).as_deref() == Some(t)
}
pub fn normalize_eip55_address(address: &str, allow_zero: bool) -> Option<String> { is_valid_eip55_address(address, allow_zero).then(|| address.trim().to_ascii_lowercase()) }

// --- Exact Non-Float Fixed-Point Decimal Arithmetic (18-decimal precision) ---
pub fn parse_decimal_e18(raw: &str) -> Option<u128> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with(['-', '+']) { return None; }
    let (w, f) = s.split_once('.').unwrap_or((s, ""));
    if f.contains('.') || (w.is_empty() && f.is_empty()) || !w.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit()) { return None; }
    let whole = if w.is_empty() { 0 } else { w.parse::<u128>().ok()? };
    let frac = f.bytes().chain(std::iter::repeat(b'0')).take(DECIMAL_SCALE).fold(0u128, |acc, b| acc * 10 + u128::from(b - b'0'));
    whole.checked_mul(DECIMAL_UNIT)?.checked_add(frac)
}
fn mul_div_u128(a: u128, b: u128, denom: u128) -> Option<u128> {
    if denom == 0 { return None; }
    const LO: u128 = 0xFFFF_FFFF_FFFF_FFFF;
    let (p0, p1, p2, p3) = ((a & LO) * (b & LO), (a & LO) * (b >> 64), (a >> 64) * (b & LO), (a >> 64) * (b >> 64));
    let mid = (p0 >> 64) + (p1 & LO) + (p2 & LO);
    let (lo, hi) = ((p0 & LO) | (mid << 64), p3 + (p1 >> 64) + (p2 >> 64) + (mid >> 64));
    if hi >= denom { return None; }
    if hi == 0 { return Some(lo / denom); }
    let (mut r_hi, mut r_lo, mut q) = (hi, lo, 0u128);
    for _ in 0..128 {
        let c = r_hi >> 127;
        r_hi = (r_hi << 1) | (r_lo >> 127); r_lo <<= 1; q <<= 1;
        if c != 0 || r_hi >= denom { r_hi = r_hi.wrapping_sub(denom); q |= 1; }
    }
    Some(q)
}
fn shortfall_bps_ceil(fair: u128, actual: u128) -> Option<i32> {
    if fair == 0 { return None; }
    if actual >= fair { return Some(0); }
    let sf = fair - actual;
    let (floor, exact) = (mul_div_u128(sf, 10_000, fair)?, mul_div_u128(sf, 10_000, 1)?);
    Some(i32::try_from(if floor.checked_mul(fair).is_none_or(|c| c < exact) { floor.saturating_add(1) } else { floor }).unwrap_or(i32::MAX))
}
fn format_e18_compact(val: u128) -> String {
    let (w, frac) = (val / DECIMAL_UNIT, val % DECIMAL_UNIT);
    if frac == 0 { return w.to_string(); }
    let f = format!("{frac:018}");
    let t = f.trim_end_matches('0');
    let capped = t[..t.len().min(6)].trim_end_matches('0');
    if capped.is_empty() { w.to_string() } else { format!("{w}.{capped}") }
}
fn normalize_loose_key(raw: &str) -> String { raw.chars().filter(|c| !matches!(c, '_' | '-' | ' ')).map(|c| c.to_ascii_lowercase()).collect() }
fn non_empty_trim(opt: Option<&str>) -> Option<&str> { opt.map(str::trim).filter(|s| !s.is_empty()) }
fn opt_lower(s: &Option<String>) -> String { s.as_deref().unwrap_or("").to_ascii_lowercase() }
fn default_true() -> bool { true }
fn quote_canonical_sha256(head: &[String], o: &ChainlinkOracleReferenceDto, tail: &[String]) -> String {
    let mut fields = Vec::with_capacity(head.len() + 6 + tail.len());
    fields.extend_from_slice(head);
    fields.extend([o.feed_address.to_ascii_lowercase(), o.pair_label.clone(), o.reference_rate_decimal.trim().into(), o.updated_at_unix.to_string(), o.heartbeat_seconds.to_string(), o.round_id.clone().unwrap_or_default()]);
    fields.extend_from_slice(tail);
    hex::encode(Sha256::digest(fields.join(CANONICAL_FIELD_SEPARATOR).as_bytes()))
}

macro_rules! loose_str_enum {
    ($v:vis enum $name:ident { $($var:ident => $canon:literal | $($alias:literal)|+),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)] $v enum $name { $($var),+ }
        impl $name { pub fn as_str(self) -> &'static str { match self { $(Self::$var => $canon),+ } } }
        impl Serialize for $name { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self.as_str()) } }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(d)?;
                match normalize_loose_key(&raw).as_str() { $($($alias)|+ => Ok(Self::$var),)+ _ => Err(serde::de::Error::custom(format!("unknown {} '{raw}'", stringify!($name)))) }
            }
        }
    };
}

// --- Unified Multi-Chain Enum & Bridge Rail Models ---
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u64)]
pub enum ShieldedChainId { Ethereum = 1, Arbitrum = 42_161, Polygon = 137, Base = 8_453, Tempo = 4_217, Arc = 5_042, Sepolia = 11_155_111, LocalTestchain = 31_337 }
pub type ShieldedWalletNetwork = ShieldedChainId;

type ChainMeta = (ShieldedChainId, u64, &'static str, &'static str, &'static str, bool, bool, Option<&'static str>, &'static [&'static str], &'static [&'static str]);
const CHAIN_META: &[ChainMeta] = &[
    (ShieldedChainId::Ethereum, 1, "ethereum", "Ethereum", "ETH", false, true, Some("ethereum-rpc.publicnode.com"), &["direct", "cow", "across", "cctp"], &["ETH", "WETH", "USDC", "DAI"]),
    (ShieldedChainId::Arbitrum, 42_161, "arbitrum", "Arbitrum", "ETH", false, true, Some("arbitrum-one-rpc.publicnode.com"), &["direct", "cow", "across", "cctp"], &["ETH", "WETH", "USDC", "USDT"]),
    (ShieldedChainId::Polygon, 137, "polygon", "Polygon", "POL", false, true, Some("polygon-bor-rpc.publicnode.com"), &["direct", "across", "cctp"], &["POL", "USDC", "WETH"]),
    (ShieldedChainId::Base, 8_453, "base", "Base", "ETH", false, false, Some("base-rpc.publicnode.com"), &["cow", "across", "cctp"], &["ETH", "USDC"]),
    (ShieldedChainId::Arc, 5_042, "arc", "Arc", "USDC", false, false, Some("rpc.arc.network"), &["cctp", "across"], &["USDC"]),
    (ShieldedChainId::Tempo, 4_217, "tempo", "Tempo", "USDC.e", false, false, Some("rpc.tempo.xyz"), &["across"], &["USDC.e"]),
    (ShieldedChainId::Sepolia, 11_155_111, "sepolia", "Sepolia", "ETH", true, true, Some("ethereum-sepolia-rpc.publicnode.com"), &["direct", "cow"], &["ETH", "WETH", "USDC"]),
    (ShieldedChainId::LocalTestchain, 31_337, "testChain", "Local test chain", "ETH", true, true, None, &[], &[]),
];
impl ShieldedChainId {
    fn meta(self) -> &'static ChainMeta { CHAIN_META.iter().find(|r| r.0 == self).expect("chain in CHAIN_META") }
    pub fn raw_id(self) -> u64 { self as u64 }
    pub fn from_u64(id: u64) -> Option<Self> { CHAIN_META.iter().find(|r| r.1 == id).map(|r| r.0) }
    pub fn network_name(self) -> &'static str { self.meta().2 }
    pub fn display_name(self) -> &'static str { self.meta().3 }
    pub fn rpc_host(self) -> Option<&'static str> { self.meta().7 }
    pub fn from_str_loose(raw: &str) -> Option<Self> {
        let t = raw.trim();
        if let Ok(num) = t.parse::<u64>() { return Self::from_u64(num); }
        match normalize_loose_key(t).as_str() {
            "ethereum" | "mainnet" | "eth" => Some(Self::Ethereum), "arbitrum" | "arbitrumone" | "arb" => Some(Self::Arbitrum),
            "polygon" | "matic" | "pol" => Some(Self::Polygon), "base" => Some(Self::Base), "tempo" => Some(Self::Tempo),
            "arc" => Some(Self::Arc), "sepolia" => Some(Self::Sepolia),
            "localtestchain" | "testchain" | "anvil" | "local" => Some(Self::LocalTestchain), _ => None,
        }
    }
}
impl Serialize for ShieldedChainId { fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_u64(self.raw_id()) } }
impl<'de> Deserialize<'de> for ShieldedChainId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::Number(n) => n.as_u64().and_then(Self::from_u64).ok_or_else(|| serde::de::Error::custom(format!("unsupported chainId {n}"))),
            Value::String(s) => Self::from_str_loose(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown chainId '{s}'"))),
            other => Err(serde::de::Error::custom(format!("expected chainId number or string, got {other}"))),
        }
    }
}
pub mod network_name_serde {
    use super::*;
    pub fn serialize<S: Serializer>(net: &ShieldedChainId, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(net.network_name()) }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ShieldedChainId, D::Error> { let raw = String::deserialize(d)?; ShieldedChainId::from_str_loose(&raw).ok_or_else(|| serde::de::Error::custom(format!("unknown network '{raw}'"))) }
}
loose_str_enum!(pub enum ShieldedBridgeRail { Cow => "cow" | "cow" | "cowswap" | "cowprotocol", Across => "across" | "across" | "acrossprotocol", Cctp => "cctp" | "cctp" | "circlecctp", Direct => "direct" | "direct" | "railgun" | "native" });
pub fn fallback_supported_chains() -> Vec<Value> {
    CHAIN_META.iter().filter(|r| !r.8.is_empty()).map(|&(_, id, _, name, sym, testnet, pool, _, rails, tokens)| json!({
        "chainId": id, "name": name, "nativeSymbol": sym, "isTestnet": testnet, "hasNativeRailgunPool": pool, "availableRails": rails, "supportedTokens": tokens, "enabled": true,
    })).collect()
}

// --- Chainlink Oracle, Private Swap & AI Funding DTOs + Deep QuoteVerifier ---
camel_struct!(pub struct ChainlinkOracleReferenceDto { pub feed_address: String, pub pair_label: String, pub reference_rate_decimal: String, pub updated_at_unix: i64, pub heartbeat_seconds: i64, #[serde(default)] pub round_id: Option<String> });
camel_struct!(pub struct Phase3RejectionItemDto { pub code: String, pub message: String });
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase3QuoteResponseDto<Q, V> { pub status: Phase2DataStatus, pub reason: Option<String>, pub quote: Option<Q>, pub verification: Option<V> }

camel_struct!(pub struct PrivateSwapQuoteRequestDto {
    pub source_chain_id: ShieldedChainId, pub destination_chain_id: ShieldedChainId, pub sell_token_symbol: String, #[serde(default)] pub sell_token_address: Option<String>,
    pub buy_token_symbol: String, #[serde(default)] pub buy_token_address: Option<String>, pub sell_amount_decimal: String, pub max_slippage_bps: i32,
    #[serde(default)] pub preferred_rail: Option<ShieldedBridgeRail>, #[serde(default)] pub recipient_address: Option<String>,
});
camel_struct!(pub struct PrivateSwapQuoteDto {
    pub quote_id: String, pub rail: ShieldedBridgeRail, pub source_chain_id: ShieldedChainId, pub destination_chain_id: ShieldedChainId,
    pub sell_token_symbol: String, #[serde(default)] pub sell_token_address: Option<String>, pub buy_token_symbol: String, #[serde(default)] pub buy_token_address: Option<String>,
    pub sell_amount_decimal: String, pub expected_buy_amount_decimal: String, pub min_buy_amount_decimal: String, pub fee_decimal: String,
    pub slippage_bps: i32, pub price_impact_bps: i32, pub chainlink_oracle: ChainlinkOracleReferenceDto, #[serde(default)] pub isolated_tor_circuit_id: Option<String>,
    #[serde(default)] pub router_address: Option<String>, #[serde(default)] pub recipient_address: Option<String>, pub expires_at_unix: i64, pub exact_quote_sha256: String,
});
impl PrivateSwapQuoteDto {
    pub fn compute_canonical_sha256(&self) -> String {
        quote_canonical_sha256(&[
            "cloak.private_swap_quote.v1".into(), self.quote_id.clone(), self.rail.as_str().into(), self.source_chain_id.raw_id().to_string(), self.destination_chain_id.raw_id().to_string(),
            self.sell_token_symbol.to_ascii_uppercase(), opt_lower(&self.sell_token_address), self.buy_token_symbol.to_ascii_uppercase(), opt_lower(&self.buy_token_address),
            self.sell_amount_decimal.trim().into(), self.expected_buy_amount_decimal.trim().into(), self.min_buy_amount_decimal.trim().into(), self.fee_decimal.trim().into(),
            self.slippage_bps.to_string(), self.price_impact_bps.to_string(),
        ], &self.chainlink_oracle, &[self.isolated_tor_circuit_id.clone().unwrap_or_default(), opt_lower(&self.router_address), opt_lower(&self.recipient_address), self.expires_at_unix.to_string()])
    }
}
camel_struct!(pub struct PrivateSwapVerificationDto { pub approved: bool, pub reasons: Vec<Phase3RejectionItemDto>, pub verified_quote_sha256: Option<String>, pub oracle_deviation_bps: Option<i32> });
pub type PrivateSwapQuoteResponseDto = Phase3QuoteResponseDto<PrivateSwapQuoteDto, PrivateSwapVerificationDto>;
camel_struct!(pub struct PrivateSwapExecuteRequestDto { pub quote_id: String, pub exact_quote_sha256: String, #[serde(default)] pub isolated_tor_circuit_id: Option<String> });
#[derive(Debug, Clone, Copy)]
pub struct SwapVerificationPolicy { pub hard_max_slippage_bps: i32, pub max_price_impact_bps: i32, pub max_oracle_deviation_bps: i32, pub require_isolated_tor_circuit: bool }
impl Default for SwapVerificationPolicy { fn default() -> Self { Self { hard_max_slippage_bps: 300, max_price_impact_bps: 500, max_oracle_deviation_bps: 250, require_isolated_tor_circuit: true } } }

loose_str_enum!(pub enum PrivateAiFundingTarget { ZkapiEth => "zkapiEth" | "zkapieth" | "zkapi", VeniceBaseUsdc => "veniceBaseUsdc" | "venicebaseusdc" | "veniceusdc" | "venice", BoundlessTempoUsdce => "boundlessTempoUsdce" | "boundlesstempousdce" | "boundlessusdce" | "tempo" | "boundless" });
impl PrivateAiFundingTarget {
    pub fn destination_chain_id(self) -> ShieldedChainId { match self { Self::ZkapiEth => ShieldedChainId::Ethereum, Self::VeniceBaseUsdc => ShieldedChainId::Base, Self::BoundlessTempoUsdce => ShieldedChainId::Tempo } }
    pub fn destination_token_symbol(self) -> &'static str { match self { Self::ZkapiEth => "ETH", Self::VeniceBaseUsdc => "USDC", Self::BoundlessTempoUsdce => "USDC.e" } }
    pub fn is_allowed(self, profile: CoreSecurityProfile) -> bool { match self { Self::ZkapiEth => profile.allows_zkapi(), _ => profile.allows_token_inference() } }
}
camel_struct!(pub struct PrivateAiFundQuoteRequestDto {
    pub target: PrivateAiFundingTarget, pub source_chain_id: ShieldedChainId, pub source_token_symbol: String, #[serde(default)] pub source_token_address: Option<String>,
    pub source_amount_decimal: String, pub max_slippage_bps: i32, #[serde(default = "default_true")] pub require_isolated_tor_circuit: bool, #[serde(default, skip_serializing_if = "Option::is_none")] pub destination_deposit_address: Option<String>,
});
camel_struct!(pub struct PrivateAiFundQuoteDto {
    pub quote_id: String, pub target: PrivateAiFundingTarget, pub source_chain_id: ShieldedChainId, pub destination_chain_id: ShieldedChainId,
    pub source_token_symbol: String, #[serde(default)] pub source_token_address: Option<String>, pub source_amount_decimal: String, pub destination_token_symbol: String,
    pub fresh_ephemeral_address: String, pub address_index: u32, pub isolated_tor_circuit_id: String, pub route_summary: String, pub estimated_ai_credits_usd: String,
    pub min_received_decimal: String, pub fee_decimal: String, pub chainlink_reference_rate_decimal: String, pub chainlink_oracle: ChainlinkOracleReferenceDto,
    pub expires_at_unix: i64, pub exact_quote_sha256: String, #[serde(default)] pub privacy_guarantees: Vec<String>, #[serde(default)] pub residual_risks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub destination_deposit_address: Option<String>,
});
impl PrivateAiFundQuoteDto {
    pub fn compute_canonical_sha256(&self) -> String {
        let mut tail = vec![self.expires_at_unix.to_string()];
        if let Some(dest) = non_empty_trim(self.destination_deposit_address.as_deref()) { tail.push(dest.to_ascii_lowercase()); }
        quote_canonical_sha256(&[
            "cloak.private_ai_fund_quote.v1".into(), self.quote_id.clone(), self.target.as_str().into(), self.source_chain_id.raw_id().to_string(), self.destination_chain_id.raw_id().to_string(),
            self.source_token_symbol.to_ascii_uppercase(), opt_lower(&self.source_token_address), self.source_amount_decimal.trim().into(), self.destination_token_symbol.to_ascii_uppercase(),
            self.fresh_ephemeral_address.to_ascii_lowercase(), self.address_index.to_string(), self.isolated_tor_circuit_id.trim().into(), self.route_summary.clone(),
            self.estimated_ai_credits_usd.trim().into(), self.min_received_decimal.trim().into(), self.fee_decimal.trim().into(), self.chainlink_reference_rate_decimal.trim().into(),
        ], &self.chainlink_oracle, &tail)
    }
}
camel_struct!(pub struct PrivateAiFundVerificationDto { pub approved: bool, pub reasons: Vec<Phase3RejectionItemDto>, pub verified_quote_sha256: Option<String>, pub normalized_ephemeral_address: Option<String> });
pub type PrivateAiFundQuoteResponseDto = Phase3QuoteResponseDto<PrivateAiFundQuoteDto, PrivateAiFundVerificationDto>;
camel_struct!(pub struct PrivateAiFundExecuteRequestDto { pub quote_id: String, pub exact_quote_sha256: String, pub fresh_ephemeral_address: String, pub isolated_tor_circuit_id: String });
#[derive(Debug, Clone, Copy)]
pub struct AiFundVerificationPolicy { pub hard_max_slippage_bps: i32, pub max_fee_ratio_bps: i32, pub max_oracle_spread_bps: i32, pub require_isolated_tor_circuit: bool }
impl Default for AiFundVerificationPolicy { fn default() -> Self { Self { hard_max_slippage_bps: 300, max_fee_ratio_bps: 1500, max_oracle_spread_bps: 250, require_isolated_tor_circuit: true } } }

struct QuoteVerifier(Vec<Phase3RejectionItemDto>);
impl QuoteVerifier {
    fn reject(&mut self, code: &str, msg: impl Into<String>) { self.0.push(Phase3RejectionItemDto { code: code.into(), message: msg.into() }); }
    fn require(&mut self, cond: bool, code: &str, msg: impl Into<String>) { if !cond { self.reject(code, msg); } }
    fn check_opt_addr(&mut self, req: Option<&str>, got: Option<&str>, code: &str, msg: &str) {
        self.require(non_empty_trim(req).is_none_or(|r| non_empty_trim(got).is_some_and(|g| g.eq_ignore_ascii_case(r))), code, msg);
    }
    fn check_eip55(&mut self, fields: &[(&str, Option<&str>)]) {
        for &(f, maybe) in fields { if let Some(a) = non_empty_trim(maybe) && !is_valid_eip55_address(a, false) { self.reject("invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for {f} ({a}).")); } }
    }
    fn check_pos(&mut self, raw: &str, msg: &str) -> Option<u128> { parse_decimal_e18(raw).filter(|&v| v > 0).or_else(|| { self.reject("invalid_numeric_field", msg); None }) }
    fn check_nonneg(&mut self, raw: &str, msg: &str) -> Option<u128> { parse_decimal_e18(raw).or_else(|| { self.reject("invalid_numeric_field", msg); None }) }
    fn check_pos_match(&mut self, req_s: &str, q_s: &str, code: &str, mismatch: impl Into<String>, invalid: &str) -> Option<u128> {
        match (parse_decimal_e18(req_s), parse_decimal_e18(q_s)) { (Some(ra), Some(qa)) if ra > 0 && qa > 0 => { self.require(ra == qa, code, mismatch); Some(qa) } _ => { self.reject("invalid_numeric_field", invalid); None } }
    }
    fn check_slippage(&mut self, req_bps: i32, hard_max: i32) -> i32 {
        self.require((0..=hard_max).contains(&req_bps), "slippage_exceeds_ceiling", format!("Requested slippage ({:.2}%) exceeds Cloak's {:.2}% hard ceiling.", f64::from(req_bps) / 100.0, f64::from(hard_max) / 100.0));
        req_bps.clamp(0, hard_max)
    }
    fn check_floor(&mut self, actual: u128, raw: &str, base: u128, keep_bps: i32, code: &str, label: &str) {
        if let Some(floor) = mul_div_u128(base, u128::try_from(keep_bps.max(0)).unwrap_or(0), 10_000) && actual < floor { self.reject(code, format!("Minimum received ({raw}) is below the {label} ({}).", format_e18_compact(floor))); }
    }
    fn check_tor(&mut self, required: bool, tor_active: bool, circuit: Option<&str>, msg: &str) {
        let t = circuit.unwrap_or("").trim();
        self.require(!required || (tor_active && t.len() >= 8 && !t.chars().any(char::is_whitespace)), "missing_isolated_tor_circuit", msg);
    }
    fn check_oracle(&mut self, o: &ChainlinkOracleReferenceDto, now: i64) {
        self.check_eip55(&[("chainlinkOracle.feedAddress", Some(&o.feed_address))]);
        if o.updated_at_unix > now + MAX_ORACLE_FUTURE_SKEW_SECS { self.reject("oracle_future_skew", format!("Chainlink oracle timestamp is {}s in the future and cannot be trusted.", (o.updated_at_unix - now).max(0))); }
        else if o.heartbeat_seconds <= 0 || (now - o.updated_at_unix).max(0) > o.heartbeat_seconds { self.reject("oracle_stale", format!("Chainlink oracle is stale ({}s old; max heartbeat {}s).", (now - o.updated_at_unix).max(0), o.heartbeat_seconds)); }
    }
    #[allow(clippy::too_many_arguments)]
    fn check_expiry_and_hash(&mut self, now: i64, exp: i64, exp_msg: &str, expected: &str, provided: &str, consumed: &HashSet<String>, replay_msg: &str) {
        self.require(now < exp, "quote_expired", exp_msg);
        if provided.trim().to_ascii_lowercase() != expected { self.reject("quote_hash_mismatch", "Quote integrity digest (exactQuoteSha256) does not match the quoted terms."); }
        else if consumed.contains(expected) { self.reject("quote_already_consumed", replay_msg); }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn verify_private_swap_quote(quote: &PrivateSwapQuoteDto, req: &PrivateSwapQuoteRequestDto, profile: CoreSecurityProfile, token_tor: bool, tor_active: bool, consumed: &HashSet<String>, now_unix: i64, policy: SwapVerificationPolicy) -> PrivateSwapVerificationDto {
    let mut v = QuoteVerifier(Vec::new());
    v.require(profile.allows_any_cloud(), "profile_blocked", "Swaps are blocked under 'Local PC only'. Switch Allowed connections in General.");
    v.require(quote.source_chain_id == req.source_chain_id, "source_chain_mismatch", format!("Quote source chain ({}) does not match requested chain ({}).", quote.source_chain_id.display_name(), req.source_chain_id.display_name()));
    v.require(quote.destination_chain_id == req.destination_chain_id, "destination_chain_mismatch", format!("Quote destination chain ({}) does not match requested chain ({}).", quote.destination_chain_id.display_name(), req.destination_chain_id.display_name()));
    v.require(quote.sell_token_symbol.eq_ignore_ascii_case(req.sell_token_symbol.trim()), "sell_token_mismatch", format!("Quote sell token ({}) does not match requested token ({}).", quote.sell_token_symbol, req.sell_token_symbol));
    v.require(quote.buy_token_symbol.eq_ignore_ascii_case(req.buy_token_symbol.trim()), "buy_token_mismatch", format!("Quote buy token ({}) does not match requested token ({}).", quote.buy_token_symbol, req.buy_token_symbol));
    v.check_opt_addr(req.sell_token_address.as_deref(), quote.sell_token_address.as_deref(), "sell_token_address_mismatch", "Quote sell token contract address does not match the requested asset.");
    v.check_opt_addr(req.buy_token_address.as_deref(), quote.buy_token_address.as_deref(), "buy_token_address_mismatch", "Quote buy token contract address does not match the requested asset.");
    v.check_eip55(&[("sellTokenAddress", quote.sell_token_address.as_deref()), ("buyTokenAddress", quote.buy_token_address.as_deref()), ("routerAddress", quote.router_address.as_deref()), ("recipientAddress", quote.recipient_address.as_deref())]);
    v.check_opt_addr(req.recipient_address.as_deref(), quote.recipient_address.as_deref(), "recipient_mismatch", "Quote recipient address does not match the requested recipient.");
    let quote_sell = v.check_pos_match(&req.sell_amount_decimal, &quote.sell_amount_decimal, "sell_amount_mismatch", format!("Quote sell amount ({}) does not match requested amount ({}).", quote.sell_amount_decimal, req.sell_amount_decimal), "Sell amount must be a positive decimal number.");
    let expected_buy = v.check_pos(&quote.expected_buy_amount_decimal, "Expected buy amount must be a positive decimal number.");
    let min_buy = v.check_pos(&quote.min_buy_amount_decimal, "Minimum received amount must be a positive decimal number.");
    let _fee = v.check_nonneg(&quote.fee_decimal, "Fee amount must be a non-negative decimal number.");
    let ceiling = v.check_slippage(req.max_slippage_bps, policy.hard_max_slippage_bps);
    v.require((0..=ceiling).contains(&quote.slippage_bps), "slippage_exceeds_ceiling", format!("Quote slippage ({:.2}%) exceeds allowed ceiling ({:.2}%).", f64::from(quote.slippage_bps) / 100.0, f64::from(ceiling) / 100.0));
    v.require((0..=policy.max_price_impact_bps).contains(&quote.price_impact_bps), "price_impact_exceeds_ceiling", format!("Price impact ({:.2}%) exceeds Cloak's {:.2}% safety ceiling.", f64::from(quote.price_impact_bps) / 100.0, f64::from(policy.max_price_impact_bps) / 100.0));
    if let (Some(exp), Some(min_b)) = (expected_buy, min_buy) { v.check_floor(min_b, &quote.min_buy_amount_decimal, exp, 10_000 - ceiling, "min_buy_below_slippage_floor", "slippage floor"); }
    v.check_oracle(&quote.chainlink_oracle, now_unix);
    let oracle_deviation_bps = v.check_pos(&quote.chainlink_oracle.reference_rate_decimal, "Chainlink reference rate must be a positive decimal number.")
        .and_then(|rate| quote_sell.zip(expected_buy).and_then(|(qs, exp)| shortfall_bps_ceil(mul_div_u128(qs, rate, DECIMAL_UNIT)?, exp)))
        .inspect(|&dev| v.require(dev <= policy.max_oracle_deviation_bps, "oracle_rate_divergence", format!("Quoted output diverges {:.2}% below Chainlink reference rate (max {:.2}%).", f64::from(dev) / 100.0, f64::from(policy.max_oracle_deviation_bps) / 100.0)));
    v.check_tor(profile.enforces_tor_and_cover() || token_tor || policy.require_isolated_tor_circuit, tor_active, quote.isolated_tor_circuit_id.as_deref(), "An isolated Tor circuit is required before executing a private swap.");
    let expected_hash = quote.compute_canonical_sha256();
    v.check_expiry_and_hash(now_unix, quote.expires_at_unix, "This swap quote has expired. Request a fresh quote before confirming.", &expected_hash, &quote.exact_quote_sha256, consumed, "This quote hash was already submitted. Request a fresh quote.");
    let approved = v.0.is_empty();
    PrivateSwapVerificationDto { approved, reasons: v.0, verified_quote_sha256: approved.then_some(expected_hash), oracle_deviation_bps }
}

#[allow(clippy::too_many_arguments)]
pub fn verify_private_ai_fund_quote(quote: &PrivateAiFundQuoteDto, req: &PrivateAiFundQuoteRequestDto, profile: CoreSecurityProfile, token_tor: bool, tor_active: bool, used_ephemerals: &HashSet<String>, known_public_eoas: &HashSet<String>, consumed: &HashSet<String>, now_unix: i64, policy: AiFundVerificationPolicy) -> PrivateAiFundVerificationDto {
    let mut v = QuoteVerifier(Vec::new());
    v.require(req.target.is_allowed(profile), "profile_blocked", "This AI funding rail is blocked by your current Allowed connections profile.");
    v.check_tor(profile.enforces_tor_and_cover() || token_tor || req.require_isolated_tor_circuit || policy.require_isolated_tor_circuit, tor_active, Some(&quote.isolated_tor_circuit_id), "An isolated Tor circuit is required for Private AI funding.");
    let norm_eph = normalize_eip55_address(&quote.fresh_ephemeral_address, false);
    match norm_eph.as_ref() {
        Some(norm) => {
            v.require(!used_ephemerals.contains(norm), "ephemeral_address_reused", format!("Ephemeral deposit address {} was already used. Every Private AI funding event requires a fresh one-time address.", quote.fresh_ephemeral_address));
            v.require(!known_public_eoas.contains(norm), "ephemeral_address_matches_public_eoa", "Refused: ephemeral deposit address matches one of your public wallet addresses.");
        }
        None => v.reject("invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for freshEphemeralAddress ({}).", quote.fresh_ephemeral_address)),
    }
    v.require(quote.target == req.target, "target_mismatch", "Quote AI target does not match the requested AI provider.");
    v.require(quote.source_chain_id == req.source_chain_id, "source_chain_mismatch", "Quote source chain does not match the requested chain.");
    v.require(quote.destination_chain_id == req.target.destination_chain_id(), "destination_chain_mismatch", format!("Quote destination chain ({}) does not match {}'s canonical chain ({}).", quote.destination_chain_id.display_name(), req.target.as_str(), req.target.destination_chain_id().display_name()));
    v.require(quote.source_token_symbol.eq_ignore_ascii_case(req.source_token_symbol.trim()), "source_token_mismatch", "Quote source token does not match the requested source asset.");
    v.require(quote.destination_token_symbol.eq_ignore_ascii_case(req.target.destination_token_symbol()), "destination_token_mismatch", "Quote destination token does not match the selected AI rail.");
    v.check_eip55(&[("sourceTokenAddress", quote.source_token_address.as_deref())]);
    match (non_empty_trim(quote.destination_deposit_address.as_deref()), non_empty_trim(req.destination_deposit_address.as_deref())) {
        (Some(dest), req_dest) => match normalize_eip55_address(dest, false) {
            Some(norm) => {
                v.require(!known_public_eoas.contains(&norm), "destination_deposit_matches_public_eoa", "Refused: destination deposit address matches one of your public wallet addresses.");
                v.check_opt_addr(req_dest, Some(dest), "destination_deposit_mismatch", "Quote destination deposit address does not match the requested provider deposit address.");
            }
            None => v.reject("invalid_eip55_address", format!("Invalid or bad EIP-55 checksum for destinationDepositAddress ({dest}).")),
        },
        (None, Some(req_dest)) => v.reject("destination_deposit_mismatch", format!("Quote omitted requested destinationDepositAddress ({req_dest}).")),
        (None, None) => {}
    }
    let quote_amount = v.check_pos_match(&req.source_amount_decimal, &quote.source_amount_decimal, "source_amount_mismatch", "Quote source amount does not match the requested amount.", "Source amount must be a positive decimal number.");
    let min_received = v.check_pos(&quote.min_received_decimal, "Minimum received amount must be a positive decimal number.");
    let fee = v.check_nonneg(&quote.fee_decimal, "Fee amount must be a non-negative decimal number.");
    let clamped_slip = v.check_slippage(req.max_slippage_bps, policy.hard_max_slippage_bps);
    if let (Some(qa), Some(f)) = (quote_amount, fee) && let Some(fee_bps) = mul_div_u128(f, 10_000, qa) {
        v.require(i32::try_from(fee_bps).unwrap_or(i32::MAX) <= policy.max_fee_ratio_bps, "fee_exceeds_ceiling", format!("Estimated funding fee exceeds Cloak's {:.2}% safety cap.", f64::from(policy.max_fee_ratio_bps) / 100.0));
    }
    v.check_oracle(&quote.chainlink_oracle, now_unix);
    let (oracle_rate, top_rate) = (parse_decimal_e18(&quote.chainlink_oracle.reference_rate_decimal), parse_decimal_e18(&quote.chainlink_reference_rate_decimal));
    if oracle_rate.is_none_or(|r| r == 0) || top_rate != oracle_rate {
        v.reject("oracle_rate_mismatch", "Chainlink reference rate is missing or inconsistent with the oracle attestation.");
    } else if let (Some(qa), Some(f), Some(rate), Some(min_r)) = (quote_amount, fee, oracle_rate, min_received) && qa > f && let Some(fair) = mul_div_u128(qa - f, rate, DECIMAL_UNIT) {
        v.check_floor(min_r, &quote.min_received_decimal, fair, 10_000 - clamped_slip.saturating_add(policy.max_oracle_spread_bps), "min_received_below_oracle_floor", "Chainlink + fee/slippage safety floor");
    }
    let expected_hash = quote.compute_canonical_sha256();
    v.check_expiry_and_hash(now_unix, quote.expires_at_unix, "This Private AI funding quote has expired. Request a fresh quote before confirming.", &expected_hash, &quote.exact_quote_sha256, consumed, "This funding quote was already submitted. Request a fresh quote.");
    let approved = v.0.is_empty();
    PrivateAiFundVerificationDto { approved, reasons: v.0, verified_quote_sha256: approved.then_some(expected_hash), normalized_ephemeral_address: approved.then_some(norm_eph).flatten() }
}

// --- Persisted Single-Use Replay & Ephemeral Address Ledger (Owner-Only Disk) ---
camel_struct!(@default struct PersistedPhase3Ledger { #[serde(default)] consumed_quote_hashes: Vec<String>, #[serde(default)] used_ephemeral_addresses: Vec<String> });
#[derive(Debug, Clone)]
pub enum PendingPhase3Quote { Swap(PrivateSwapQuoteRequestDto, PrivateSwapQuoteDto), AiFund(PrivateAiFundQuoteRequestDto, PrivateAiFundQuoteDto) }
struct LedgerInner { consumed_quote_hashes: HashSet<String>, used_ephemeral_addresses: HashSet<String>, pending: HashMap<String, PendingPhase3Quote>, corruption_error: Option<String> }
pub struct Phase3ExecutionLedger { file_path: PathBuf, inner: Mutex<LedgerInner> }

fn clean_set(items: Vec<String>) -> HashSet<String> { items.into_iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect() }
fn sorted_vec(set: &HashSet<String>) -> Vec<String> { let mut v: Vec<_> = set.iter().cloned().collect(); v.sort(); v }
impl Phase3ExecutionLedger {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("Shielded Wallet").join("phase3-ledger.json");
        let (p, corruption_error) = match fs::read(&file_path) {
            Ok(bytes) => match serde_json::from_slice::<PersistedPhase3Ledger>(&bytes) {
                Ok(parsed) => (parsed, None),
                Err(_) => {
                    let backup = file_path.with_file_name(format!("phase3-ledger.corrupt-{}.json", chrono::Utc::now().timestamp()));
                    let _ = fs::rename(&file_path, &backup);
                    (PersistedPhase3Ledger::default(), Some("Phase 3 replay-protection ledger was corrupt and quarantined. Reset Shielded Wallet to reinitialize it safely.".into()))
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (PersistedPhase3Ledger::default(), None),
            Err(e) => (PersistedPhase3Ledger::default(), Some(format!("Could not read Phase 3 replay-protection ledger: {e}"))),
        };
        Self { file_path, inner: Mutex::new(LedgerInner { consumed_quote_hashes: clean_set(p.consumed_quote_hashes), used_ephemeral_addresses: clean_set(p.used_ephemeral_addresses), pending: HashMap::new(), corruption_error }) }
    }
    pub fn corruption_error(&self) -> Option<String> { self.inner.lock().ok().and_then(|g| g.corruption_error.clone()) }
    pub fn consumed_quote_hashes(&self) -> HashSet<String> { self.inner.lock().map(|g| g.consumed_quote_hashes.clone()).unwrap_or_default() }
    pub fn used_ephemeral_addresses(&self) -> HashSet<String> { self.inner.lock().map(|g| g.used_ephemeral_addresses.clone()).unwrap_or_default() }
    pub fn cache_pending(&self, quote_id: String, entry: PendingPhase3Quote) { if let Ok(mut g) = self.inner.lock() { g.pending.insert(quote_id, entry); } }
    pub fn take_pending(&self, quote_id: &str) -> Option<PendingPhase3Quote> { self.inner.lock().ok().and_then(|mut g| g.pending.remove(quote_id)) }
    pub fn clear_pending(&self) { if let Ok(mut g) = self.inner.lock() { g.pending.clear(); } }
    pub fn try_mark_consumed(&self, quote_id: &str, quote_sha256: &str, ephemeral: Option<&str>) -> Result<(), String> {
        let mut g = self.inner.lock().map_err(|_| "Phase 3 ledger lock failed.".to_string())?;
        if let Some(err) = &g.corruption_error { return Err(err.clone()); }
        g.pending.remove(quote_id);
        g.consumed_quote_hashes.insert(quote_sha256.trim().to_ascii_lowercase());
        if let Some(addr) = ephemeral { g.used_ephemeral_addresses.insert(addr.trim().to_ascii_lowercase()); }
        let doc = PersistedPhase3Ledger { consumed_quote_hashes: sorted_vec(&g.consumed_quote_hashes), used_ephemeral_addresses: sorted_vec(&g.used_ephemeral_addresses) };
        let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
        write_owner_only_atomically(&self.file_path, &bytes).map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub fn mark_consumed(&self, quote_id: &str, quote_sha256: &str, ephemeral: Option<&str>) { let _ = self.try_mark_consumed(quote_id, quote_sha256, ephemeral); }
    pub fn reset(&self) {
        if let Ok(mut g) = self.inner.lock() { g.consumed_quote_hashes.clear(); g.used_ephemeral_addresses.clear(); g.pending.clear(); g.corruption_error = None; }
        let _ = fs::remove_file(&self.file_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ZERO: &str = "0x0000000000000000000000000000000000000000";
    const FEED: &str = "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419";
    const USDC: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
    const WETH: &str = "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2";
    const COW: &str = "0x9008D19f58AAbD9eD0D60971565AA8510560ab41";
    const EPH: &str = "0x742d35Cc6634C0532925a3b844Bc454e4438f44e";
    const EOA: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";

    fn oracle(pair: &str, rate: &str, updated: i64, round: &str) -> ChainlinkOracleReferenceDto {
        ChainlinkOracleReferenceDto { feed_address: FEED.into(), pair_label: pair.into(), reference_rate_decimal: rate.into(), updated_at_unix: updated, heartbeat_seconds: 3600, round_id: Some(round.into()) }
    }

    #[test]
    fn phase3_vectors_swap_and_ai_verifiers_and_ledger() {
        for (inp, exp) in [(&b""[..], "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"), (&b"abc"[..], "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45")] { assert_eq!(hex::encode(keccak256(inp)), exp); }
        let lower_usdc = USDC.to_ascii_lowercase();
        for (addr, zero, ok) in [(FEED, false, true), (USDC, false, true), (EOA, false, true), (lower_usdc.as_str(), false, true), ("0xa0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", false, false), (ZERO, false, false), (ZERO, true, true)] { assert_eq!(is_valid_eip55_address(addr, zero), ok, "addr={addr}"); }

        let (now, empty) = (1_780_000_000, HashSet::new());
        let sreq = PrivateSwapQuoteRequestDto { source_chain_id: ShieldedChainId::Ethereum, destination_chain_id: ShieldedChainId::Base, sell_token_symbol: "USDC".into(), sell_token_address: Some(USDC.into()), buy_token_symbol: "ETH".into(), buy_token_address: Some(WETH.into()), sell_amount_decimal: "2500".into(), max_slippage_bps: 50, preferred_rail: Some(ShieldedBridgeRail::Across), recipient_address: None };
        let mut sgood = PrivateSwapQuoteDto { quote_id: "swap-q-1".into(), rail: ShieldedBridgeRail::Across, source_chain_id: ShieldedChainId::Ethereum, destination_chain_id: ShieldedChainId::Base, sell_token_symbol: "USDC".into(), sell_token_address: Some(USDC.into()), buy_token_symbol: "ETH".into(), buy_token_address: Some(WETH.into()), sell_amount_decimal: "2500".into(), expected_buy_amount_decimal: "0.998".into(), min_buy_amount_decimal: "0.994".into(), fee_decimal: "3.50".into(), slippage_bps: 40, price_impact_bps: 18, chainlink_oracle: oracle("USDC / ETH", "0.0004", now - 120, "18446744073709551617"), isolated_tor_circuit_id: Some("tor-circ-9f8e7d6c".into()), router_address: Some(COW.into()), recipient_address: None, expires_at_unix: now + 120, exact_quote_sha256: String::new() };
        sgood.exact_quote_sha256 = sgood.compute_canonical_sha256();
        let sres = verify_private_swap_quote(&sgood, &sreq, CoreSecurityProfile::PrivateCloud, true, true, &empty, now, SwapVerificationPolicy::default());
        assert!(sres.approved && sres.verified_quote_sha256.as_deref() == Some(sgood.exact_quote_sha256.as_str()), "unexpected: {:?}", sres.reasons);
        assert!(verify_private_swap_quote(&sgood, &sreq, CoreSecurityProfile::PrivateCloud, false, false, &empty, now, SwapVerificationPolicy::default()).reasons.iter().any(|r| r.code == "missing_isolated_tor_circuit"));
        type MutFn = fn(&mut PrivateSwapQuoteDto, i64);
        for &(code, prof, rehash, dt, replay, mutate) in &[
            ("profile_blocked", CoreSecurityProfile::LocalOnly, false, 0, false, (|_, _| {}) as MutFn),
            ("slippage_exceeds_ceiling", CoreSecurityProfile::PrivateCloud, true, 0, false, |q, _| q.slippage_bps = 120),
            ("oracle_stale", CoreSecurityProfile::PrivateCloud, true, 0, false, |q, t| q.chainlink_oracle.updated_at_unix = t - 7200),
            ("oracle_future_skew", CoreSecurityProfile::PrivateCloud, true, 0, false, |q, t| q.chainlink_oracle.updated_at_unix = t + 300),
            ("oracle_rate_divergence", CoreSecurityProfile::PrivateCloud, true, 0, false, |q, _| { q.expected_buy_amount_decimal = "0.90".into(); q.min_buy_amount_decimal = "0.896".into(); }),
            ("missing_isolated_tor_circuit", CoreSecurityProfile::AnonCloud, true, 0, false, |q, _| q.isolated_tor_circuit_id = None),
            ("quote_hash_mismatch", CoreSecurityProfile::PrivateCloud, false, 0, false, |q, _| q.exact_quote_sha256 = "0".repeat(64)),
            ("quote_expired", CoreSecurityProfile::PrivateCloud, false, 121, false, |_, _| {}),
            ("quote_already_consumed", CoreSecurityProfile::PrivateCloud, false, 0, true, |_, _| {}),
        ] {
            let mut q = sgood.clone(); mutate(&mut q, now);
            if rehash { q.exact_quote_sha256 = q.compute_canonical_sha256(); }
            let consumed = if replay { HashSet::from([sgood.exact_quote_sha256.clone()]) } else { HashSet::new() };
            let r = verify_private_swap_quote(&q, &sreq, prof, true, true, &consumed, now + dt, SwapVerificationPolicy::default());
            assert!(!r.approved && r.reasons.iter().any(|x| x.code == code), "expected {code}, got {:?}", r.reasons);
        }

        let areq = PrivateAiFundQuoteRequestDto { target: PrivateAiFundingTarget::VeniceBaseUsdc, source_chain_id: ShieldedChainId::Ethereum, source_token_symbol: "USDC".into(), source_token_address: Some(USDC.into()), source_amount_decimal: "25".into(), max_slippage_bps: 50, require_isolated_tor_circuit: true, destination_deposit_address: None };
        let mut agood = PrivateAiFundQuoteDto { quote_id: "ai-q-1".into(), target: PrivateAiFundingTarget::VeniceBaseUsdc, source_chain_id: ShieldedChainId::Ethereum, destination_chain_id: ShieldedChainId::Base, source_token_symbol: "USDC".into(), source_token_address: Some(USDC.into()), source_amount_decimal: "25".into(), destination_token_symbol: "USDC".into(), fresh_ephemeral_address: EPH.into(), address_index: 7, isolated_tor_circuit_id: "tor-ai-1a2b3c4d".into(), route_summary: "Ethereum Shielded USDC -> Across -> Base Ephemeral USDC".into(), estimated_ai_credits_usd: "24.65".into(), min_received_decimal: "24.50".into(), fee_decimal: "0.35".into(), chainlink_reference_rate_decimal: "1.0".into(), chainlink_oracle: oracle("USDC / USD", "1.0", now - 60, "991"), expires_at_unix: now + 120, exact_quote_sha256: String::new(), privacy_guarantees: vec!["Funded from shielded RAILGUN pool over an isolated Tor circuit.".into()], residual_risks: vec!["Exact deposit timing and amount remain visible on the public Base destination.".into()], destination_deposit_address: None };
        agood.exact_quote_sha256 = agood.compute_canonical_sha256();
        let eoas = HashSet::from([EOA.to_ascii_lowercase()]);
        let check = |q: &PrivateAiFundQuoteDto, r: &PrivateAiFundQuoteRequestDto, p, used: &HashSet<String>| verify_private_ai_fund_quote(q, r, p, true, true, used, &eoas, &empty, now, AiFundVerificationPolicy::default());
        assert!(check(&agood, &areq, CoreSecurityProfile::PrivateCloud, &empty).approved);
        assert!(verify_private_ai_fund_quote(&agood, &areq, CoreSecurityProfile::PrivateCloud, false, false, &empty, &eoas, &empty, now, AiFundVerificationPolicy::default()).reasons.iter().any(|r| r.code == "missing_isolated_tor_circuit"));
        assert!(check(&agood, &areq, CoreSecurityProfile::AnonCloud, &empty).reasons.iter().any(|r| r.code == "profile_blocked"));
        assert!(check(&agood, &areq, CoreSecurityProfile::PrivateCloud, &HashSet::from([EPH.to_ascii_lowercase()])).reasons.iter().any(|r| r.code == "ephemeral_address_reused"));
        let mut eoa_col = agood.clone(); eoa_col.fresh_ephemeral_address = EOA.into(); eoa_col.exact_quote_sha256 = eoa_col.compute_canonical_sha256();
        assert!(check(&eoa_col, &areq, CoreSecurityProfile::PrivateCloud, &empty).reasons.iter().any(|r| r.code == "ephemeral_address_matches_public_eoa"));

        let dir = tempfile::tempdir().unwrap();
        let ledger = Phase3ExecutionLedger::open(dir.path());
        ledger.cache_pending(agood.quote_id.clone(), PendingPhase3Quote::AiFund(areq.clone(), agood.clone()));
        assert!(ledger.take_pending(&agood.quote_id).is_some() && ledger.take_pending(&agood.quote_id).is_none());
        ledger.mark_consumed(&agood.quote_id, &agood.exact_quote_sha256, Some(EPH));
        let reopened = Phase3ExecutionLedger::open(dir.path());
        assert!(reopened.corruption_error().is_none() && reopened.consumed_quote_hashes().contains(&agood.exact_quote_sha256) && reopened.used_ephemeral_addresses().contains(&EPH.to_ascii_lowercase()));
        fs::write(dir.path().join("Shielded Wallet").join("phase3-ledger.json"), b"{corrupt").unwrap();
        let corrupt = Phase3ExecutionLedger::open(dir.path());
        assert!(corrupt.corruption_error().is_some() && corrupt.try_mark_consumed("q", "h", None).is_err());

        let hash_24 = agood.compute_canonical_sha256();
        for (dest, expect_ok, code) in [(COW, true, ""), (EOA, false, "destination_deposit_matches_public_eoa")] {
            let (mut r, mut q) = (areq.clone(), agood.clone());
            r.destination_deposit_address = Some(dest.into()); q.destination_deposit_address = Some(dest.into()); q.exact_quote_sha256 = q.compute_canonical_sha256();
            if expect_ok { assert_ne!(hash_24, q.exact_quote_sha256); assert!(check(&q, &r, CoreSecurityProfile::PrivateCloud, &empty).approved); }
            else { assert!(check(&q, &r, CoreSecurityProfile::PrivateCloud, &empty).reasons.iter().any(|x| x.code == code)); }
        }
    }
}
