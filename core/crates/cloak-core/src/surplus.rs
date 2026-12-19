//! Surplus Intelligence (`https://api.surplusintelligence.ai` / `@AskSurplus`)
//! cross-platform Rust core module for Regents Cloak (Windows, Linux, macOS).
use std::collections::BTreeMap; use base64::Engine as _; use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey}; use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue, json}; use thiserror::Error; use zeroize::Zeroizing;
use crate::credentials::{WalletSigningKey, derive_eip55_address, keccak256, to_eip55_checksum}; use crate::security_profile::SecurityProfile;
use crate::spend_guard::{PaymentNetworkId, SpendPolicy, format_micro_usd}; use crate::vault::is_valid_evm_address;
pub const SURPLUS_API_ORIGIN: &str = "https://api.surplusintelligence.ai"; pub const SURPLUS_API_HOST: &str = "api.surplusintelligence.ai";
pub const BOUNDLESS_X402_API_ORIGIN: &str = "https://api.inference.boundless.network"; pub const BOUNDLESS_X402_API_HOST: &str = "api.inference.boundless.network"; pub const BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD: u64 = 250_000;
pub const BOUNDLESS_X402_CHAT_PATH: &str = "/x402/v1/chat/completions";
const BOUNDLESS_X402_ALLOWED_PATHS: &[&str] = &["/x402/v1/models", BOUNDLESS_X402_CHAT_PATH];
pub const SURPLUS_BASE_NETWORK: &str = "eip155:8453"; pub const SURPLUS_BASE_CHAIN_ID: u64 = 8453; pub const SURPLUS_BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
pub const SURPLUS_USDC_TOKEN_NAME: &str = "USD Coin"; pub const SURPLUS_USDC_TOKEN_VERSION: &str = "2";
pub const SURPLUS_PERMIT2_CONTRACT: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3"; pub const SURPLUS_UPTO_PERMIT2_PROXY: &str = "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002";
pub const SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX: &str = "0x3b6f35e4fce979ef8eac3bcdc8c3fc38fe7911bb0c69c8fe72bf1fd1a17e6f07";
pub const SURPLUS_DEFAULT_MAX_TURN_MICRO_USD: u64 = 250_000; pub const SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD: u64 = 1_000_000_000_000;
pub const SURPLUS_MIN_TIMEOUT_SECONDS: u64 = 30; pub const SURPLUS_MAX_TIMEOUT_SECONDS: u64 = 600; pub const SURPLUS_ROUTE_PROBE_MAX_MICRO_USD: u64 = 50_000;
pub const SURPLUS_ROUTE_PROBE_MAX_TOKENS: u32 = 24; pub const SURPLUS_ALLOWED_REQUEST_HEADERS: &[&str] = &[
    "accept", "authorization", "content-type", "payment-signature", "x-min-discount", "x-si-require", "x-si-route-objective", "x-si-route-tolerance-pct", "x-si-support-hint",];
#[derive(Debug, Error, PartialEq, Eq)] pub enum SurplusError { #[error("Surplus Intelligence requires Private Cloud security profile (current: {0:?})")]
    BlockedBySecurityProfile(SecurityProfile), #[error("Surplus URL rejected by strict allowlist: {0}")] DisallowedUrl(String), #[error("Surplus model identifier invalid: {0}")]
    InvalidModelId(String), #[error("Surplus ZDR routing unavailable; refusing to downgrade to non-ZDR")] ZdrUnavailable,
    #[error("Surplus privacy level '{0}' cannot be enforced; refusing to downgrade")] PrivacyLevelUnavailable(String),
    #[error("Surplus 402 payment challenge could not be parsed: {0}")] InvalidChallenge(String), #[error("Surplus 402 challenge offered no valid Base Mainnet USDC payment option")]
    NoValidBaseUsdcOption, #[error("Surplus 402 amount {requested} exceeds per-turn cap {cap}")] ExceedsTurnCap { requested: String, cap: String },
    #[error("Surplus 402 amount blocked by local SpendPolicy: {0}")] BlockedBySpendPolicy(String),
    #[error("Surplus previous x402 authorization is still pending; refusing to double-sign")] PaymentUncertainPending,
    #[error("Permit2 allowance cannot be changed while a prior x402 payment is uncertain")] Permit2ChangeBlockedWhileUncertain,
    #[error("Permit2 allowance {requested} exceeds bounded max {max}")] Permit2AllowanceOutOfRange { requested: String, max: String },
    #[error("Surplus EIP-712 signing failed: {0}")] SigningFailed(String), }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)] #[serde(rename_all = "snake_case")] pub enum SurplusPrivacyLevel { #[default]
    #[serde(rename = "none", alias = "default")] Default, #[serde(alias = "standard", alias = "protected")] SellerPrivate, #[serde(alias = "private", alias = "zdr")] ZeroRetention,
    Confidential, }
impl SurplusPrivacyLevel {
    pub const fn wire_value(self) -> &'static str {
        match self { Self::Default => "none", Self::SellerPrivate => "seller_private", Self::ZeroRetention => "zero_retention", Self::Confidential => "confidential" } }
    pub const fn rank(self) -> u8 { match self { Self::Default => 0, Self::SellerPrivate => 1, Self::ZeroRetention => 2, Self::Confidential => 3 } }
    pub fn from_wire(raw: &str) -> Option<Self> { match raw.trim().to_ascii_lowercase().as_str() { "none" | "default" => Some(Self::Default),
            "seller_private" | "protected" => Some(Self::SellerPrivate), "zero_retention" | "zdr" => Some(Self::ZeroRetention), "confidential" => Some(Self::Confidential),
            _ => None, } } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)] #[serde(rename_all = "snake_case")] pub enum SurplusRouteObjective { #[default]
    #[serde(alias = "cheapest", alias = "balanced")] Price, #[serde(alias = "fastest")] Latency, Reliability, Cache, }
impl SurplusRouteObjective {
    pub const fn wire_value(self) -> &'static str { match self { Self::Price => "price", Self::Latency => "latency", Self::Reliability => "reliability", Self::Cache => "cache" } }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum SurplusPaymentScheme { Exact, Upto }
impl SurplusPaymentScheme {
    pub const fn wire_value(self) -> &'static str { match self { Self::Exact => "exact", Self::Upto => "upto" } } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusUpstreamProvider { pub id: String, pub name: String,
    pub trusted: bool, pub zdr: bool, pub privacy_level: Option<String>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)] #[serde(rename_all = "camelCase")] pub struct SurplusProviderCatalog { pub zdr_routing_available: bool,
    #[serde(default)] pub min_privacy_available: bool, #[serde(default)] pub providers: Vec<SurplusUpstreamProvider>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusChatPolicy { pub model: String,
    pub privacy_level: SurplusPrivacyLevel, pub require_zdr: bool, pub trusted_only: bool, pub route_objective: SurplusRouteObjective, pub min_discount_pct: Option<u8>,
    pub provider_pin: Option<Vec<String>>, }
impl SurplusChatPolicy {
    pub fn validate(&self, profile: SecurityProfile, catalog: Option<&SurplusProviderCatalog>) -> Result<(), SurplusError> {
        if !profile.allows_token_inference() { return Err(SurplusError::BlockedBySecurityProfile(profile)); }
        let _ = build_surplus_model_id(&self.model, self.require_zdr, self.min_discount_pct)?; if let Some(p) = catalog {
            if self.require_zdr && !p.zdr_routing_available { return Err(SurplusError::ZdrUnavailable); } let supported = match self.privacy_level {
                SurplusPrivacyLevel::Default => true, SurplusPrivacyLevel::ZeroRetention => p.zdr_routing_available || p.min_privacy_available, _ => p.min_privacy_available, };
            if !supported { return Err(SurplusError::PrivacyLevelUnavailable(self.privacy_level.wire_value().into())); } } Ok(()) } }
fn check_min_discount(pct: Option<u8>) -> Result<Option<u8>, SurplusError> { if let Some(p) = pct && !(1..=99).contains(&p) {
        return Err(SurplusError::InvalidModelId(format!("min discount percent {p} out of range 1..=99"))); } Ok(pct) }
pub fn surplus_chat_completions_path(require_zdr: bool, min_discount_pct: Option<u8>) -> Result<String, SurplusError> { let mut prefix = String::new();
    if require_zdr { prefix.push_str("/zdr"); }
    if let Some(pct) = check_min_discount(min_discount_pct)? { prefix.push_str(&format!("/min{pct}")); } Ok(format!("{prefix}/v1/chat/completions")) }
pub fn build_surplus_chat_headers(require_zdr: bool, route_objective: SurplusRouteObjective, min_discount_pct: Option<u8>, api_key: Option<&str>, payment_signature: Option<&str>,
) -> BTreeMap<String, String> { let mut h = BTreeMap::from([("content-type".into(), "application/json".into()), ("accept".into(), "application/json".into()),
        ("x-si-route-objective".into(), route_objective.wire_value().into()),]); if require_zdr { h.insert("x-si-require".into(), "data.zdr".into()); }
    if let Some(pct) = min_discount_pct.filter(|p| (1..=99).contains(p)) { h.insert("x-min-discount".into(), pct.to_string()); }
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) { h.insert("authorization".into(), format!("Bearer {key}")); }
    if let Some(sig) = payment_signature.map(str::trim).filter(|s| !s.is_empty()) { h.insert("payment-signature".into(), sig.into()); } filter_surplus_request_headers(&h) }
pub fn build_surplus_model_id(base_model: &str, _require_zdr: bool, min_discount_pct: Option<u8>) -> Result<String, SurplusError> { let t = base_model.trim();
    if t.is_empty() || t.len() > 200 || t.contains("..") || t.contains(['\\', '?', '#']) || t.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err(SurplusError::InvalidModelId(t.into())); } check_min_discount(min_discount_pct)?; Ok(t.into()) }
pub fn is_allowed_surplus_url(raw_url: &str) -> Result<reqwest::Url, SurplusError> {
    let parsed = parse_strict_https_url(raw_url, SURPLUS_API_HOST)?; check_surplus_path_and_query(parsed) }
fn parse_strict_https_url(raw_url: &str, expected_host: &str) -> Result<reqwest::Url, SurplusError> {
    let reject = |msg: String| Err(SurplusError::DisallowedUrl(msg));
    if raw_url.is_empty() || raw_url.len() > 512 || raw_url.bytes().any(|b| b.is_ascii_control()) || raw_url.contains('\\') {
        return reject("control or backslash characters".into()); } let lowered = raw_url.to_ascii_lowercase();
    if ["%2e", "%2f", "%5c"].iter().any(|p| lowered.contains(p)) { return reject("percent-encoded path traversal".into()); }
    let parsed = reqwest::Url::parse(raw_url).map_err(|e| SurplusError::DisallowedUrl(format!("unparseable URL: {e}")))?;
    if parsed.scheme() != "https" { return reject("scheme must be https".into()); }
    if !parsed.username().is_empty() || parsed.password().is_some() { return reject("userinfo not permitted".into()); }
    if parsed.port().is_some() { return reject("custom port not permitted".into()); }
    if parsed.fragment().is_some() { return reject("URL fragment not permitted".into()); }
    if parsed.host_str() != Some(expected_host) { return reject(format!("host {:?} is not {expected_host}",
        parsed.host_str())); } let path = parsed.path();
    if path.contains("..") || path.contains("//") { return reject("path traversal rejected".into()); } Ok(parsed) }
pub fn is_allowed_boundless_x402_url(raw_url: &str) -> Result<reqwest::Url, SurplusError> {
    let parsed = parse_strict_https_url(raw_url, BOUNDLESS_X402_API_HOST)?;
    if BOUNDLESS_X402_ALLOWED_PATHS.contains(&parsed.path()) && parsed.query().is_none() { Ok(parsed) } else {
        Err(SurplusError::DisallowedUrl(format!("path {} not allowlisted (or query present)", parsed.path()))) } }
pub fn build_boundless_x402_headers(payment_signature: Option<&str>) -> BTreeMap<String, String> {
    let mut h = BTreeMap::from([("content-type".into(), "application/json".into()), ("accept".into(), "application/json".into())]);
    if let Some(sig) = payment_signature.map(str::trim).filter(|s| !s.is_empty()) { h.insert("payment-signature".into(),
        sig.into()); } filter_surplus_request_headers(&h) }
fn check_surplus_path_and_query(parsed: reqwest::Url) -> Result<reqwest::Url, SurplusError> {
    let reject = |msg: String| Err(SurplusError::DisallowedUrl(msg)); let path = parsed.path();
    let is_slug = |r: &str, max: usize, extra: &[u8]| !r.is_empty() && r.len() <= max && !r.contains('/') && r.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b));
    let exact = matches!(path, "/v1/models" | "/v1/prices" | "/v1/chat/completions" | "/v1/buyer/me" | "/v1/buyer/preferences" | "/api/providers" | "/api/markets" | "/zdr/v1/chat/completions");
    let prefixed_chat = path.strip_suffix("/v1/chat/completions").is_some_and(|prefix| { let segs: Vec<_> = prefix.split('/').filter(|s| !s.is_empty()).collect();
        if !(1..=2).contains(&segs.len()) { return false; } let (mut zdr, mut min) = (false, false); for seg in segs { if seg == "zdr" && !zdr { zdr = true; }
            else if let Some(d) = seg.strip_prefix("min") && !min && !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) && d.parse::<u8>().ok().is_some_and(|p| (1..=99).contains(&p)) { min = true; }
            else { return false; } } zdr || min });
    if !exact && !path.strip_prefix("/v1/requests/").is_some_and(|r| is_slug(r, 128, b"-_")) && !path.strip_prefix("/api/markets/").is_some_and(|r| is_slug(r, 160, b"-_.:")) && !prefixed_chat {
        return reject(format!("path {path} not allowlisted")); }
    if let Some(query) = parsed.query() { if path.ends_with("/v1/chat/completions") { return reject("query parameters not permitted on chat completions".into()); }
        for (k, v) in parsed.query_pairs() { match k.as_ref() { "min_privacy" if SurplusPrivacyLevel::from_wire(&v).is_some() => {}
                "zdr" | "trusted" if v == "true" || v == "false" => {} "min_privacy" => return reject(format!("invalid min_privacy value in query: {query}")),
                "zdr" | "trusted" => return reject(format!("invalid boolean query value for {k}")), _ => return reject(format!("query key '{k}' not allowlisted")), } } } Ok(parsed)
}
pub fn filter_surplus_request_headers(headers: &BTreeMap<String, String>) -> BTreeMap<String, String> { headers.iter().filter_map(|(k, v)| {
        let lower = k.trim().to_ascii_lowercase(); (SURPLUS_ALLOWED_REQUEST_HEADERS.contains(&lower.as_str()) && !v.contains(['\r', '\n', '\0'])).then(|| (lower, v.clone()))
    }).collect() }
fn header_ci<'a>(headers: &'a BTreeMap<String, String>, target: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(target)).map(|(_, v)| v.trim()).filter(|v| !v.is_empty()) }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusX402Terms { pub scheme: SurplusPaymentScheme,
    pub network: String, pub asset: String, pub amount_micro_usd: u64, pub pay_to: String, pub max_timeout_seconds: u64, pub token_name: String, pub token_version: String,
    pub facilitator_address: Option<String>, pub accepted_json: JsonValue, pub resource_json: Option<JsonValue>, }
impl SurplusX402Terms {
    pub fn parse_challenge(headers: &BTreeMap<String, String>, body: &[u8], prefer_upto: bool) -> Result<Self, SurplusError> {
        let raw_bytes = match header_ci(headers, "payment-required").or_else(|| header_ci(headers, "x-payment-required")) {
            Some(enc) => decode_base64_flexible(enc).ok_or_else(|| SurplusError::InvalidChallenge("invalid base64 PAYMENT-REQUIRED".into()))?, None => body.to_vec(), };
        let root: JsonValue = serde_json::from_slice(&raw_bytes).map_err(|e| SurplusError::InvalidChallenge(format!("invalid JSON: {e}")))?;
        let accepts = root.get("accepts").and_then(JsonValue::as_array).ok_or_else(|| SurplusError::InvalidChallenge("missing accepts[] array".into()))?;
        let resource_json = root.get("resource").filter(|v| v.is_object()).cloned();
        let schemes: &[SurplusPaymentScheme] = if prefer_upto { &[SurplusPaymentScheme::Upto, SurplusPaymentScheme::Exact] } else { &[SurplusPaymentScheme::Exact] };
        for &desired in schemes { let Some(entry) = accepts.iter().find(|i| { i.get("scheme").and_then(JsonValue::as_str) == Some(desired.wire_value())
                    && i.get("network").and_then(JsonValue::as_str) == Some(SURPLUS_BASE_NETWORK)
                    && i.get("asset").and_then(JsonValue::as_str).is_some_and(|a| a.eq_ignore_ascii_case(SURPLUS_BASE_USDC)) }) else { continue };
            let amount = match entry.get("amount") { Some(JsonValue::String(s)) => s.trim().parse().ok(), Some(JsonValue::Number(n)) => n.as_u64(), _ => None };
            let extra = entry.get("extra").and_then(JsonValue::as_object);
            let facilitator = extra.and_then(|e| e.get("facilitatorAddress")).and_then(JsonValue::as_str).map(str::to_string);
            let (Some(amt), Some(dest), Some(timeout), Some(SURPLUS_USDC_TOKEN_NAME), Some(SURPLUS_USDC_TOKEN_VERSION)) = (amount, entry.get("payTo").and_then(JsonValue::as_str),
                entry.get("maxTimeoutSeconds").and_then(JsonValue::as_u64), extra.and_then(|e| e.get("name")).and_then(JsonValue::as_str),
                extra.and_then(|e| e.get("version")).and_then(JsonValue::as_str),) else {
                if desired == SurplusPaymentScheme::Exact { return Err(SurplusError::NoValidBaseUsdcOption); } continue; };
            if amt == 0 || !(SURPLUS_MIN_TIMEOUT_SECONDS..=SURPLUS_MAX_TIMEOUT_SECONDS).contains(&timeout) || !is_non_zero_evm_address(dest) {
                if desired == SurplusPaymentScheme::Exact { return Err(SurplusError::NoValidBaseUsdcOption); } continue; }
            if desired == SurplusPaymentScheme::Upto && !facilitator.as_deref().is_some_and(is_non_zero_evm_address) { continue; } return Ok(Self {
                scheme: desired, network: SURPLUS_BASE_NETWORK.into(), asset: SURPLUS_BASE_USDC.into(), amount_micro_usd: amt, pay_to: dest.into(), max_timeout_seconds: timeout,
                token_name: SURPLUS_USDC_TOKEN_NAME.into(), token_version: SURPLUS_USDC_TOKEN_VERSION.into(),
                facilitator_address: facilitator, accepted_json: entry.clone(), resource_json, }); } Err(SurplusError::NoValidBaseUsdcOption) }
    pub fn enforce_budget(&self, max_turn_micro_usd: u64, spend_policy: Option<&SpendPolicy>,
        provider: &str) -> Result<(), SurplusError> { if self.amount_micro_usd > max_turn_micro_usd {
            return Err(SurplusError::ExceedsTurnCap { requested: format_micro_usd(self.amount_micro_usd), cap: format_micro_usd(max_turn_micro_usd) }); }
        if let Some(p) = spend_policy && p.enabled {
            if !p.allowed_networks.contains(&PaymentNetworkId::Base) { return Err(SurplusError::BlockedBySpendPolicy("Base network is disabled in SpendPolicy".into())); }
            if self.amount_micro_usd > p.per_call_limit_micro_usd {
                return Err(SurplusError::BlockedBySpendPolicy(format!("amount {} exceeds per-call SpendPolicy cap {}", format_micro_usd(self.amount_micro_usd), format_micro_usd(p.per_call_limit_micro_usd))));
            }
            if !p.allowed_providers.is_empty() && !p.allowed_providers.iter().any(|x| x.eq_ignore_ascii_case(provider)) {
                return Err(SurplusError::BlockedBySpendPolicy(format!("provider '{provider}' is not in SpendPolicy allowlist"))); }
            if !p.allowed_recipients.is_empty() && !p.allowed_recipients.iter().any(|r| r.eq_ignore_ascii_case(&self.pay_to)) {
                return Err(SurplusError::BlockedBySpendPolicy(format!("recipient {} is not in SpendPolicy allowlist", self.pay_to))); } } Ok(()) } }
pub fn validate_permit2_approval_cap(cap_micro_usd: u64, payment_uncertain: bool) -> Result<(), SurplusError> {
    if payment_uncertain { return Err(SurplusError::Permit2ChangeBlockedWhileUncertain); }
    if cap_micro_usd > SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD {
        return Err(SurplusError::Permit2AllowanceOutOfRange { requested: format_micro_usd(cap_micro_usd), max: format_micro_usd(SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD) }); } Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusEip3009Transfer {
    pub from: String, pub to: String, pub value_micro_usd: u64, pub valid_after: u64, pub valid_before: u64, pub nonce_hex: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusPermit2Transfer {
    pub from: String, pub token: String, pub amount_micro_usd: u64, pub spender: String,
    pub nonce_decimal: String, pub deadline: u64, pub to: String, pub facilitator: String, pub valid_after: u64, }
pub fn decimal_uint256_from_bytes(bytes: &[u8]) -> String { let mut digits = vec![0u8]; for &byte in bytes { let mut carry = u32::from(byte);
        for d in &mut digits { let v = u32::from(*d) * 256 + carry; *d = (v % 10) as u8; carry = v / 10; } while carry > 0 { digits.push((carry % 10) as u8); carry /= 10; } }
    digits.into_iter().rev().map(|d| char::from(b'0' + d)).collect() }
pub fn parse_decimal_uint256_be(decimal: &str) -> Result<[u8; 32], SurplusError> { let t = decimal.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) { return Err(SurplusError::SigningFailed(format!("invalid decimal uint256: {decimal}"))); } let mut word = [0u8; 32];
    for ch in t.bytes() { let mut carry = u16::from(ch - b'0');
        for byte in word.iter_mut().rev() { let v = u16::from(*byte) * 10 + carry; *byte = (v & 0xff) as u8; carry = v >> 8; }
        if carry != 0 { return Err(SurplusError::SigningFailed("decimal uint256 overflows 256 bits".into())); } } Ok(word) }
pub fn base_permit2_domain_separator() -> [u8; 32] { keccak_words(&[keccak256(b"EIP712Domain(string name,uint256 chainId,address verifyingContract)"),
        keccak256(b"Permit2"), encode_u64_word(SURPLUS_BASE_CHAIN_ID), encode_address_word(parse_evm_address_bytes(SURPLUS_PERMIT2_CONTRACT).expect("valid Permit2")),]) }
pub fn base_usdc_domain_separator(token_name: &str, token_version: &str) -> [u8; 32] {
    usdc_domain_separator(token_name, token_version, SURPLUS_BASE_CHAIN_ID, SURPLUS_BASE_USDC)
}
fn usdc_domain_separator(token_name: &str, token_version: &str, chain_id: u64, asset: &str) -> [u8; 32] {
    keccak_words(&[
        keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
        keccak256(token_name.as_bytes()), keccak256(token_version.as_bytes()), encode_u64_word(chain_id),
        encode_address_word(parse_evm_address_bytes(asset).expect("pinned USDC contract")),
    ])
}
pub fn eip3009_signing_digest(t: &SurplusEip3009Transfer, token_name: &str, token_version: &str) -> Result<[u8; 32], SurplusError> {
    if token_name != SURPLUS_USDC_TOKEN_NAME || token_version != SURPLUS_USDC_TOKEN_VERSION {
        return Err(SurplusError::SigningFailed("unexpected Base USDC EIP-712 token domain".into())); }
    transfer_digest(t, &base_usdc_domain_separator(token_name, token_version))
}
fn transfer_digest(t: &SurplusEip3009Transfer, domain: &[u8; 32]) -> Result<[u8; 32], SurplusError> {
    let (from, to) = (parse_evm_address_bytes(&t.from)?, parse_evm_address_bytes(&t.to)?);
    if to == [0u8; 20] { return Err(SurplusError::SigningFailed("EIP-3009 recipient cannot be zero address".into())); }
    let nonce = decode_fixed_hex::<32>(&t.nonce_hex, "bytes32 hex nonce")?; if t.value_micro_usd == 0 || t.valid_before <= t.valid_after {
        return Err(SurplusError::SigningFailed("invalid EIP-3009 value or validity window".into())); } let struct_hash = keccak_words(&[
        keccak256(b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)"),
        encode_address_word(from), encode_address_word(to), encode_u64_word(t.value_micro_usd), encode_u64_word(t.valid_after), encode_u64_word(t.valid_before), nonce,]);
    Ok(eip712_digest(domain, &struct_hash))
}
/// Shared Base Mainnet Permit2 `PermitWitnessTransferFrom` EIP-712 digest supporting
/// arbitrary ERC-20 tokens (e.g. 6-decimal USDC or 18-decimal `$OPG`) with full 256-bit amounts.
#[allow(clippy::too_many_arguments)] pub fn permit2_witness_transfer_digest(token_addr: &str, amount_word: [u8; 32], spender_addr: &str, nonce_decimal: &str, deadline: u64,
    to_addr: &str, facilitator_addr: &str, valid_after: u64,) -> Result<[u8; 32], SurplusError> { if amount_word == [0u8; 32] || deadline <= valid_after {
        return Err(SurplusError::SigningFailed("invalid Permit2 amount or deadline".into())); } let (token, spender, to, fac) = (parse_evm_address_bytes(token_addr)?,
        parse_evm_address_bytes(spender_addr)?, parse_evm_address_bytes(to_addr)?, parse_evm_address_bytes(facilitator_addr)?,);
    if to == [0u8; 20] || fac == [0u8; 20] || token == [0u8; 20] || spender == [0u8; 20] {
        return Err(SurplusError::SigningFailed("Permit2 token, spender, recipient, and facilitator must be non-zero".into())); }
    let token_perm = keccak_words(&[keccak256(b"TokenPermissions(address token,uint256 amount)"), encode_address_word(token), amount_word]);
    let witness = keccak_words(&[keccak256(b"Witness(address to,address facilitator,uint256 validAfter)"), encode_address_word(to), encode_address_word(fac), encode_u64_word(valid_after)]);
    let struct_hash = keccak_words(&[
        keccak256(b"PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)Witness(address to,address facilitator,uint256 validAfter)"),
        token_perm, encode_address_word(spender), parse_decimal_uint256_be(nonce_decimal)?, encode_u64_word(deadline), witness,]);
    Ok(eip712_digest(&base_permit2_domain_separator(), &struct_hash)) }
pub fn sign_base_permit2_digest(wallet_key: &WalletSigningKey, expected_from: &str, digest: [u8; 32]) -> Result<String, SurplusError> {
    sign_for_from(wallet_key, expected_from, "Permit2", digest) }
pub fn permit2_signing_digest(t: &SurplusPermit2Transfer) -> Result<[u8; 32], SurplusError> {
    if !t.token.eq_ignore_ascii_case(SURPLUS_BASE_USDC) { return Err(SurplusError::SigningFailed("Permit2 token must be Base Mainnet USDC".into())); }
    if !t.spender.eq_ignore_ascii_case(SURPLUS_UPTO_PERMIT2_PROXY) { return Err(SurplusError::SigningFailed("Permit2 spender must be x402UptoPermit2Proxy".into())); }
    permit2_witness_transfer_digest(&t.token, encode_u64_word(t.amount_micro_usd), &t.spender, &t.nonce_decimal, t.deadline, &t.to, &t.facilitator, t.valid_after) }
fn sign_for_from(wallet_key: &WalletSigningKey, expected_from: &str, label: &str, digest: [u8; 32]) -> Result<String, SurplusError> {
    sign_with_key(&parse_wallet_signing_key(wallet_key)?, expected_from, label, digest)
}
fn sign_with_key(sk: &SigningKey, expected_from: &str, label: &str, digest: [u8; 32]) -> Result<String, SurplusError> {
    if !expected_from.eq_ignore_ascii_case(&derive_eip55_address(sk)) {
        return Err(SurplusError::SigningFailed(format!("{label} transfer.from does not match local signing wallet"))); }
    let bytes = crate::credentials::sign_secp256k1_digest_65(sk, &digest)
        .map_err(|e| SurplusError::SigningFailed(format!("secp256k1 sign failed: {e}")))?;
    Ok(format!("0x{}", hex::encode(bytes))) }
pub(crate) fn sign_boundless_exact(
    key: &[u8; 32], transfer: &SurplusEip3009Transfer, terms: &SurplusX402Terms, chain_id: u64,
) -> Result<String, SurplusError> {
    let domain = usdc_domain_separator(&terms.token_name, &terms.token_version, chain_id, &terms.asset);
    let digest = transfer_digest(transfer, &domain)?;
    let sk = SigningKey::from_slice(key).map_err(|_| SurplusError::SigningFailed("invalid wallet key".into()))?;
    let signature = Zeroizing::new(sign_with_key(&sk, &transfer.from, "EIP-3009", digest)?);
    encode_exact_payment_signature_header(transfer, &signature, terms)
}
pub fn sign_eip3009_exact(wallet_key: &WalletSigningKey, transfer: &SurplusEip3009Transfer, token_name: &str, token_version: &str) -> Result<String, SurplusError> {
    sign_for_from(wallet_key, &transfer.from, "EIP-3009", eip3009_signing_digest(transfer, token_name, token_version)?) }
pub fn sign_permit2_upto(wallet_key: &WalletSigningKey, transfer: &SurplusPermit2Transfer) -> Result<String, SurplusError> {
    sign_for_from(wallet_key, &transfer.from, "Permit2", permit2_signing_digest(transfer)?) }
fn encode_x402_header(payload: JsonValue, terms: &SurplusX402Terms, label: &str) -> Result<String, SurplusError> {
    let mut root = JsonMap::from_iter([("x402Version".into(), json!(2)), ("payload".into(), payload), ("accepted".into(), terms.accepted_json.clone())]);
    if let Some(res) = &terms.resource_json { root.insert("resource".into(), res.clone()); }
    let raw = serde_json::to_vec(&JsonValue::Object(root)).map_err(|e| SurplusError::SigningFailed(format!("encode {label} header: {e}")))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(raw)) }
pub fn encode_exact_payment_signature_header(t: &SurplusEip3009Transfer, signature_hex: &str, terms: &SurplusX402Terms) -> Result<String, SurplusError> { encode_x402_header(json!({
        "signature": signature_hex,
        "authorization": { "from": t.from, "to": t.to, "value": t.value_micro_usd.to_string(), "validAfter": t.valid_after.to_string(), "validBefore": t.valid_before.to_string(), "nonce": t.nonce_hex }
    }), terms, "exact") }
pub fn encode_permit2_payment_signature_header(t: &SurplusPermit2Transfer, signature_hex: &str, terms: &SurplusX402Terms) -> Result<String, SurplusError> {
    encode_x402_header(json!({ "signature": signature_hex, "permit2Authorization": { "from": t.from, "permitted": { "token": t.token, "amount": t.amount_micro_usd.to_string() },
            "spender": t.spender, "nonce": t.nonce_decimal, "deadline": t.deadline.to_string(),
            "witness": { "to": t.to, "facilitator": t.facilitator, "validAfter": t.valid_after.to_string() } } }), terms, "Permit2") }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusPaymentGuard { pub address: Option<String>,
    pub amount_micro_usd: u64, pub before_usdc_micro_usd: Option<u64>, pub expires_at_unix: u64, #[serde(default)] pub checked_unchanged: bool,
    #[serde(default)] pub scheme: Option<String>, #[serde(default)] pub nonce: Option<String>, }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum SurplusPaymentGuardResolution { Settled, ExpiredUnchanged, StillPending }
impl SurplusPaymentGuard { pub const EXPIRY_MARGIN_SECONDS: u64 = 30; pub const DEFAULT_TIMEOUT_SECONDS: u64 = 120;
    pub fn new(address: Option<String>, amount_micro_usd: u64, before_usdc_micro_usd: Option<u64>, submitted_at_unix: u64, timeout_seconds: Option<u64>) -> Self {
        let window = timeout_seconds.unwrap_or(Self::DEFAULT_TIMEOUT_SECONDS).max(60).saturating_add(Self::EXPIRY_MARGIN_SECONDS);
        Self { address, amount_micro_usd, before_usdc_micro_usd, expires_at_unix: submitted_at_unix.saturating_add(window), checked_unchanged: false, scheme: None, nonce: None } }
    pub fn with_signed_auth(mut self, scheme: impl Into<String>, nonce: impl Into<String>) -> Self { self.scheme = Some(scheme.into()); self.nonce = Some(nonce.into()); self }
    pub fn evaluate_with_nonce(
        &self,
        _current_usdc_micro_usd: u64,
        nonce_settled: Option<bool>,
        now_unix: u64,
    ) -> SurplusPaymentGuardResolution {
        // An unrelated transfer can change the wallet balance in either direction.
        match nonce_settled {
            Some(true) => SurplusPaymentGuardResolution::Settled,
            Some(false) if now_unix >= self.expires_at_unix => SurplusPaymentGuardResolution::ExpiredUnchanged,
            _ => SurplusPaymentGuardResolution::StillPending,
        }
    }
    pub fn evaluate(&self, current_usdc_micro_usd: u64, now_unix: u64) -> SurplusPaymentGuardResolution { self.evaluate_with_nonce(current_usdc_micro_usd, None, now_unix) } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusPaymentResponse {
    pub success: bool, pub transaction: Option<String>, pub network: Option<String>, pub payer: Option<String>, pub amount: Option<String>, }
impl SurplusPaymentResponse {
    fn response_bytes(headers: &BTreeMap<String, String>) -> Option<Vec<u8>> {
        let raw = header_ci(headers, "payment-response").or_else(|| header_ci(headers, "x-payment-response"))?;
        decode_base64_flexible(raw)
    }
    /// A Base debit reported by Boundless. An exact debit is the gross hold, before any refund.
    pub fn boundless_debit(
        headers: &BTreeMap<String, String>, payer: &str, scheme: SurplusPaymentScheme, signed_micro_usd: u64,
    ) -> Option<(String, u64)> {
        let receipt: Self = serde_json::from_slice(&Self::response_bytes(headers)?).ok()?;
        let tx = receipt.transaction?;
        let mut hash = [0u8; 32];
        hex::decode_to_slice(tx.strip_prefix("0x")?, &mut hash).ok()?;
        if !receipt.success || hash == [0; 32] || receipt.network.as_deref() != Some(SURPLUS_BASE_NETWORK)
            || receipt.payer.is_some_and(|p| !p.eq_ignore_ascii_case(payer))
        {
            return None;
        }
        let amount = match receipt.amount {
            Some(raw) => raw.parse::<u64>().ok()?,
            None if scheme == SurplusPaymentScheme::Exact => signed_micro_usd,
            None => return None,
        };
        let matches = match scheme {
            SurplusPaymentScheme::Exact => amount == signed_micro_usd,
            SurplusPaymentScheme::Upto => amount <= signed_micro_usd,
        };
        (amount > 0 && matches).then_some((tx, amount))
    }
    pub fn parse_headers(headers: &BTreeMap<String, String>) -> Option<Self> {
        let value = serde_json::from_slice::<JsonValue>(&Self::response_bytes(headers)?).ok()?;
        let obj = value.as_object()?;
        let sf = |k: &str| obj.get(k).and_then(JsonValue::as_str).map(str::to_string);
        Some(Self { success: obj.get("success").and_then(JsonValue::as_bool).unwrap_or(true),
            transaction: sf("transaction").or_else(|| sf("txHash")).or_else(|| sf("tx_hash")), network: sf("network"), payer: sf("payer"),
            amount: match obj.get("amount") { Some(JsonValue::String(s)) => Some(s.clone()), Some(JsonValue::Number(n)) => Some(n.to_string()), _ => None }, }) } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)] #[serde(rename_all = "camelCase")] pub struct SurplusTurnReceipt {
    pub requested_model: Option<String>, pub actual_model: Option<String>, pub provider: Option<String>, pub provider_family: Option<String>,
    pub cost_usd: Option<String>, pub buyer_cost_micro_usd: Option<u64>, pub list_cost_micro_usd: Option<u64>, pub discount_pct: Option<f64>,
    pub savings_usd: Option<String>, pub request_id: Option<String>, pub privacy_level: Option<String>, pub zdr: Option<bool>,
    pub marketplace_attempts: Option<u32>, pub routing_decision_ms: Option<u64>, pub adapted_params: Option<String>,
    pub payment_scheme: Option<SurplusPaymentScheme>, pub settlement_tx: Option<String>, pub settled_micro_usd: Option<u64>, }
impl SurplusTurnReceipt {
    pub fn from_headers(requested_model: Option<&str>, headers: &BTreeMap<String, String>, payment_scheme: Option<SurplusPaymentScheme>) -> Self {
        let get = |k: &str| header_ci(headers, k).map(str::to_string); let payment = SurplusPaymentResponse::parse_headers(headers);
        let settled_micro_usd = payment.as_ref().and_then(|p| p.amount.as_deref()?.parse().ok()); let mut r = Self {
            requested_model: get("x-si-requested-model").or_else(|| requested_model.map(str::to_string)), actual_model: get("x-si-actual-model").or_else(|| get("x-si-model")),
            provider: get("x-si-served-by").or_else(|| get("x-si-provider")), provider_family: get("x-si-provider-family"), cost_usd: get("x-si-cost-usd"),
            buyer_cost_micro_usd: get("x-si-buyer-cost-micro").and_then(|v| v.parse().ok()), list_cost_micro_usd: get("x-si-list-cost-micro").and_then(|v| v.parse().ok()),
            discount_pct: get("x-si-discount-pct").and_then(|v| v.parse().ok()), savings_usd: get("x-si-savings-usd"),
            request_id: get("x-request-id").or_else(|| get("x-si-request-id")), privacy_level: get("x-si-privacy-level"),
            zdr: get("x-si-zdr").map(|v| v.eq_ignore_ascii_case("true") || v == "1"),
            marketplace_attempts: get("x-si-marketplace-attempts").or_else(|| get("x-si-attempts")).and_then(|v| v.parse().ok()),
            routing_decision_ms: get("x-si-routing-decision-ms").and_then(|v| v.parse().ok()), adapted_params: get("x-si-adapted-params"), payment_scheme,
            settlement_tx: payment.and_then(|p| p.transaction), settled_micro_usd, }; r.recompute_derived_pricing(); r }
    pub fn merge_inline_costs(&mut self, actual_model: Option<&str>, buyer_cost_micro: Option<u64>, list_cost_micro: Option<u64>) {
        if self.actual_model.is_none() && let Some(m) = actual_model.map(str::trim).filter(|s| !s.is_empty()) { self.actual_model = Some(m.into()); }
        if buyer_cost_micro.is_some() { self.buyer_cost_micro_usd = buyer_cost_micro; }
        if list_cost_micro.is_some() { self.list_cost_micro_usd = list_cost_micro; } self.recompute_derived_pricing(); }
    fn recompute_derived_pricing(&mut self) { if let Some(buyer) = self.buyer_cost_micro_usd { self.cost_usd.get_or_insert_with(|| format_micro_usd(buyer));
            if let Some(list) = self.list_cost_micro_usd && list > buyer { let saved = list - buyer; self.savings_usd.get_or_insert_with(|| format_micro_usd(saved));
                self.discount_pct.get_or_insert_with(|| ((saved as f64 / list as f64) * 1000.0).round() / 10.0); } } }
    pub fn is_model_mismatch(&self) -> bool { let (Some(req), Some(act)) = (&self.requested_model, &self.actual_model) else { return false };
        let strip = |m: &str| m.split(':').next().unwrap_or(m).trim().to_ascii_lowercase(); strip(req) != strip(act) }
    pub fn mismatch_report_text(&self) -> String { format!(
            "Surplus Model Verification Report (no prompt/reply content)\nrequested_model: {}\nactual_model: {}\nserved_by: {}\nprovider_family: {}\nrequest_id: {}\nprivacy_level: {}\nmismatch_detected: {}",
            self.requested_model.as_deref().unwrap_or("unknown"), self.actual_model.as_deref().unwrap_or("unknown"),
            self.provider.as_deref().unwrap_or("unknown"), self.provider_family.as_deref().unwrap_or("unknown"),
            self.request_id.as_deref().unwrap_or("none"), self.privacy_level.as_deref().unwrap_or("unspecified"), self.is_model_mismatch()) } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusCatalogModel {
    pub id: String, pub display_name: String, pub provider_family: String, pub list_input_usd_per_mtok: Option<f64>, pub list_output_usd_per_mtok: Option<f64>,
    pub surplus_input_usd_per_mtok: Option<f64>, pub surplus_output_usd_per_mtok: Option<f64>,
    pub discount_pct: Option<f64>, pub zdr_supported: bool, pub min_privacy: Option<String>, pub context_length: Option<u64>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)] #[serde(rename_all = "camelCase")] pub struct SurplusPermit2Status {
    pub address: String, pub usdc_balance_micro_usd: u64, pub eth_balance_wei: String, pub allowance_micro_usd: u64, pub has_gas_for_approval: bool, pub upto_ready: bool, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SurplusRouteProbeResult {
    pub ok: bool, pub model: String, pub latency_ms: u64, pub receipt: Option<SurplusTurnReceipt>, pub summary: String, }
fn keccak_words(words: &[[u8; 32]]) -> [u8; 32] { let mut buf = Vec::with_capacity(words.len() * 32); for w in words { buf.extend_from_slice(w); } keccak256(&buf) }
fn eip712_digest(domain_sep: &[u8; 32], struct_hash: &[u8; 32]) -> [u8; 32] { let mut p = [0u8; 66]; (p[0], p[1]) = (0x19, 0x01); p[2..34].copy_from_slice(domain_sep);
    p[34..66].copy_from_slice(struct_hash); keccak256(&p) }
fn encode_u64_word(value: u64) -> [u8; 32] { let mut w = [0u8; 32]; w[24..].copy_from_slice(&value.to_be_bytes()); w }
fn encode_address_word(addr: [u8; 20]) -> [u8; 32] { let mut w = [0u8; 32]; w[12..].copy_from_slice(&addr); w }
fn strip_hex_prefix(s: &str) -> &str { let t = s.trim(); t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t) }
fn decode_fixed_hex<const N: usize>(input: &str, label: &str) -> Result<[u8; N], SurplusError> {
    let raw = Zeroizing::new(hex::decode(strip_hex_prefix(input)).map_err(|e| SurplusError::SigningFailed(format!("invalid {label}: {e}")))?);
    if raw.len() != N { return Err(SurplusError::SigningFailed(format!("{label} must be {N} bytes"))); } let mut out = [0u8; N]; out.copy_from_slice(&raw); Ok(out) }
fn parse_evm_address_bytes(addr: &str) -> Result<[u8; 20], SurplusError> {
    if !is_valid_evm_address(addr) { return Err(SurplusError::SigningFailed(format!("invalid EVM address: {addr}"))); } decode_fixed_hex::<20>(addr, "EVM address hex") }
fn is_non_zero_evm_address(addr: &str) -> bool { parse_evm_address_bytes(addr).is_ok_and(|b| b != [0u8; 20]) }
fn parse_wallet_signing_key(wallet_key: &WalletSigningKey) -> Result<SigningKey, SurplusError> {
    let key_bytes = Zeroizing::new(decode_fixed_hex::<32>(wallet_key, "wallet private key")?);
    SigningKey::from_bytes((&*key_bytes).into()).map_err(|e| SurplusError::SigningFailed(format!("invalid secp256k1 key: {e}"))) }
pub fn recover_eth_signer(digest: &[u8; 32], signature_hex: &str) -> Result<String, SurplusError> { let bytes = decode_fixed_hex::<65>(signature_hex, "Ethereum signature")?;
    let sig = Signature::from_slice(&bytes[..64]).map_err(|e| SurplusError::SigningFailed(format!("invalid signature bytes: {e}")))?;
    let recid_byte = match bytes[64] { 0 | 1 => bytes[64], 27 | 28 => bytes[64] - 27, v => return Err(SurplusError::SigningFailed(format!("invalid Ethereum recovery id v={v}"))) };
    let recid = RecoveryId::from_byte(recid_byte).ok_or_else(|| SurplusError::SigningFailed("invalid recovery id".into()))?;
    let vk = VerifyingKey::recover_from_prehash(digest, &sig, recid).map_err(|e| SurplusError::SigningFailed(format!("ecrecover failed: {e}")))?;
    Ok(to_eip55_checksum(&keccak256(&vk.to_encoded_point(false).as_bytes()[1..])[12..])) }
fn decode_base64_flexible(value: &str) -> Option<Vec<u8>> { let t = value.trim(); if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(t) { return Some(raw); }
    let norm = t.replace('-', "+").replace('_', "/"); base64::engine::general_purpose::STANDARD.decode(format!("{norm}{}", "=".repeat((4 - norm.len() % 4) % 4))).ok() }
#[cfg(test)]
mod tests { use super::*; const TEST_ADDR: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
    fn sample_wallet() -> (WalletSigningKey, String) { let key = Zeroizing::new("0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80".into());
        let addr = derive_eip55_address(&parse_wallet_signing_key(&key).unwrap()); (key, addr) }
    fn sample_dual_402_challenge() -> Vec<u8> { serde_json::to_vec(&json!({ "x402Version": 2,
            "resource": { "url": "https://api.surplusintelligence.ai/v1/chat/completions", "mimeType": "application/json" }, "accepts": [
                { "scheme": "upto", "network": "eip155:8453", "asset": SURPLUS_BASE_USDC, "amount": "120000", "payTo": "0x70997970C51812dc3A010C7d01b50e0d17dc79C8", "maxTimeoutSeconds": 300, "extra": { "name": "USD Coin", "version": "2", "facilitatorAddress": "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC" } },
                { "scheme": "exact", "network": "eip155:8453", "asset": SURPLUS_BASE_USDC, "amount": "120000", "payTo": "0x70997970C51812dc3A010C7d01b50e0d17dc79C8", "maxTimeoutSeconds": 180, "extra": { "name": "USD Coin", "version": "2" } }
            ] })).unwrap() }
    #[test]
    fn base_permit2_domain_separator_matches_live_base_mainnet() {
        assert_eq!(format!("0x{}", hex::encode(base_permit2_domain_separator())), SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX); }
    #[test]
    fn decimal_uint256_matches_big_endian_vectors_and_roundtrips() {
        assert_eq!((decimal_uint256_from_bytes(&[0]).as_str(), decimal_uint256_from_bytes(&[1, 0]).as_str()), ("0", "256")); let max_bytes = [0xffu8; 32];
        let max_dec = decimal_uint256_from_bytes(&max_bytes); assert_eq!(max_dec, "115792089237316195423570985008687907853269984665640564039457584007913129639935");
        assert_eq!(parse_decimal_uint256_be(&max_dec).unwrap(), max_bytes);
        assert!(parse_decimal_uint256_be("115792089237316195423570985008687907853269984665640564039457584007913129639936").is_err()); }
    #[test]
    fn url_and_header_allowlists_fail_closed_against_smuggling() { for ok_url in [
            "https://api.surplusintelligence.ai/v1/models", "https://api.surplusintelligence.ai/v1/chat/completions",
            "https://api.surplusintelligence.ai/api/providers?zdr=true&min_privacy=zero_retention",
            "https://api.surplusintelligence.ai/v1/requests/req_123", "https://api.surplusintelligence.ai/zdr/v1/chat/completions",
            "https://api.surplusintelligence.ai/zdr/min25/v1/chat/completions", "https://api.surplusintelligence.ai/v1/buyer/me", "https://api.surplusintelligence.ai/v1/prices",
        ] { assert!(is_allowed_surplus_url(ok_url).is_ok(), "should allow {ok_url}"); } for bad_url in [
            "http://api.surplusintelligence.ai/v1/models", "https://evil.example/v1/models",
            "https://api.surplusintelligence.ai:8443/v1/models", "https://user@api.surplusintelligence.ai/v1/models",
            "https://api.surplusintelligence.ai/v1/../admin", "https://api.surplusintelligence.ai/v1/%2e%2e/admin",
            "https://api.surplusintelligence.ai/v1/chat/completions?prompt=secret",] { assert!(is_allowed_surplus_url(bad_url).is_err(), "should reject {bad_url}"); }
        let headers = BTreeMap::from([("Authorization".into(), "Bearer inf_test".into()), ("X-SI-Require".into(), "data.zdr".into()),
            ("Cookie".into(), "session=leak".into()), ("X-Forwarded-For".into(), "1.2.3.4".into()), ("X-SI-Route-Objective".into(), "price\r\nEvil: 1".into()),]);
        let filtered = filter_surplus_request_headers(&headers);
        assert_eq!((filtered.len(), filtered.get("authorization").map(String::as_str), filtered.get("x-si-require").map(String::as_str)), (2, Some("Bearer inf_test"), Some("data.zdr")));
    }
    #[test]
    fn policy_enforces_private_cloud_and_no_zdr_silent_downgrade() { let policy = SurplusChatPolicy {
            model: "anthropic/claude-sonnet-4".into(), privacy_level: SurplusPrivacyLevel::ZeroRetention,
            require_zdr: true, trusted_only: true, route_objective: SurplusRouteObjective::Price, min_discount_pct: Some(25), provider_pin: None, };
        let (zdr_off, zdr_on) = (SurplusProviderCatalog::default(), SurplusProviderCatalog { zdr_routing_available: true, min_privacy_available: true, providers: vec![] });
        assert_eq!(policy.validate(SecurityProfile::LocalOnly, Some(&zdr_on)), Err(SurplusError::BlockedBySecurityProfile(SecurityProfile::LocalOnly)));
        assert_eq!(policy.validate(SecurityProfile::AnonCloud, Some(&zdr_on)), Err(SurplusError::BlockedBySecurityProfile(SecurityProfile::AnonCloud)));
        assert_eq!(policy.validate(SecurityProfile::PrivateCloud, Some(&zdr_off)), Err(SurplusError::ZdrUnavailable));
        assert!(policy.validate(SecurityProfile::PrivateCloud, Some(&zdr_on)).is_ok());
        assert_eq!(surplus_chat_completions_path(true, Some(30)).unwrap(), "/zdr/min30/v1/chat/completions");
        assert_eq!(surplus_chat_completions_path(true, None).unwrap(), "/zdr/v1/chat/completions");
        assert_eq!(surplus_chat_completions_path(false, None).unwrap(), "/v1/chat/completions");
        assert_eq!(build_surplus_model_id("openai/gpt-5", true, Some(30)).unwrap(), "openai/gpt-5"); }
    #[test]
    fn parses_402_challenge_selects_upto_or_exact_and_enforces_caps() { let body = sample_dual_402_challenge();
        let headers = BTreeMap::from([("PAYMENT-REQUIRED".into(), base64::engine::general_purpose::STANDARD.encode(&body))]);
        let upto = SurplusX402Terms::parse_challenge(&headers, &[], true).unwrap();
        assert_eq!((upto.scheme, upto.amount_micro_usd, upto.facilitator_address.as_deref()), (SurplusPaymentScheme::Upto, 120_000, Some("0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC")));
        let exact = SurplusX402Terms::parse_challenge(&headers, &[], false).unwrap(); assert_eq!((exact.scheme, exact.max_timeout_seconds), (SurplusPaymentScheme::Exact, 180));
        assert!(upto.enforce_budget(SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, None, "surplus").is_ok());
        assert!(matches!(upto.enforce_budget(50_000, None, "surplus"), Err(SurplusError::ExceedsTurnCap { .. }))); let mut spend = SpendPolicy::enabled_defaults();
        spend.per_call_limit_micro_usd = 100_000;
        assert!(matches!(upto.enforce_budget(SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, Some(&spend), "surplus"), Err(SurplusError::BlockedBySpendPolicy(_))));
        let bad = serde_json::to_vec(&json!({"accepts":[{"scheme":"exact","network":"eip155:1","asset":SURPLUS_BASE_USDC,"amount":"1000","payTo":"0x70997970C51812dc3A010C7d01b50e0d17dc79C8","maxTimeoutSeconds":120,"extra":{"name":"USD Coin","version":"2"}}]})).unwrap();
        assert_eq!(SurplusX402Terms::parse_challenge(&BTreeMap::new(), &bad, true), Err(SurplusError::NoValidBaseUsdcOption)); }
    #[test]
    fn signs_and_recovers_both_eip3009_exact_and_permit2_upto_headers() { let (wallet, wallet_addr) = sample_wallet(); assert_eq!(wallet_addr, TEST_ADDR);
        let body = sample_dual_402_challenge(); let exact_terms = SurplusX402Terms::parse_challenge(&BTreeMap::new(), &body, false).unwrap();
        let exact_tx = SurplusEip3009Transfer { from: wallet_addr.clone(), to: exact_terms.pay_to.clone(), value_micro_usd: exact_terms.amount_micro_usd,
            valid_after: 1_760_000_000, valid_before: 1_760_000_180, nonce_hex: "0x1111111111111111111111111111111111111111111111111111111111111111".into(), };
        let exact_sig = sign_eip3009_exact(&wallet, &exact_tx, &exact_terms.token_name, &exact_terms.token_version).unwrap();
        assert_eq!(recover_eth_signer(&eip3009_signing_digest(&exact_tx, &exact_terms.token_name, &exact_terms.token_version).unwrap(), &exact_sig).unwrap(), wallet_addr);
        let ed: JsonValue = serde_json::from_slice(&decode_base64_flexible(&encode_exact_payment_signature_header(&exact_tx, &exact_sig, &exact_terms).unwrap()).unwrap()).unwrap();
        assert_eq!((&ed["x402Version"], &ed["payload"]["signature"], &ed["payload"]["authorization"]["value"]), (&json!(2), &json!(exact_sig), &json!("120000")));
        let upto_terms = SurplusX402Terms::parse_challenge(&BTreeMap::new(), &body, true).unwrap(); let nonce_dec = decimal_uint256_from_bytes(&[0x42u8; 32]);
        let p2_tx = SurplusPermit2Transfer { from: wallet_addr.clone(), token: SURPLUS_BASE_USDC.into(), amount_micro_usd: upto_terms.amount_micro_usd,
            spender: SURPLUS_UPTO_PERMIT2_PROXY.into(), nonce_decimal: nonce_dec.clone(), deadline: 1_760_000_300,
            to: upto_terms.pay_to.clone(), facilitator: upto_terms.facilitator_address.clone().unwrap(), valid_after: 0, };
        let p2_sig = sign_permit2_upto(&wallet, &p2_tx).unwrap(); assert_eq!(recover_eth_signer(&permit2_signing_digest(&p2_tx).unwrap(), &p2_sig).unwrap(), wallet_addr);
        let p2d: JsonValue = serde_json::from_slice(&decode_base64_flexible(&encode_permit2_payment_signature_header(&p2_tx, &p2_sig, &upto_terms).unwrap()).unwrap()).unwrap();
        assert_eq!((&p2d["x402Version"], &p2d["payload"]["signature"], &p2d["payload"]["permit2Authorization"]["spender"], &p2d["payload"]["permit2Authorization"]["nonce"], &p2d["payload"]["permit2Authorization"]["witness"]["validAfter"]),
            (&json!(2), &json!(p2_sig), &json!(SURPLUS_UPTO_PERMIT2_PROXY), &json!(nonce_dec), &json!("0"))); }
    #[test]
    fn payment_guard_and_permit2_revoke_invariants_hold() { let guard = SurplusPaymentGuard::new(Some(TEST_ADDR.into()), 100_000, Some(500_000), 1_000, Some(120));
        assert_eq!((guard.expires_at_unix, guard.evaluate(500_000, 1_050), guard.evaluate(400_000, 1_050), guard.evaluate(500_000, 1_150)),
            (1_150, SurplusPaymentGuardResolution::StillPending, SurplusPaymentGuardResolution::StillPending,
                SurplusPaymentGuardResolution::StillPending));
        let upto = guard.clone().with_signed_auth("upto", "1234567890");
        assert_eq!((upto.evaluate_with_nonce(500_000, Some(true), 1_050), upto.evaluate_with_nonce(480_000, Some(false), 1_050), upto.evaluate_with_nonce(480_000, None, 1_050)),
            (SurplusPaymentGuardResolution::Settled, SurplusPaymentGuardResolution::StillPending,
                SurplusPaymentGuardResolution::StillPending));
        // P0: exact scheme MUST honor nonce_settled == Some(false) (do not misclassify unrelated balance drop as Settled).
        let exact = guard.with_signed_auth("exact", "0xdeadbeef");
        assert_eq!(exact.evaluate_with_nonce(350_000, Some(false), 1_050), SurplusPaymentGuardResolution::StillPending);
        assert_eq!(exact.evaluate_with_nonce(350_000, Some(false), 1_150), SurplusPaymentGuardResolution::ExpiredUnchanged);
        // P0: missing before_usdc AND missing nonce_settled MUST remain StillPending even past expiry (fail closed).
        let blind = SurplusPaymentGuard::new(Some(TEST_ADDR.into()), 100_000, None, 1_000, Some(120));
        assert_eq!(blind.evaluate_with_nonce(500_000, None, 9_999), SurplusPaymentGuardResolution::StillPending);
        assert_eq!(blind.evaluate_with_nonce(500_000, Some(false), 1_150), SurplusPaymentGuardResolution::ExpiredUnchanged);
        let legacy: SurplusPaymentGuard = serde_json::from_value(json!({"address":TEST_ADDR,"amountMicroUsd":100000,"beforeUsdcMicroUsd":500000,"expiresAtUnix":1150,"checkedUnchanged":false})).unwrap();
        assert!(legacy.scheme.is_none() && legacy.nonce.is_none()); assert_eq!(validate_permit2_approval_cap(0, true), Err(SurplusError::Permit2ChangeBlockedWhileUncertain));
        assert!(validate_permit2_approval_cap(0, false).is_ok() && validate_permit2_approval_cap(25_000_000, false).is_ok());
        assert!(matches!(validate_permit2_approval_cap(SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD + 1, false), Err(SurplusError::Permit2AllowanceOutOfRange { .. }))); }
    #[test]
    fn parses_turn_receipt_payment_response_and_secret_free_mismatch_report() {
        let pr = base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&json!({"success":true,"transaction":"0xabc123","network":"eip155:8453","payer":TEST_ADDR,"amount":"42500"})).unwrap());
        let headers = BTreeMap::from([("PAYMENT-RESPONSE".into(), pr), ("X-SI-Provider".into(), "seller-alpha".into()),
            ("X-SI-Actual-Model".into(), "openai/gpt-4o-mini".into()), ("X-SI-Cost-USD".into(), "0.0425".into()),
            ("X-SI-Discount-Pct".into(), "34.5".into()), ("X-SI-Request-Id".into(), "req_9988".into()), ("X-SI-ZDR".into(), "true".into()),]);
        let r = SurplusTurnReceipt::from_headers(Some("anthropic/claude-sonnet-4:zdr"), &headers, Some(SurplusPaymentScheme::Upto)); assert!(r.is_model_mismatch());
        assert_eq!((r.settled_micro_usd, r.settlement_tx.as_deref(), r.zdr), (Some(42_500), Some("0xabc123"), Some(true))); let report = r.mismatch_report_text();
        for needle in ["anthropic/claude-sonnet-4:zdr", "openai/gpt-4o-mini", "req_9988", "mismatch_detected: true"] { assert!(report.contains(needle)); } }
    #[test]
    fn boundless_x402_url_allowlist_accepts_only_its_origin_and_paths() {
        for ok in ["https://api.inference.boundless.network/x402/v1/models", "https://api.inference.boundless.network/x402/v1/chat/completions"] {
            assert!(is_allowed_boundless_x402_url(ok).is_ok(), "should accept {ok}"); }
        for bad in ["https://api.inference.boundless.network/x402/v1/responses", "https://api.surplusintelligence.ai/x402/v1/models", "https://api.inference.boundless.network/v1/chat/completions", "https://api.inference.boundless.network/x402/v1/keys",
            "http://api.inference.boundless.network/x402/v1/models", "https://api.inference.boundless.network:8443/x402/v1/models", "https://evil.example/x402/v1/models",
            "https://user@api.inference.boundless.network/x402/v1/models", "https://api.inference.boundless.network/x402/v1/../admin",
            "https://api.inference.boundless.network/x402/v1/chat/completions?prompt=secret", "https://api.inference.boundless.network.evil.example/x402/v1/models"] {
            assert!(is_allowed_boundless_x402_url(bad).is_err(), "should reject {bad}"); }
        // Surplus allowlist is unchanged and still refuses the Boundless origin.
        assert!(is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/models").is_ok());
        assert!(is_allowed_surplus_url("https://api.inference.boundless.network/x402/v1/models").is_err());
    }
    #[test]
    fn boundless_x402_headers_carry_no_surplus_features() {
        let h = build_boundless_x402_headers(Some(" sig ")); assert_eq!(h.get("payment-signature").map(String::as_str), Some("sig"));
        assert!(h.keys().all(|k| matches!(k.as_str(), "content-type" | "accept" | "payment-signature")));
        assert!(!build_boundless_x402_headers(None).contains_key("payment-signature")); }
    #[test]
    fn boundless_x402_challenge_prefers_upto_then_exact_and_streaming_is_exact_only() {
        let payto_upto = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8"; let payto_exact = "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC";
        let both = serde_json::to_vec(&json!({ "x402Version": 2, "accepts": [
            { "scheme": "upto", "network": "eip155:8453", "asset": SURPLUS_BASE_USDC, "amount": "250000", "payTo": payto_upto, "maxTimeoutSeconds": 180, "extra": { "name": "USD Coin", "version": "2", "facilitatorAddress": payto_exact } },
            { "scheme": "exact", "network": "eip155:8453", "asset": SURPLUS_BASE_USDC, "amount": "250000", "payTo": payto_exact, "maxTimeoutSeconds": 120, "extra": { "name": "USD Coin", "version": "2" } }] })).unwrap();
        let h = BTreeMap::new();
        let up = SurplusX402Terms::parse_challenge(&h, &both, true).unwrap(); assert_eq!((up.scheme, up.pay_to.as_str(), up.max_timeout_seconds), (SurplusPaymentScheme::Upto, payto_upto, 180));
        let ex = SurplusX402Terms::parse_challenge(&h, &both, false).unwrap(); assert_eq!((ex.scheme, ex.pay_to.as_str(), ex.max_timeout_seconds), (SurplusPaymentScheme::Exact, payto_exact, 120));
        let stream_only = serde_json::to_vec(&json!({ "x402Version": 2, "accepts": [
            { "scheme": "exact", "network": "eip155:8453", "asset": SURPLUS_BASE_USDC, "amount": "250000", "payTo": payto_exact, "maxTimeoutSeconds": 120, "extra": { "name": "USD Coin", "version": "2", "paymentFlow": "upfront" } }] })).unwrap();
        assert_eq!(SurplusX402Terms::parse_challenge(&h, &stream_only, true).unwrap().scheme, SurplusPaymentScheme::Exact);
        // Per-turn cap is $0.25 by default: a quote above it is refused before signing.
        assert!(up.enforce_budget(BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD, None, "boundless_x402").is_ok());
        let mut over = up.clone(); over.amount_micro_usd = 250_001; assert!(over.enforce_budget(BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD, None, "boundless_x402").is_err());
        // Provider allowlist is per provider id: a surplus-only list must not authorize Boundless (and vice versa).
        let mut pol = SpendPolicy::enabled_defaults(); pol.allowed_providers = ["surplus".to_string()].into();
        let cap = BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD;
        assert!(matches!(up.enforce_budget(cap, Some(&pol), "boundless_x402"), Err(SurplusError::BlockedBySpendPolicy(_))));
        assert!(up.enforce_budget(cap, Some(&pol), "surplus").is_ok());
        pol.allowed_providers = ["boundless_x402".to_string()].into(); assert!(up.enforce_budget(cap, Some(&pol), "boundless_x402").is_ok()); }
}
