//! Surplus Intelligence (`https://api.surplusintelligence.ai` / `@AskSurplus`)
//! cross-platform Rust core module for Regents Cloak (Windows, Linux, macOS).
//!
//! Provides byte-for-byte parity with macOS Surplus Phases 1–3 (`Surplus.swift`,
//! `SurplusWallet.swift`, `guest/sender/src/lib.rs`, and `formal/models/SurplusPaymentAndPrivacy.tla`):
//! - Fail-closed URL & request header allowlisting (blocks path traversal, host smuggling, and raw header leakage)
//! - Fail-closed privacy & security-profile gating (`NoSurplusOutsidePrivateCloud`, `NoZdrSilentDowngrade`)
//! - Strict x402 v2 Base Mainnet USDC challenge parsing (gasless EIP-3009 `exact` + Permit2 `upto`)
//! - Native secp256k1 EIP-712 signing for both `TransferWithAuthorization` (EIP-3009) and
//!   Uniswap Permit2 `PermitWitnessTransferFrom` (verified against Base Mainnet `DOMAIN_SEPARATOR`)
//! - Persisted `SurplusPaymentGuard` anti-double-spend lock (`NoDoubleSignWhileUncertain`, `Permit2UptoRequiresAllowance`)
//! - `PAYMENT-RESPONSE` and `X-SI-*` receipt decoding + secret-free mismatch report formatting.

use std::collections::BTreeMap;

use base64::Engine as _;
use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use thiserror::Error;
use tiny_keccak::{Hasher, Keccak};

use zeroize::Zeroizing;

use crate::credentials::{WalletSigningKey, derive_eip55_address, to_eip55_checksum};
use crate::security_profile::SecurityProfile;
use crate::spend_guard::{PaymentNetworkId, SpendPolicy, format_micro_usd};
use crate::vault::is_valid_evm_address;

/// Canonical Surplus Intelligence API origin.
pub const SURPLUS_API_ORIGIN: &str = "https://api.surplusintelligence.ai";
pub const SURPLUS_API_HOST: &str = "api.surplusintelligence.ai";

/// x402 v2 CAIP-2 Base Mainnet identifier.
pub const SURPLUS_BASE_NETWORK: &str = "eip155:8453";
pub const SURPLUS_BASE_CHAIN_ID: u64 = 8453;

/// Base Mainnet native USDC contract address (EIP-55).
pub const SURPLUS_BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
pub const SURPLUS_USDC_TOKEN_NAME: &str = "USD Coin";
pub const SURPLUS_USDC_TOKEN_VERSION: &str = "2";

/// Canonical Uniswap Permit2 contract address on Base Mainnet.
pub const SURPLUS_PERMIT2_CONTRACT: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
/// Canonical Coinbase `@x402/evm` `x402UptoPermit2Proxy` spender on Base Mainnet.
pub const SURPLUS_UPTO_PERMIT2_PROXY: &str = "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002";

/// Live-verified Base Mainnet `Permit2.DOMAIN_SEPARATOR()` (chainId 8453, no `version` field).
pub const SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX: &str =
    "0x3b6f35e4fce979ef8eac3bcdc8c3fc38fe7911bb0c69c8fe72bf1fd1a17e6f07";

/// Default per-turn x402 Base USDC cap ($0.25).
pub const SURPLUS_DEFAULT_MAX_TURN_MICRO_USD: u64 = 250_000;
/// Maximum explicit Permit2 allowance cap ($1,000,000) — never infinite `MAX_UINT256`.
pub const SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD: u64 = 1_000_000_000_000;
/// Strict x402 challenge timeout bounds (seconds).
pub const SURPLUS_MIN_TIMEOUT_SECONDS: u64 = 30;
pub const SURPLUS_MAX_TIMEOUT_SECONDS: u64 = 600;

/// Strict allowlist of outbound HTTP request headers permitted toward Surplus Intelligence.
/// Matches `guest/sender/src/lib.rs::SURPLUS_HEADERS` byte-for-byte.
pub const SURPLUS_ALLOWED_REQUEST_HEADERS: &[&str] = &[
    "accept",
    "authorization",
    "content-type",
    "payment-signature",
    "x-min-discount",
    "x-si-require",
    "x-si-route-objective",
    "x-si-route-tolerance-pct",
    "x-si-support-hint",
];

/// Hard cap for a one-shot Surplus route verification probe ($0.05 = 50,000 micro-USD).
pub const SURPLUS_ROUTE_PROBE_MAX_MICRO_USD: u64 = 50_000;
/// Maximum output tokens requested by a Surplus route verification probe.
pub const SURPLUS_ROUTE_PROBE_MAX_TOKENS: u32 = 24;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SurplusError {
    #[error("Surplus Intelligence requires Private Cloud security profile (current: {0:?})")]
    BlockedBySecurityProfile(SecurityProfile),
    #[error("Surplus URL rejected by strict allowlist: {0}")]
    DisallowedUrl(String),
    #[error("Surplus model identifier invalid: {0}")]
    InvalidModelId(String),
    #[error("Surplus ZDR routing unavailable; refusing to downgrade to non-ZDR")]
    ZdrUnavailable,
    #[error("Surplus privacy level '{0}' cannot be enforced; refusing to downgrade")]
    PrivacyLevelUnavailable(String),
    #[error("Surplus 402 payment challenge could not be parsed: {0}")]
    InvalidChallenge(String),
    #[error("Surplus 402 challenge offered no valid Base Mainnet USDC payment option")]
    NoValidBaseUsdcOption,
    #[error("Surplus 402 amount {requested} exceeds per-turn cap {cap}")]
    ExceedsTurnCap { requested: String, cap: String },
    #[error("Surplus 402 amount blocked by local SpendPolicy: {0}")]
    BlockedBySpendPolicy(String),
    #[error("Surplus previous x402 authorization is still pending; refusing to double-sign")]
    PaymentUncertainPending,
    #[error("Permit2 allowance cannot be changed while a prior x402 payment is uncertain")]
    Permit2ChangeBlockedWhileUncertain,
    #[error("Permit2 allowance {requested} exceeds bounded max {max}")]
    Permit2AllowanceOutOfRange { requested: String, max: String },
    #[error("Surplus EIP-712 signing failed: {0}")]
    SigningFailed(String),
}

/// Upstream privacy level advertised by Surplus Intelligence (`min_privacy`).
/// Reflects Surplus's provider-policy review, not client-verifiable hardware attestation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurplusPrivacyLevel {
    #[default]
    #[serde(rename = "none", alias = "default")]
    Default,
    #[serde(alias = "standard", alias = "protected")]
    SellerPrivate,
    #[serde(alias = "private", alias = "zdr")]
    ZeroRetention,
    Confidential,
}

impl SurplusPrivacyLevel {
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Default => "none",
            Self::SellerPrivate => "seller_private",
            Self::ZeroRetention => "zero_retention",
            Self::Confidential => "confidential",
        }
    }

    pub const fn rank(self) -> u8 {
        match self {
            Self::Default => 0,
            Self::SellerPrivate => 1,
            Self::ZeroRetention => 2,
            Self::Confidential => 3,
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "default" => Some(Self::Default),
            "seller_private" | "protected" => Some(Self::SellerPrivate),
            "zero_retention" | "zdr" => Some(Self::ZeroRetention),
            "confidential" => Some(Self::Confidential),
            _ => None,
        }
    }
}

/// Routing optimization objective sent via `X-SI-Route-Objective`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurplusRouteObjective {
    #[default]
    #[serde(alias = "cheapest", alias = "balanced")]
    Price,
    #[serde(alias = "fastest")]
    Latency,
    Reliability,
    Cache,
}

impl SurplusRouteObjective {
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Price => "price",
            Self::Latency => "latency",
            Self::Reliability => "reliability",
            Self::Cache => "cache",
        }
    }
}

/// Payment scheme selected for an x402 Base USDC turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurplusPaymentScheme {
    Exact,
    Upto,
}

impl SurplusPaymentScheme {
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Upto => "upto",
        }
    }
}

/// Upstream provider entry from `GET /api/providers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusUpstreamProvider {
    pub id: String,
    pub name: String,
    pub trusted: bool,
    pub zdr: bool,
    pub privacy_level: Option<String>,
}

/// Live capability & policy snapshot from `GET /api/providers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SurplusProviderCatalog {
    pub zdr_routing_available: bool,
    #[serde(default)]
    pub min_privacy_available: bool,
    #[serde(default)]
    pub providers: Vec<SurplusUpstreamProvider>,
}

/// Pinned per-conversation Surplus routing & privacy policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusChatPolicy {
    pub model: String,
    pub privacy_level: SurplusPrivacyLevel,
    pub require_zdr: bool,
    pub trusted_only: bool,
    pub route_objective: SurplusRouteObjective,
    pub min_discount_pct: Option<u8>,
    pub provider_pin: Option<Vec<String>>,
}

impl SurplusChatPolicy {
    /// Enforces `NoSurplusOutsidePrivateCloud` and `NoZdrSilentDowngrade` fail-closed
    /// before any bytes leave the device.
    pub fn validate(
        &self,
        profile: SecurityProfile,
        catalog: Option<&SurplusProviderCatalog>,
    ) -> Result<(), SurplusError> {
        if !profile.allows_token_inference() {
            return Err(SurplusError::BlockedBySecurityProfile(profile));
        }
        let _ = build_surplus_model_id(&self.model, self.require_zdr, self.min_discount_pct)?;
        if let Some(providers) = catalog {
            if self.require_zdr && !providers.zdr_routing_available {
                return Err(SurplusError::ZdrUnavailable);
            }
            if self.privacy_level != SurplusPrivacyLevel::Default {
                if self.privacy_level == SurplusPrivacyLevel::ZeroRetention
                    && !providers.zdr_routing_available
                    && !providers.min_privacy_available
                {
                    return Err(SurplusError::PrivacyLevelUnavailable(
                        self.privacy_level.wire_value().to_string(),
                    ));
                }
                if self.privacy_level != SurplusPrivacyLevel::ZeroRetention
                    && !providers.min_privacy_available
                {
                    return Err(SurplusError::PrivacyLevelUnavailable(
                        self.privacy_level.wire_value().to_string(),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Builds the exact Surplus Intelligence chat completions path for ZDR and minimum discount.
/// Mirrors live `api.surplusintelligence.ai` & `guest/sender/src/lib.rs::is_allowed_surplus_path`:
/// - `/v1/chat/completions`
/// - `/zdr/v1/chat/completions`
/// - `/min{1..99}/v1/chat/completions`
/// - `/zdr/min{1..99}/v1/chat/completions`
pub fn surplus_chat_completions_path(
    require_zdr: bool,
    min_discount_pct: Option<u8>,
) -> Result<String, SurplusError> {
    let mut prefix = String::new();
    if require_zdr {
        prefix.push_str("/zdr");
    }
    if let Some(pct) = min_discount_pct {
        if !(1..=99).contains(&pct) {
            return Err(SurplusError::InvalidModelId(format!(
                "min discount percent {pct} out of range 1..=99"
            )));
        }
        prefix.push_str(&format!("/min{pct}"));
    }
    Ok(format!("{prefix}/v1/chat/completions"))
}

/// Builds allowlisted Surplus chat headers from policy (`x-si-require: data.zdr`,
/// `x-si-route-objective`, `x-min-discount`, optional `authorization` and `payment-signature`).
pub fn build_surplus_chat_headers(
    require_zdr: bool,
    route_objective: SurplusRouteObjective,
    min_discount_pct: Option<u8>,
    api_key: Option<&str>,
    payment_signature: Option<&str>,
) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    headers.insert("content-type".to_string(), "application/json".to_string());
    headers.insert("accept".to_string(), "application/json".to_string());
    headers.insert(
        "x-si-route-objective".to_string(),
        route_objective.wire_value().to_string(),
    );
    if require_zdr {
        headers.insert("x-si-require".to_string(), "data.zdr".to_string());
    }
    if let Some(pct) = min_discount_pct
        && (1..=99).contains(&pct)
    {
        headers.insert("x-min-discount".to_string(), pct.to_string());
    }
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        headers.insert("authorization".to_string(), format!("Bearer {key}"));
    }
    if let Some(sig) = payment_signature.map(str::trim).filter(|s| !s.is_empty()) {
        headers.insert("payment-signature".to_string(), sig.to_string());
    }
    filter_surplus_request_headers(&headers)
}

/// Validates a Surplus base model identifier (rejecting traversal/control/whitespace).
/// Note: ZDR and `min{N}` routing use URL prefixes (`/zdr/v1/chat/completions`,
/// `/min{N}/v1/chat/completions`) and `x-si-require: data.zdr` rather than model suffixes.
pub fn build_surplus_model_id(
    base_model: &str,
    _require_zdr: bool,
    min_discount_pct: Option<u8>,
) -> Result<String, SurplusError> {
    let trimmed = base_model.trim();
    if trimmed.is_empty()
        || trimmed.len() > 200
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(SurplusError::InvalidModelId(trimmed.to_string()));
    }
    if let Some(pct) = min_discount_pct
        && !(1..=99).contains(&pct)
    {
        return Err(SurplusError::InvalidModelId(format!(
            "min discount percent {pct} out of range 1..=99"
        )));
    }
    Ok(trimmed.to_string())
}

/// Strictly validates an outbound Surplus Intelligence URL against the allowlisted
/// origin, path, and query schema. Matches `guest/sender/src/lib.rs::is_allowed_surplus_path`.
pub fn is_allowed_surplus_url(raw_url: &str) -> Result<reqwest::Url, SurplusError> {
    if raw_url.is_empty()
        || raw_url.len() > 512
        || raw_url.bytes().any(|b| b.is_ascii_control())
        || raw_url.contains('\\')
    {
        return Err(SurplusError::DisallowedUrl(
            "control or backslash characters".into(),
        ));
    }
    let lowered = raw_url.to_ascii_lowercase();
    if lowered.contains("%2e") || lowered.contains("%2f") || lowered.contains("%5c") {
        return Err(SurplusError::DisallowedUrl(
            "percent-encoded path traversal".into(),
        ));
    }

    let parsed = reqwest::Url::parse(raw_url)
        .map_err(|e| SurplusError::DisallowedUrl(format!("unparseable URL: {e}")))?;

    if parsed.scheme() != "https" {
        return Err(SurplusError::DisallowedUrl("scheme must be https".into()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SurplusError::DisallowedUrl("userinfo not permitted".into()));
    }
    if parsed.port().is_some() {
        return Err(SurplusError::DisallowedUrl(
            "custom port not permitted".into(),
        ));
    }
    if parsed.fragment().is_some() {
        return Err(SurplusError::DisallowedUrl(
            "URL fragment not permitted".into(),
        ));
    }
    if parsed.host_str() != Some(SURPLUS_API_HOST) {
        return Err(SurplusError::DisallowedUrl(format!(
            "host {:?} is not {SURPLUS_API_HOST}",
            parsed.host_str()
        )));
    }

    let path = parsed.path();
    if path.contains("..") || path.contains("//") {
        return Err(SurplusError::DisallowedUrl(
            "path traversal rejected".into(),
        ));
    }

    let allowed_exact = matches!(
        path,
        "/v1/models"
            | "/v1/prices"
            | "/v1/chat/completions"
            | "/v1/buyer/me"
            | "/v1/buyer/preferences"
            | "/api/providers"
            | "/api/markets"
            | "/zdr/v1/chat/completions"
    );
    let allowed_request_item = path.strip_prefix("/v1/requests/").is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 128
            && !rest.contains('/')
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    let allowed_market_item = path.strip_prefix("/api/markets/").is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 160
            && !rest.contains('/')
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    });
    let allowed_prefixed_chat = path
        .strip_suffix("/v1/chat/completions")
        .is_some_and(|prefix| {
            let segments: Vec<&str> = prefix.split('/').filter(|s| !s.is_empty()).collect();
            if segments.is_empty() || segments.len() > 2 {
                return false;
            }
            let mut saw_zdr = false;
            let mut saw_min = false;
            for seg in segments {
                if seg == "zdr" {
                    if saw_zdr {
                        return false;
                    }
                    saw_zdr = true;
                } else if let Some(digits) = seg.strip_prefix("min") {
                    if saw_min
                        || digits.is_empty()
                        || !digits.bytes().all(|b| b.is_ascii_digit())
                        || !digits
                            .parse::<u8>()
                            .ok()
                            .is_some_and(|pct| (1..=99).contains(&pct))
                    {
                        return false;
                    }
                    saw_min = true;
                } else {
                    return false;
                }
            }
            saw_zdr || saw_min
        });

    if !allowed_exact && !allowed_request_item && !allowed_market_item && !allowed_prefixed_chat {
        return Err(SurplusError::DisallowedUrl(format!(
            "path {path} not allowlisted"
        )));
    }

    if let Some(query) = parsed.query() {
        if path.ends_with("/v1/chat/completions") {
            return Err(SurplusError::DisallowedUrl(
                "query parameters not permitted on chat completions".into(),
            ));
        }
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "min_privacy" => {
                    if SurplusPrivacyLevel::from_wire(v.as_ref()).is_none() {
                        return Err(SurplusError::DisallowedUrl(format!(
                            "invalid min_privacy value in query: {query}"
                        )));
                    }
                }
                "zdr" | "trusted" => {
                    if v != "true" && v != "false" {
                        return Err(SurplusError::DisallowedUrl(format!(
                            "invalid boolean query value for {k}"
                        )));
                    }
                }
                _ => {
                    return Err(SurplusError::DisallowedUrl(format!(
                        "query key '{k}' not allowlisted"
                    )));
                }
            }
        }
    }

    Ok(parsed)
}

/// Filters outbound request headers to the exact 9-header Surplus allowlist,
/// rejecting CRLF injection values and normalizing names to lowercase.
pub fn filter_surplus_request_headers(
    headers: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, value) in headers {
        let lower = name.trim().to_ascii_lowercase();
        if !SURPLUS_ALLOWED_REQUEST_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if value.contains('\r') || value.contains('\n') || value.contains('\0') {
            continue;
        }
        out.insert(lower, value.clone());
    }
    out
}

/// Validated x402 v2 payment terms parsed from a Surplus HTTP 402 challenge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusX402Terms {
    pub scheme: SurplusPaymentScheme,
    pub network: String,
    pub asset: String,
    /// Maximum USDC amount requested in atomic 6-decimal micro-units.
    pub amount_micro_usd: u64,
    /// Dynamic operator settlement address read from the 402 challenge (never hardcoded).
    pub pay_to: String,
    /// Authorization validity window in seconds (30..=600).
    pub max_timeout_seconds: u64,
    pub token_name: String,
    pub token_version: String,
    pub facilitator_address: Option<String>,
    /// Canonical JSON object of the selected `accepts[]` entry echoed in `PAYMENT-SIGNATURE`.
    pub accepted_json: JsonValue,
    /// Optional `resource` JSON object echoed in `PAYMENT-SIGNATURE`.
    pub resource_json: Option<JsonValue>,
}

impl SurplusX402Terms {
    /// Parses and strictly validates an x402 v2 `402 Payment Required` challenge from
    /// Surplus Intelligence. When `prefer_upto` is true and a valid Base USDC Permit2
    /// `upto` option with a valid `facilitatorAddress` is advertised, selects `upto`;
    /// otherwise selects gasless EIP-3009 `exact`.
    pub fn parse_challenge(
        headers: &BTreeMap<String, String>,
        body: &[u8],
        prefer_upto: bool,
    ) -> Result<Self, SurplusError> {
        let lower_headers: BTreeMap<String, &str> = headers
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.as_str()))
            .collect();

        let raw_bytes: Vec<u8> = if let Some(encoded) = lower_headers
            .get("payment-required")
            .or_else(|| lower_headers.get("x-payment-required"))
        {
            decode_base64_flexible(encoded).ok_or_else(|| {
                SurplusError::InvalidChallenge("invalid base64 PAYMENT-REQUIRED".into())
            })?
        } else {
            body.to_vec()
        };

        let root: JsonValue = serde_json::from_slice(&raw_bytes)
            .map_err(|e| SurplusError::InvalidChallenge(format!("invalid JSON: {e}")))?;

        let accepts = root
            .get("accepts")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| SurplusError::InvalidChallenge("missing accepts[] array".into()))?;

        let resource_json = root.get("resource").filter(|v| v.is_object()).cloned();

        let candidate_schemes: &[SurplusPaymentScheme] = if prefer_upto {
            &[SurplusPaymentScheme::Upto, SurplusPaymentScheme::Exact]
        } else {
            &[SurplusPaymentScheme::Exact]
        };

        for &desired in candidate_schemes {
            let Some(entry_val) = accepts.iter().find(|item| {
                item.get("scheme").and_then(JsonValue::as_str) == Some(desired.wire_value())
                    && item.get("network").and_then(JsonValue::as_str) == Some(SURPLUS_BASE_NETWORK)
                    && item
                        .get("asset")
                        .and_then(JsonValue::as_str)
                        .is_some_and(|a| a.eq_ignore_ascii_case(SURPLUS_BASE_USDC))
            }) else {
                continue;
            };

            let amount_micro_usd = match entry_val.get("amount") {
                Some(JsonValue::String(s)) => s.trim().parse::<u64>().ok(),
                Some(JsonValue::Number(n)) => n.as_u64(),
                _ => None,
            };
            let pay_to = entry_val.get("payTo").and_then(JsonValue::as_str);
            let max_timeout = entry_val
                .get("maxTimeoutSeconds")
                .and_then(JsonValue::as_u64);
            let extra = entry_val.get("extra").and_then(JsonValue::as_object);
            let token_name = extra
                .and_then(|e| e.get("name"))
                .and_then(JsonValue::as_str);
            let token_version = extra
                .and_then(|e| e.get("version"))
                .and_then(JsonValue::as_str);
            let facilitator = extra
                .and_then(|e| e.get("facilitatorAddress"))
                .and_then(JsonValue::as_str)
                .map(str::to_string);

            let valid_basics = matches!(
                (amount_micro_usd, pay_to, max_timeout, token_name, token_version),
                (
                    Some(amt),
                    Some(dest),
                    Some(timeout),
                    Some(SURPLUS_USDC_TOKEN_NAME),
                    Some(SURPLUS_USDC_TOKEN_VERSION)
                ) if amt > 0
                    && (SURPLUS_MIN_TIMEOUT_SECONDS..=SURPLUS_MAX_TIMEOUT_SECONDS).contains(&timeout)
                    && is_non_zero_evm_address(dest)
            );

            if !valid_basics {
                if desired == SurplusPaymentScheme::Exact {
                    return Err(SurplusError::NoValidBaseUsdcOption);
                }
                continue;
            }

            if desired == SurplusPaymentScheme::Upto {
                let valid_fac = facilitator.as_deref().is_some_and(is_non_zero_evm_address);
                if !valid_fac {
                    continue;
                }
            }

            return Ok(Self {
                scheme: desired,
                network: SURPLUS_BASE_NETWORK.to_string(),
                asset: SURPLUS_BASE_USDC.to_string(),
                amount_micro_usd: amount_micro_usd.unwrap(),
                pay_to: pay_to.unwrap().to_string(),
                max_timeout_seconds: max_timeout.unwrap(),
                token_name: SURPLUS_USDC_TOKEN_NAME.to_string(),
                token_version: SURPLUS_USDC_TOKEN_VERSION.to_string(),
                facilitator_address: facilitator,
                accepted_json: entry_val.clone(),
                resource_json,
            });
        }

        Err(SurplusError::NoValidBaseUsdcOption)
    }

    /// Enforces both the Surplus per-turn cap and Cloak's local `SpendPolicy`
    /// (`NeverExceedsTurnSpendCap`) prior to signing any x402 authorization.
    pub fn enforce_budget(
        &self,
        max_turn_micro_usd: u64,
        spend_policy: Option<&SpendPolicy>,
    ) -> Result<(), SurplusError> {
        if self.amount_micro_usd > max_turn_micro_usd {
            return Err(SurplusError::ExceedsTurnCap {
                requested: format_micro_usd(self.amount_micro_usd),
                cap: format_micro_usd(max_turn_micro_usd),
            });
        }
        if let Some(policy) = spend_policy
            && policy.enabled
        {
            if !policy.allowed_networks.contains(&PaymentNetworkId::Base) {
                return Err(SurplusError::BlockedBySpendPolicy(
                    "Base network is disabled in SpendPolicy".into(),
                ));
            }
            if self.amount_micro_usd > policy.per_call_limit_micro_usd {
                return Err(SurplusError::BlockedBySpendPolicy(format!(
                    "amount {} exceeds per-call SpendPolicy cap {}",
                    format_micro_usd(self.amount_micro_usd),
                    format_micro_usd(policy.per_call_limit_micro_usd)
                )));
            }
            if !policy.allowed_providers.is_empty()
                && !policy
                    .allowed_providers
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case("surplus"))
            {
                return Err(SurplusError::BlockedBySpendPolicy(
                    "provider 'surplus' is not in SpendPolicy allowlist".into(),
                ));
            }
            if !policy.allowed_recipients.is_empty()
                && !policy
                    .allowed_recipients
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(&self.pay_to))
            {
                return Err(SurplusError::BlockedBySpendPolicy(format!(
                    "recipient {} is not in SpendPolicy allowlist",
                    self.pay_to
                )));
            }
        }
        Ok(())
    }
}

/// Validates a bounded Permit2 approval request (`0` = revoke, or `1..=$1,000,000`),
/// refusing changes while a prior x402 payment is uncertain (`Permit2UptoRequiresAllowance`).
pub fn validate_permit2_approval_cap(
    cap_micro_usd: u64,
    payment_uncertain: bool,
) -> Result<(), SurplusError> {
    if payment_uncertain {
        return Err(SurplusError::Permit2ChangeBlockedWhileUncertain);
    }
    if cap_micro_usd > SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD {
        return Err(SurplusError::Permit2AllowanceOutOfRange {
            requested: format_micro_usd(cap_micro_usd),
            max: format_micro_usd(SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD),
        });
    }
    Ok(())
}

/// EIP-3009 `TransferWithAuthorization` parameters for gasless x402 `exact` settlement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusEip3009Transfer {
    pub from: String,
    pub to: String,
    pub value_micro_usd: u64,
    pub valid_after: u64,
    pub valid_before: u64,
    /// 32-byte nonce formatted as `0x` + 64 lowercase hex characters.
    pub nonce_hex: String,
}

/// Uniswap Permit2 `PermitWitnessTransferFrom` parameters for x402 `upto` exact-usage billing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusPermit2Transfer {
    pub from: String,
    pub token: String,
    pub amount_micro_usd: u64,
    pub spender: String,
    /// Canonical base-10 uint256 decimal string matching `@x402/evm`'s `createPermit2Nonce()`.
    pub nonce_decimal: String,
    pub deadline: u64,
    pub to: String,
    pub facilitator: String,
    pub valid_after: u64,
}

/// Converts big-endian bytes (e.g. 32 random bytes) into a canonical base-10 uint256
/// decimal string matching Swift `SurplusWallet.decimalUint256` and `@x402/evm`.
pub fn decimal_uint256_from_bytes(bytes: &[u8]) -> String {
    let mut digits: Vec<u8> = vec![0];
    for &byte in bytes {
        let mut carry: u32 = u32::from(byte);
        for d in &mut digits {
            let value = u32::from(*d) * 256 + carry;
            *d = (value % 10) as u8;
            carry = value / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    digits
        .into_iter()
        .rev()
        .map(|d| char::from(b'0' + d))
        .collect()
}

/// Parses a base-10 unsigned decimal uint256 string (0..=2^256-1) into a big-endian 32-byte word.
pub fn parse_decimal_uint256_be(decimal: &str) -> Result<[u8; 32], SurplusError> {
    let trimmed = decimal.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SurplusError::SigningFailed(format!(
            "invalid decimal uint256: {decimal}"
        )));
    }
    let mut word = [0u8; 32];
    for ch in trimmed.bytes() {
        let digit = u16::from(ch - b'0');
        let mut carry = digit;
        for byte in word.iter_mut().rev() {
            let val = u16::from(*byte) * 10 + carry;
            *byte = (val & 0xff) as u8;
            carry = val >> 8;
        }
        if carry != 0 {
            return Err(SurplusError::SigningFailed(
                "decimal uint256 overflows 256 bits".into(),
            ));
        }
    }
    Ok(word)
}

/// Computes the Base Mainnet Uniswap Permit2 EIP-712 `DOMAIN_SEPARATOR` (intentionally omits `version`).
pub fn base_permit2_domain_separator() -> [u8; 32] {
    let type_hash =
        keccak256(b"EIP712Domain(string name,uint256 chainId,address verifyingContract)");
    let name_hash = keccak256(b"Permit2");
    let chain_word = encode_u64_word(SURPLUS_BASE_CHAIN_ID);
    let verifying_word = encode_address_word(
        parse_evm_address_bytes(SURPLUS_PERMIT2_CONTRACT).expect("valid constant Permit2 address"),
    );

    let mut buf = Vec::with_capacity(128);
    buf.extend_from_slice(&type_hash);
    buf.extend_from_slice(&name_hash);
    buf.extend_from_slice(&chain_word);
    buf.extend_from_slice(&verifying_word);
    keccak256(&buf)
}

/// Computes the Base Mainnet USDC EIP-712 `DOMAIN_SEPARATOR` (`name: "USD Coin", version: "2", chainId: 8453`).
pub fn base_usdc_domain_separator(token_name: &str, token_version: &str) -> [u8; 32] {
    let type_hash = keccak256(
        b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)",
    );
    let name_hash = keccak256(token_name.as_bytes());
    let version_hash = keccak256(token_version.as_bytes());
    let chain_word = encode_u64_word(SURPLUS_BASE_CHAIN_ID);
    let verifying_word = encode_address_word(
        parse_evm_address_bytes(SURPLUS_BASE_USDC).expect("valid constant Base USDC address"),
    );

    let mut buf = Vec::with_capacity(160);
    buf.extend_from_slice(&type_hash);
    buf.extend_from_slice(&name_hash);
    buf.extend_from_slice(&version_hash);
    buf.extend_from_slice(&chain_word);
    buf.extend_from_slice(&verifying_word);
    keccak256(&buf)
}

/// Computes the exact EIP-712 signing digest (`\x19\x01 || domainSeparator || structHash`)
/// for EIP-3009 `TransferWithAuthorization` on Base Mainnet USDC.
pub fn eip3009_signing_digest(
    transfer: &SurplusEip3009Transfer,
    token_name: &str,
    token_version: &str,
) -> Result<[u8; 32], SurplusError> {
    if token_name != SURPLUS_USDC_TOKEN_NAME || token_version != SURPLUS_USDC_TOKEN_VERSION {
        return Err(SurplusError::SigningFailed(
            "unexpected Base USDC EIP-712 token domain".into(),
        ));
    }
    let from = parse_evm_address_bytes(&transfer.from)?;
    let to = parse_evm_address_bytes(&transfer.to)?;
    if to == [0u8; 20] {
        return Err(SurplusError::SigningFailed(
            "EIP-3009 recipient cannot be zero address".into(),
        ));
    }
    let nonce = parse_bytes32_hex(&transfer.nonce_hex)?;
    if transfer.value_micro_usd == 0 || transfer.valid_before <= transfer.valid_after {
        return Err(SurplusError::SigningFailed(
            "invalid EIP-3009 value or validity window".into(),
        ));
    }

    let type_hash = keccak256(
        b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)",
    );
    let mut struct_buf = Vec::with_capacity(7 * 32);
    struct_buf.extend_from_slice(&type_hash);
    struct_buf.extend_from_slice(&encode_address_word(from));
    struct_buf.extend_from_slice(&encode_address_word(to));
    struct_buf.extend_from_slice(&encode_u64_word(transfer.value_micro_usd));
    struct_buf.extend_from_slice(&encode_u64_word(transfer.valid_after));
    struct_buf.extend_from_slice(&encode_u64_word(transfer.valid_before));
    struct_buf.extend_from_slice(&nonce);
    let struct_hash = keccak256(&struct_buf);

    let domain_sep = base_usdc_domain_separator(token_name, token_version);
    Ok(eip712_digest(&domain_sep, &struct_hash))
}

/// Computes the exact EIP-712 signing digest (`\x19\x01 || domainSeparator || structHash`)
/// for Uniswap Permit2 `PermitWitnessTransferFrom` targeting `x402UptoPermit2Proxy`.
pub fn permit2_signing_digest(transfer: &SurplusPermit2Transfer) -> Result<[u8; 32], SurplusError> {
    if !transfer.token.eq_ignore_ascii_case(SURPLUS_BASE_USDC) {
        return Err(SurplusError::SigningFailed(
            "Permit2 token must be Base Mainnet USDC".into(),
        ));
    }
    if !transfer
        .spender
        .eq_ignore_ascii_case(SURPLUS_UPTO_PERMIT2_PROXY)
    {
        return Err(SurplusError::SigningFailed(
            "Permit2 spender must be x402UptoPermit2Proxy".into(),
        ));
    }
    if transfer.amount_micro_usd == 0 || transfer.deadline <= transfer.valid_after {
        return Err(SurplusError::SigningFailed(
            "invalid Permit2 amount or deadline".into(),
        ));
    }

    let token = parse_evm_address_bytes(&transfer.token)?;
    let spender = parse_evm_address_bytes(&transfer.spender)?;
    let to = parse_evm_address_bytes(&transfer.to)?;
    let facilitator = parse_evm_address_bytes(&transfer.facilitator)?;
    if to == [0u8; 20] || facilitator == [0u8; 20] {
        return Err(SurplusError::SigningFailed(
            "Permit2 witness recipient and facilitator must be non-zero".into(),
        ));
    }
    let nonce_word = parse_decimal_uint256_be(&transfer.nonce_decimal)?;

    let token_perm_typehash = keccak256(b"TokenPermissions(address token,uint256 amount)");
    let mut tp_buf = Vec::with_capacity(96);
    tp_buf.extend_from_slice(&token_perm_typehash);
    tp_buf.extend_from_slice(&encode_address_word(token));
    tp_buf.extend_from_slice(&encode_u64_word(transfer.amount_micro_usd));
    let token_perm_hash = keccak256(&tp_buf);

    let witness_typehash = keccak256(b"Witness(address to,address facilitator,uint256 validAfter)");
    let mut w_buf = Vec::with_capacity(128);
    w_buf.extend_from_slice(&witness_typehash);
    w_buf.extend_from_slice(&encode_address_word(to));
    w_buf.extend_from_slice(&encode_address_word(facilitator));
    w_buf.extend_from_slice(&encode_u64_word(transfer.valid_after));
    let witness_hash = keccak256(&w_buf);

    let main_typehash = keccak256(
        b"PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)Witness(address to,address facilitator,uint256 validAfter)",
    );
    let mut main_buf = Vec::with_capacity(6 * 32);
    main_buf.extend_from_slice(&main_typehash);
    main_buf.extend_from_slice(&token_perm_hash);
    main_buf.extend_from_slice(&encode_address_word(spender));
    main_buf.extend_from_slice(&nonce_word);
    main_buf.extend_from_slice(&encode_u64_word(transfer.deadline));
    main_buf.extend_from_slice(&witness_hash);
    let struct_hash = keccak256(&main_buf);

    let domain_sep = base_permit2_domain_separator();
    Ok(eip712_digest(&domain_sep, &struct_hash))
}

/// Signs a Base Mainnet EIP-3009 `TransferWithAuthorization` digest using Cloak's local
/// secp256k1 wallet key (`WalletSigningKey` hex) and returns a 65-byte Ethereum `0x{r}{s}{v}`
/// signature (`v ∈ {27, 28}`).
pub fn sign_eip3009_exact(
    wallet_key: &WalletSigningKey,
    transfer: &SurplusEip3009Transfer,
    token_name: &str,
    token_version: &str,
) -> Result<String, SurplusError> {
    let signing_key = parse_wallet_signing_key(wallet_key)?;
    let addr = derive_eip55_address(&signing_key);
    if !transfer.from.eq_ignore_ascii_case(&addr) {
        return Err(SurplusError::SigningFailed(
            "EIP-3009 transfer.from does not match local signing wallet".into(),
        ));
    }
    let digest = eip3009_signing_digest(transfer, token_name, token_version)?;
    sign_prehash_eth(&signing_key, &digest)
}

/// Signs a Base Mainnet Permit2 `PermitWitnessTransferFrom` digest using Cloak's local
/// secp256k1 wallet key (`WalletSigningKey` hex) and returns a 65-byte Ethereum `0x{r}{s}{v}`
/// signature (`v ∈ {27, 28}`).
pub fn sign_permit2_upto(
    wallet_key: &WalletSigningKey,
    transfer: &SurplusPermit2Transfer,
) -> Result<String, SurplusError> {
    let signing_key = parse_wallet_signing_key(wallet_key)?;
    let addr = derive_eip55_address(&signing_key);
    if !transfer.from.eq_ignore_ascii_case(&addr) {
        return Err(SurplusError::SigningFailed(
            "Permit2 transfer.from does not match local signing wallet".into(),
        ));
    }
    let digest = permit2_signing_digest(transfer)?;
    sign_prehash_eth(&signing_key, &digest)
}

/// Encodes the canonical x402 v2 base64 JSON `PAYMENT-SIGNATURE` header for EIP-3009 `exact`.
pub fn encode_exact_payment_signature_header(
    transfer: &SurplusEip3009Transfer,
    signature_hex: &str,
    terms: &SurplusX402Terms,
) -> Result<String, SurplusError> {
    let mut root = JsonMap::new();
    root.insert("x402Version".into(), json!(2));
    root.insert(
        "payload".into(),
        json!({
            "signature": signature_hex,
            "authorization": {
                "from": transfer.from,
                "to": transfer.to,
                "value": transfer.value_micro_usd.to_string(),
                "validAfter": transfer.valid_after.to_string(),
                "validBefore": transfer.valid_before.to_string(),
                "nonce": transfer.nonce_hex,
            }
        }),
    );
    root.insert("accepted".into(), terms.accepted_json.clone());
    if let Some(res) = &terms.resource_json {
        root.insert("resource".into(), res.clone());
    }
    let raw = serde_json::to_vec(&JsonValue::Object(root))
        .map_err(|e| SurplusError::SigningFailed(format!("encode exact header: {e}")))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(raw))
}

/// Encodes the canonical x402 v2 base64 JSON `PAYMENT-SIGNATURE` header for Permit2 `upto`.
pub fn encode_permit2_payment_signature_header(
    transfer: &SurplusPermit2Transfer,
    signature_hex: &str,
    terms: &SurplusX402Terms,
) -> Result<String, SurplusError> {
    let mut root = JsonMap::new();
    root.insert("x402Version".into(), json!(2));
    root.insert(
        "payload".into(),
        json!({
            "signature": signature_hex,
            "permit2Authorization": {
                "from": transfer.from,
                "permitted": {
                    "token": transfer.token,
                    "amount": transfer.amount_micro_usd.to_string(),
                },
                "spender": transfer.spender,
                "nonce": transfer.nonce_decimal,
                "deadline": transfer.deadline.to_string(),
                "witness": {
                    "to": transfer.to,
                    "facilitator": transfer.facilitator,
                    "validAfter": transfer.valid_after.to_string(),
                }
            }
        }),
    );
    root.insert("accepted".into(), terms.accepted_json.clone());
    if let Some(res) = &terms.resource_json {
        root.insert("resource".into(), res.clone());
    }
    let raw = serde_json::to_vec(&JsonValue::Object(root))
        .map_err(|e| SurplusError::SigningFailed(format!("encode Permit2 header: {e}")))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(raw))
}

/// Persisted anti-double-spend lock for an ambiguously submitted Surplus x402 authorization.
/// Mirrors `SurplusPaymentGuard` in Swift and `NoDoubleSignWhileUncertain` in TLA+.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusPaymentGuard {
    pub address: Option<String>,
    pub amount_micro_usd: u64,
    pub before_usdc_micro_usd: Option<u64>,
    pub expires_at_unix: u64,
    #[serde(default)]
    pub checked_unchanged: bool,
    /// x402 settlement scheme (`"exact"` or `"upto"`), recorded at signing time.
    #[serde(default)]
    pub scheme: Option<String>,
    /// Signed authorization nonce (`0x...` bytes32 for EIP-3009 `exact`, or base-10 uint256 for Permit2 `upto`).
    #[serde(default)]
    pub nonce: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurplusPaymentGuardResolution {
    /// On-chain nonce consumption or balance drop proved the earlier authorization settled.
    Settled,
    /// Authorization validity window plus skew margin expired without settling — safe to retry.
    ExpiredUnchanged,
    /// Prior authorization has not settled and has not yet expired — refuse new signature.
    StillPending,
}

impl SurplusPaymentGuard {
    /// Extra margin (seconds) beyond `validBefore`/`deadline` for Base block time & clock skew.
    pub const EXPIRY_MARGIN_SECONDS: u64 = 30;
    pub const DEFAULT_TIMEOUT_SECONDS: u64 = 120;

    pub fn new(
        address: Option<String>,
        amount_micro_usd: u64,
        before_usdc_micro_usd: Option<u64>,
        submitted_at_unix: u64,
        timeout_seconds: Option<u64>,
    ) -> Self {
        let window = timeout_seconds
            .unwrap_or(Self::DEFAULT_TIMEOUT_SECONDS)
            .max(60)
            .saturating_add(Self::EXPIRY_MARGIN_SECONDS);
        Self {
            address,
            amount_micro_usd,
            before_usdc_micro_usd,
            expires_at_unix: submitted_at_unix.saturating_add(window),
            checked_unchanged: false,
            scheme: None,
            nonce: None,
        }
    }

    pub fn with_signed_auth(
        mut self,
        scheme: impl Into<String>,
        nonce: impl Into<String>,
    ) -> Self {
        self.scheme = Some(scheme.into());
        self.nonce = Some(nonce.into());
        self
    }

    /// Evaluates whether the guarded authorization has settled, expired, or remains pending.
    ///
    /// When `nonce_settled` is available from on-chain `USDC.authorizationState` (`exact`)
    /// or `Permit2.nonceBitmap` (`upto`), it is authoritative; otherwise falls back to the
    /// Base USDC balance delta (any drop for `upto` partial settlement, full `amount_micro_usd`
    /// drop for `exact`).
    pub fn evaluate_with_nonce(
        &self,
        current_usdc_micro_usd: u64,
        nonce_settled: Option<bool>,
        now_unix: u64,
    ) -> SurplusPaymentGuardResolution {
        if nonce_settled == Some(true) {
            return SurplusPaymentGuardResolution::Settled;
        }
        if self.scheme.as_deref() == Some("upto") {
            if nonce_settled.is_none()
                && let Some(before) = self.before_usdc_micro_usd
                && before > current_usdc_micro_usd
            {
                return SurplusPaymentGuardResolution::Settled;
            }
        } else if let Some(before) = self.before_usdc_micro_usd
            && before >= current_usdc_micro_usd
            && (before - current_usdc_micro_usd) >= self.amount_micro_usd
        {
            return SurplusPaymentGuardResolution::Settled;
        }
        if now_unix >= self.expires_at_unix {
            return SurplusPaymentGuardResolution::ExpiredUnchanged;
        }
        SurplusPaymentGuardResolution::StillPending
    }

    pub fn evaluate(
        &self,
        current_usdc_micro_usd: u64,
        now_unix: u64,
    ) -> SurplusPaymentGuardResolution {
        self.evaluate_with_nonce(current_usdc_micro_usd, None, now_unix)
    }
}

/// Decoded settlement metadata from `PAYMENT-RESPONSE` (or `x-payment-response`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusPaymentResponse {
    pub success: bool,
    pub transaction: Option<String>,
    pub network: Option<String>,
    pub payer: Option<String>,
    /// Actual atomic USDC units settled (populated on Permit2 `upto` partial settlement).
    pub amount: Option<String>,
}

impl SurplusPaymentResponse {
    pub fn parse_headers(headers: &BTreeMap<String, String>) -> Option<Self> {
        let raw = headers
            .iter()
            .find(|(k, _)| {
                k.eq_ignore_ascii_case("payment-response")
                    || k.eq_ignore_ascii_case("x-payment-response")
            })?
            .1;
        let bytes = decode_base64_flexible(raw)?;
        let json: JsonValue = serde_json::from_slice(&bytes).ok()?;
        let obj = json.as_object()?;
        let success = obj
            .get("success")
            .and_then(JsonValue::as_bool)
            .unwrap_or(true);
        let transaction = obj
            .get("transaction")
            .or_else(|| obj.get("txHash"))
            .or_else(|| obj.get("tx_hash"))
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let network = obj
            .get("network")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let payer = obj
            .get("payer")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let amount = match obj.get("amount") {
            Some(JsonValue::String(s)) => Some(s.clone()),
            Some(JsonValue::Number(n)) => Some(n.to_string()),
            _ => None,
        };
        Some(Self {
            success,
            transaction,
            network,
            payer,
            amount,
        })
    }
}

/// Per-turn transparency & verification receipt parsed from live Surplus `X-SI-*`
/// and `PAYMENT-RESPONSE` headers + inline SSE usage costs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SurplusTurnReceipt {
    pub requested_model: Option<String>,
    pub actual_model: Option<String>,
    pub provider: Option<String>,
    pub provider_family: Option<String>,
    pub cost_usd: Option<String>,
    pub buyer_cost_micro_usd: Option<u64>,
    pub list_cost_micro_usd: Option<u64>,
    pub discount_pct: Option<f64>,
    pub savings_usd: Option<String>,
    pub request_id: Option<String>,
    pub privacy_level: Option<String>,
    pub zdr: Option<bool>,
    pub marketplace_attempts: Option<u32>,
    pub routing_decision_ms: Option<u64>,
    pub adapted_params: Option<String>,
    pub payment_scheme: Option<SurplusPaymentScheme>,
    pub settlement_tx: Option<String>,
    pub settled_micro_usd: Option<u64>,
}

impl SurplusTurnReceipt {
    pub fn from_headers(
        requested_model: Option<&str>,
        headers: &BTreeMap<String, String>,
        payment_scheme: Option<SurplusPaymentScheme>,
    ) -> Self {
        let lookup = |target: &str| -> Option<String> {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(target))
                .map(|(_, v)| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let payment = SurplusPaymentResponse::parse_headers(headers);
        let settled_micro_usd = payment
            .as_ref()
            .and_then(|p| p.amount.as_deref())
            .and_then(|s| s.parse::<u64>().ok());
        let buyer_cost_micro_usd =
            lookup("x-si-buyer-cost-micro").and_then(|v| v.parse::<u64>().ok());
        let list_cost_micro_usd =
            lookup("x-si-list-cost-micro").and_then(|v| v.parse::<u64>().ok());

        let mut receipt = Self {
            requested_model: lookup("x-si-requested-model")
                .or_else(|| requested_model.map(str::to_string)),
            actual_model: lookup("x-si-actual-model").or_else(|| lookup("x-si-model")),
            provider: lookup("x-si-served-by").or_else(|| lookup("x-si-provider")),
            provider_family: lookup("x-si-provider-family"),
            cost_usd: lookup("x-si-cost-usd"),
            buyer_cost_micro_usd,
            list_cost_micro_usd,
            discount_pct: lookup("x-si-discount-pct").and_then(|v| v.parse::<f64>().ok()),
            savings_usd: lookup("x-si-savings-usd"),
            request_id: lookup("x-request-id").or_else(|| lookup("x-si-request-id")),
            privacy_level: lookup("x-si-privacy-level"),
            zdr: lookup("x-si-zdr").map(|v| v.eq_ignore_ascii_case("true") || v == "1"),
            marketplace_attempts: lookup("x-si-marketplace-attempts")
                .or_else(|| lookup("x-si-attempts"))
                .and_then(|v| v.parse::<u32>().ok()),
            routing_decision_ms: lookup("x-si-routing-decision-ms")
                .and_then(|v| v.parse::<u64>().ok()),
            adapted_params: lookup("x-si-adapted-params"),
            payment_scheme,
            settlement_tx: payment.and_then(|p| p.transaction),
            settled_micro_usd,
        };
        receipt.recompute_derived_pricing();
        receipt
    }

    /// Merges inline SSE / JSON completion `buyer_cost_micro` & `list_cost_micro`
    /// and actual returned model name into the receipt.
    pub fn merge_inline_costs(
        &mut self,
        actual_model: Option<&str>,
        buyer_cost_micro: Option<u64>,
        list_cost_micro: Option<u64>,
    ) {
        if self.actual_model.is_none()
            && let Some(m) = actual_model.map(str::trim).filter(|s| !s.is_empty())
        {
            self.actual_model = Some(m.to_string());
        }
        if let Some(buyer) = buyer_cost_micro {
            self.buyer_cost_micro_usd = Some(buyer);
        }
        if let Some(list) = list_cost_micro {
            self.list_cost_micro_usd = Some(list);
        }
        self.recompute_derived_pricing();
    }

    fn recompute_derived_pricing(&mut self) {
        if let Some(buyer) = self.buyer_cost_micro_usd {
            if self.cost_usd.is_none() {
                self.cost_usd = Some(format_micro_usd(buyer));
            }
            if let Some(list) = self.list_cost_micro_usd
                && list > buyer
            {
                let saved = list - buyer;
                if self.savings_usd.is_none() {
                    self.savings_usd = Some(format_micro_usd(saved));
                }
                if self.discount_pct.is_none() {
                    self.discount_pct =
                        Some(((saved as f64 / list as f64) * 1000.0).round() / 10.0);
                }
            }
        }
    }

    /// True if Surplus returned a different model than requested.
    pub fn is_model_mismatch(&self) -> bool {
        let (Some(req), Some(act)) = (&self.requested_model, &self.actual_model) else {
            return false;
        };
        let strip = |m: &str| m.split(':').next().unwrap_or(m).trim().to_ascii_lowercase();
        strip(req) != strip(act)
    }

    /// Generates a secret-free diagnostic report (never includes prompt, reply, keys, or user PII)
    /// that can be safely copied when reporting a suspected model mismatch.
    pub fn mismatch_report_text(&self) -> String {
        let req = self.requested_model.as_deref().unwrap_or("unknown");
        let act = self.actual_model.as_deref().unwrap_or("unknown");
        let prov = self.provider.as_deref().unwrap_or("unknown");
        let fam = self.provider_family.as_deref().unwrap_or("unknown");
        let rid = self.request_id.as_deref().unwrap_or("none");
        let priv_lvl = self.privacy_level.as_deref().unwrap_or("unspecified");
        format!(
            "Surplus Model Verification Report (no prompt/reply content)\n\
             requested_model: {req}\n\
             actual_model: {act}\n\
             served_by: {prov}\n\
             provider_family: {fam}\n\
             request_id: {rid}\n\
             privacy_level: {priv_lvl}\n\
             mismatch_detected: {}",
            self.is_model_mismatch()
        )
    }
}

/// One model listed by Surplus Intelligence (`GET /v1/models` + `/api/markets`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusCatalogModel {
    pub id: String,
    pub display_name: String,
    pub provider_family: String,
    pub list_input_usd_per_mtok: Option<f64>,
    pub list_output_usd_per_mtok: Option<f64>,
    pub surplus_input_usd_per_mtok: Option<f64>,
    pub surplus_output_usd_per_mtok: Option<f64>,
    pub discount_pct: Option<f64>,
    pub zdr_supported: bool,
    pub min_privacy: Option<String>,
    pub context_length: Option<u64>,
}

/// On-chain Permit2 allowance status for the isolated Surplus Base wallet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SurplusPermit2Status {
    pub address: String,
    pub usdc_balance_micro_usd: u64,
    pub eth_balance_wei: String,
    pub allowance_micro_usd: u64,
    pub has_gas_for_approval: bool,
    pub upto_ready: bool,
}

/// Result of a capped ($0.05 max, 24 max_tokens) live Surplus route verification probe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurplusRouteProbeResult {
    pub ok: bool,
    pub model: String,
    pub latency_ms: u64,
    pub receipt: Option<SurplusTurnReceipt>,
    pub summary: String,
}

fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak::v256();
    let mut out = [0u8; 32];
    hasher.update(data);
    hasher.finalize(&mut out);
    out
}

fn eip712_digest(domain_separator: &[u8; 32], struct_hash: &[u8; 32]) -> [u8; 32] {
    let mut payload = Vec::with_capacity(66);
    payload.extend_from_slice(&[0x19, 0x01]);
    payload.extend_from_slice(domain_separator);
    payload.extend_from_slice(struct_hash);
    keccak256(&payload)
}

fn encode_u64_word(value: u64) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[24..].copy_from_slice(&value.to_be_bytes());
    word
}

fn encode_address_word(address: [u8; 20]) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(&address);
    word
}

fn parse_evm_address_bytes(addr: &str) -> Result<[u8; 20], SurplusError> {
    if !is_valid_evm_address(addr) {
        return Err(SurplusError::SigningFailed(format!(
            "invalid EVM address: {addr}"
        )));
    }
    let hex_part = addr
        .strip_prefix("0x")
        .or_else(|| addr.strip_prefix("0X"))
        .unwrap_or(addr);
    let raw = hex::decode(hex_part)
        .map_err(|e| SurplusError::SigningFailed(format!("invalid EVM address hex: {e}")))?;
    let mut out = [0u8; 20];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn is_non_zero_evm_address(addr: &str) -> bool {
    parse_evm_address_bytes(addr).is_ok_and(|bytes| bytes != [0u8; 20])
}

fn parse_bytes32_hex(input: &str) -> Result<[u8; 32], SurplusError> {
    let hex_part = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
        .unwrap_or(input);
    if hex_part.len() != 64 {
        return Err(SurplusError::SigningFailed(
            "bytes32 hex nonce must be exactly 32 bytes".into(),
        ));
    }
    let raw = hex::decode(hex_part)
        .map_err(|e| SurplusError::SigningFailed(format!("invalid bytes32 hex: {e}")))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn parse_wallet_signing_key(wallet_key: &WalletSigningKey) -> Result<SigningKey, SurplusError> {
    let raw_hex = wallet_key
        .trim()
        .strip_prefix("0x")
        .or_else(|| wallet_key.trim().strip_prefix("0X"))
        .unwrap_or(wallet_key.trim());
    let decoded = Zeroizing::new(
        hex::decode(raw_hex)
            .map_err(|e| SurplusError::SigningFailed(format!("invalid wallet key hex: {e}")))?,
    );
    if decoded.len() != 32 {
        return Err(SurplusError::SigningFailed(
            "wallet private key must be 32 bytes".into(),
        ));
    }
    let mut key_bytes = Zeroizing::new([0u8; 32]);
    key_bytes.copy_from_slice(&decoded);
    SigningKey::from_bytes((&*key_bytes).into())
        .map_err(|e| SurplusError::SigningFailed(format!("invalid secp256k1 key: {e}")))
}

fn sign_prehash_eth(signing_key: &SigningKey, digest: &[u8; 32]) -> Result<String, SurplusError> {
    let (sig, recid) = signing_key
        .sign_prehash_recoverable(digest)
        .map_err(|e| SurplusError::SigningFailed(format!("secp256k1 sign failed: {e}")))?;
    let mut bytes = [0u8; 65];
    bytes[..64].copy_from_slice(&sig.to_bytes());
    bytes[64] = 27 + recid.to_byte();
    Ok(format!("0x{}", hex::encode(bytes)))
}

/// Recovers the EIP-55 checksummed EVM signer address from a 65-byte Ethereum `0x{r}{s}{v}` signature.
pub fn recover_eth_signer(digest: &[u8; 32], signature_hex: &str) -> Result<String, SurplusError> {
    let stripped = signature_hex
        .strip_prefix("0x")
        .or_else(|| signature_hex.strip_prefix("0X"))
        .unwrap_or(signature_hex);
    let bytes = hex::decode(stripped)
        .map_err(|e| SurplusError::SigningFailed(format!("invalid signature hex: {e}")))?;
    if bytes.len() != 65 {
        return Err(SurplusError::SigningFailed(
            "Ethereum signature must be 65 bytes".into(),
        ));
    }
    let sig = Signature::from_slice(&bytes[..64])
        .map_err(|e| SurplusError::SigningFailed(format!("invalid signature bytes: {e}")))?;
    let v = bytes[64];
    let recid_byte = match v {
        0 | 1 => v,
        27 | 28 => v - 27,
        _ => {
            return Err(SurplusError::SigningFailed(format!(
                "invalid Ethereum recovery id v={v}"
            )));
        }
    };
    let recid = RecoveryId::from_byte(recid_byte)
        .ok_or_else(|| SurplusError::SigningFailed("invalid recovery id".into()))?;
    let verifying = VerifyingKey::recover_from_prehash(digest, &sig, recid)
        .map_err(|e| SurplusError::SigningFailed(format!("ecrecover failed: {e}")))?;
    let uncompressed = verifying.to_encoded_point(false);
    let pub_hash = keccak256(&uncompressed.as_bytes()[1..]);
    let mut addr = [0u8; 20];
    addr.copy_from_slice(&pub_hash[12..]);
    Ok(to_eip55_checksum(&addr))
}

fn decode_base64_flexible(value: &str) -> Option<Vec<u8>> {
    let trimmed = value.trim();
    if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
        return Some(raw);
    }
    let normalized = trimmed.replace('-', "+").replace('_', "/");
    let padded = match normalized.len() % 4 {
        0 => normalized,
        rem => format!("{normalized}{}", "=".repeat(4 - rem)),
    };
    base64::engine::general_purpose::STANDARD
        .decode(padded)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_wallet() -> (WalletSigningKey, String) {
        // Hardhat/Anvil well-known test key #0 (never used for real funds).
        let key = Zeroizing::new(
            "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80".to_string(),
        );
        let addr = derive_eip55_address(&parse_wallet_signing_key(&key).unwrap());
        (key, addr)
    }

    fn sample_dual_402_challenge() -> Vec<u8> {
        serde_json::to_vec(&json!({
            "x402Version": 2,
            "resource": {
                "url": "https://api.surplusintelligence.ai/v1/chat/completions",
                "mimeType": "application/json"
            },
            "accepts": [
                {
                    "scheme": "upto",
                    "network": "eip155:8453",
                    "asset": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                    "amount": "120000",
                    "payTo": "0x70997970C51812dc3A010C7d01b50e0d17dc79C8",
                    "maxTimeoutSeconds": 300,
                    "extra": {
                        "name": "USD Coin",
                        "version": "2",
                        "facilitatorAddress": "0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC"
                    }
                },
                {
                    "scheme": "exact",
                    "network": "eip155:8453",
                    "asset": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                    "amount": "120000",
                    "payTo": "0x70997970C51812dc3A010C7d01b50e0d17dc79C8",
                    "maxTimeoutSeconds": 180,
                    "extra": {
                        "name": "USD Coin",
                        "version": "2"
                    }
                }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn base_permit2_domain_separator_matches_live_base_mainnet() {
        let computed = format!("0x{}", hex::encode(base_permit2_domain_separator()));
        assert_eq!(computed, SURPLUS_BASE_PERMIT2_DOMAIN_SEPARATOR_HEX);
    }

    #[test]
    fn decimal_uint256_matches_big_endian_vectors_and_roundtrips() {
        assert_eq!(decimal_uint256_from_bytes(&[0]), "0");
        assert_eq!(decimal_uint256_from_bytes(&[1, 0]), "256");
        let max_bytes = [0xffu8; 32];
        let max_dec = decimal_uint256_from_bytes(&max_bytes);
        assert_eq!(
            max_dec,
            "115792089237316195423570985008687907853269984665640564039457584007913129639935"
        );
        assert_eq!(parse_decimal_uint256_be(&max_dec).unwrap(), max_bytes);
        assert!(
            parse_decimal_uint256_be(
                "115792089237316195423570985008687907853269984665640564039457584007913129639936"
            )
            .is_err()
        );
    }

    #[test]
    fn url_and_header_allowlists_fail_closed_against_smuggling() {
        assert!(is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/models").is_ok());
        assert!(
            is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/chat/completions")
                .is_ok()
        );
        assert!(
            is_allowed_surplus_url(
                "https://api.surplusintelligence.ai/api/providers?zdr=true&min_privacy=zero_retention"
            )
            .is_ok()
        );
        assert!(
            is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/requests/req_123")
                .is_ok()
        );
        assert!(
            is_allowed_surplus_url("https://api.surplusintelligence.ai/zdr/v1/chat/completions")
                .is_ok()
        );
        assert!(
            is_allowed_surplus_url(
                "https://api.surplusintelligence.ai/zdr/min25/v1/chat/completions"
            )
            .is_ok()
        );
        assert!(is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/buyer/me").is_ok());
        assert!(is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/prices").is_ok());

        // Reject traversal, evil hosts, query on chat, userinfo, port, http.
        assert!(is_allowed_surplus_url("http://api.surplusintelligence.ai/v1/models").is_err());
        assert!(is_allowed_surplus_url("https://evil.example/v1/models").is_err());
        assert!(
            is_allowed_surplus_url("https://api.surplusintelligence.ai:8443/v1/models").is_err()
        );
        assert!(
            is_allowed_surplus_url("https://user@api.surplusintelligence.ai/v1/models").is_err()
        );
        assert!(is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/../admin").is_err());
        assert!(
            is_allowed_surplus_url("https://api.surplusintelligence.ai/v1/%2e%2e/admin").is_err()
        );
        assert!(
            is_allowed_surplus_url(
                "https://api.surplusintelligence.ai/v1/chat/completions?prompt=secret"
            )
            .is_err()
        );

        let mut headers = BTreeMap::new();
        headers.insert("Authorization".into(), "Bearer inf_test".into());
        headers.insert("X-SI-Require".into(), "data.zdr".into());
        headers.insert("Cookie".into(), "session=leak".into());
        headers.insert("X-Forwarded-For".into(), "1.2.3.4".into());
        headers.insert("X-SI-Route-Objective".into(), "price\r\nEvil: 1".into());

        let filtered = filter_surplus_request_headers(&headers);
        assert_eq!(filtered.len(), 2);
        assert_eq!(
            filtered.get("authorization").map(String::as_str),
            Some("Bearer inf_test")
        );
        assert_eq!(
            filtered.get("x-si-require").map(String::as_str),
            Some("data.zdr")
        );
    }

    #[test]
    fn policy_enforces_private_cloud_and_no_zdr_silent_downgrade() {
        let policy = SurplusChatPolicy {
            model: "anthropic/claude-sonnet-4".into(),
            privacy_level: SurplusPrivacyLevel::ZeroRetention,
            require_zdr: true,
            trusted_only: true,
            route_objective: SurplusRouteObjective::Price,
            min_discount_pct: Some(25),
            provider_pin: None,
        };
        let zdr_off = SurplusProviderCatalog {
            zdr_routing_available: false,
            min_privacy_available: false,
            providers: vec![],
        };
        let zdr_on = SurplusProviderCatalog {
            zdr_routing_available: true,
            min_privacy_available: true,
            providers: vec![],
        };

        assert_eq!(
            policy.validate(SecurityProfile::LocalOnly, Some(&zdr_on)),
            Err(SurplusError::BlockedBySecurityProfile(
                SecurityProfile::LocalOnly
            ))
        );
        assert_eq!(
            policy.validate(SecurityProfile::AnonCloud, Some(&zdr_on)),
            Err(SurplusError::BlockedBySecurityProfile(
                SecurityProfile::AnonCloud
            ))
        );
        assert_eq!(
            policy.validate(SecurityProfile::PrivateCloud, Some(&zdr_off)),
            Err(SurplusError::ZdrUnavailable)
        );
        assert!(
            policy
                .validate(SecurityProfile::PrivateCloud, Some(&zdr_on))
                .is_ok()
        );

        assert_eq!(
            surplus_chat_completions_path(true, Some(30)).unwrap(),
            "/zdr/min30/v1/chat/completions"
        );
        assert_eq!(
            surplus_chat_completions_path(true, None).unwrap(),
            "/zdr/v1/chat/completions"
        );
        assert_eq!(
            surplus_chat_completions_path(false, None).unwrap(),
            "/v1/chat/completions"
        );
        assert_eq!(
            build_surplus_model_id("openai/gpt-5", true, Some(30)).unwrap(),
            "openai/gpt-5"
        );
    }

    #[test]
    fn parses_402_challenge_selects_upto_or_exact_and_enforces_caps() {
        let body = sample_dual_402_challenge();
        let encoded_hdr = base64::engine::general_purpose::STANDARD.encode(&body);
        let mut headers = BTreeMap::new();
        headers.insert("PAYMENT-REQUIRED".into(), encoded_hdr);

        let upto_terms = SurplusX402Terms::parse_challenge(&headers, &[], true).unwrap();
        assert_eq!(upto_terms.scheme, SurplusPaymentScheme::Upto);
        assert_eq!(upto_terms.amount_micro_usd, 120_000);
        assert_eq!(
            upto_terms.facilitator_address.as_deref(),
            Some("0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC")
        );

        let exact_terms = SurplusX402Terms::parse_challenge(&headers, &[], false).unwrap();
        assert_eq!(exact_terms.scheme, SurplusPaymentScheme::Exact);
        assert_eq!(exact_terms.max_timeout_seconds, 180);

        // Enforce per-turn cap and SpendPolicy fail-closed.
        assert!(
            upto_terms
                .enforce_budget(SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, None)
                .is_ok()
        );
        assert!(matches!(
            upto_terms.enforce_budget(50_000, None),
            Err(SurplusError::ExceedsTurnCap { .. })
        ));

        let mut spend = SpendPolicy::enabled_defaults();
        spend.per_call_limit_micro_usd = 100_000;
        assert!(matches!(
            upto_terms.enforce_budget(SURPLUS_DEFAULT_MAX_TURN_MICRO_USD, Some(&spend)),
            Err(SurplusError::BlockedBySpendPolicy(_))
        ));

        // Reject non-Base or zero-address challenges.
        let bad = serde_json::to_vec(&json!({
            "accepts": [{
                "scheme": "exact",
                "network": "eip155:1",
                "asset": SURPLUS_BASE_USDC,
                "amount": "1000",
                "payTo": "0x70997970C51812dc3A010C7d01b50e0d17dc79C8",
                "maxTimeoutSeconds": 120,
                "extra": { "name": "USD Coin", "version": "2" }
            }]
        }))
        .unwrap();
        assert_eq!(
            SurplusX402Terms::parse_challenge(&BTreeMap::new(), &bad, true),
            Err(SurplusError::NoValidBaseUsdcOption)
        );
    }

    #[test]
    fn signs_and_recovers_both_eip3009_exact_and_permit2_upto_headers() {
        let (wallet, wallet_addr) = sample_wallet();
        assert_eq!(wallet_addr, "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266");
        let body = sample_dual_402_challenge();

        // 1. EIP-3009 exact sign + ecrecover + header encode
        let exact_terms =
            SurplusX402Terms::parse_challenge(&BTreeMap::new(), &body, false).unwrap();
        let exact_transfer = SurplusEip3009Transfer {
            from: wallet_addr.clone(),
            to: exact_terms.pay_to.clone(),
            value_micro_usd: exact_terms.amount_micro_usd,
            valid_after: 1_760_000_000,
            valid_before: 1_760_000_180,
            nonce_hex: "0x1111111111111111111111111111111111111111111111111111111111111111".into(),
        };
        let exact_sig = sign_eip3009_exact(
            &wallet,
            &exact_transfer,
            &exact_terms.token_name,
            &exact_terms.token_version,
        )
        .unwrap();
        let exact_digest = eip3009_signing_digest(
            &exact_transfer,
            &exact_terms.token_name,
            &exact_terms.token_version,
        )
        .unwrap();
        assert_eq!(
            recover_eth_signer(&exact_digest, &exact_sig).unwrap(),
            wallet_addr
        );

        let exact_hdr =
            encode_exact_payment_signature_header(&exact_transfer, &exact_sig, &exact_terms)
                .unwrap();
        let exact_decoded: JsonValue =
            serde_json::from_slice(&decode_base64_flexible(&exact_hdr).unwrap()).unwrap();
        assert_eq!(exact_decoded["x402Version"], 2);
        assert_eq!(exact_decoded["payload"]["signature"], exact_sig);
        assert_eq!(exact_decoded["payload"]["authorization"]["value"], "120000");

        // 2. Permit2 upto sign + ecrecover + header encode
        let upto_terms = SurplusX402Terms::parse_challenge(&BTreeMap::new(), &body, true).unwrap();
        let nonce_dec = decimal_uint256_from_bytes(&[0x42u8; 32]);
        let permit2_transfer = SurplusPermit2Transfer {
            from: wallet_addr.clone(),
            token: SURPLUS_BASE_USDC.to_string(),
            amount_micro_usd: upto_terms.amount_micro_usd,
            spender: SURPLUS_UPTO_PERMIT2_PROXY.to_string(),
            nonce_decimal: nonce_dec.clone(),
            deadline: 1_760_000_300,
            to: upto_terms.pay_to.clone(),
            facilitator: upto_terms.facilitator_address.clone().unwrap(),
            valid_after: 0,
        };
        let permit2_sig = sign_permit2_upto(&wallet, &permit2_transfer).unwrap();
        let permit2_digest = permit2_signing_digest(&permit2_transfer).unwrap();
        assert_eq!(
            recover_eth_signer(&permit2_digest, &permit2_sig).unwrap(),
            wallet_addr
        );

        let permit2_hdr =
            encode_permit2_payment_signature_header(&permit2_transfer, &permit2_sig, &upto_terms)
                .unwrap();
        let permit2_decoded: JsonValue =
            serde_json::from_slice(&decode_base64_flexible(&permit2_hdr).unwrap()).unwrap();
        assert_eq!(permit2_decoded["x402Version"], 2);
        assert_eq!(permit2_decoded["payload"]["signature"], permit2_sig);
        assert_eq!(
            permit2_decoded["payload"]["permit2Authorization"]["spender"],
            SURPLUS_UPTO_PERMIT2_PROXY
        );
        assert_eq!(
            permit2_decoded["payload"]["permit2Authorization"]["nonce"],
            nonce_dec
        );
        assert_eq!(
            permit2_decoded["payload"]["permit2Authorization"]["witness"]["validAfter"],
            "0"
        );
    }

    #[test]
    fn payment_guard_and_permit2_revoke_invariants_hold() {
        let guard = SurplusPaymentGuard::new(
            Some("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266".into()),
            100_000,
            Some(500_000),
            1_000,
            Some(120),
        );
        assert_eq!(guard.expires_at_unix, 1_150);
        assert_eq!(
            guard.evaluate(500_000, 1_050),
            SurplusPaymentGuardResolution::StillPending
        );
        assert_eq!(
            guard.evaluate(400_000, 1_050),
            SurplusPaymentGuardResolution::Settled
        );
        assert_eq!(
            guard.evaluate(500_000, 1_150),
            SurplusPaymentGuardResolution::ExpiredUnchanged
        );

        // On-chain nonce check settles immediately even when balance hasn't dropped by the full cap.
        let upto_guard = SurplusPaymentGuard::new(
            Some("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266".into()),
            100_000,
            Some(500_000),
            1_000,
            Some(120),
        )
        .with_signed_auth("upto", "1234567890");
        assert_eq!(
            upto_guard.evaluate_with_nonce(500_000, Some(true), 1_050),
            SurplusPaymentGuardResolution::Settled
        );
        // When on-chain Permit2 bitmap confirms nonce is NOT yet consumed, stay pending even on balance delta.
        assert_eq!(
            upto_guard.evaluate_with_nonce(480_000, Some(false), 1_050),
            SurplusPaymentGuardResolution::StillPending
        );
        // Legacy fallback without on-chain nonce check treats any non-zero upto partial drop as settled.
        assert_eq!(
            upto_guard.evaluate_with_nonce(480_000, None, 1_050),
            SurplusPaymentGuardResolution::Settled
        );
        // Backwards-compatible deserialization without scheme/nonce fields.
        let legacy_guard: SurplusPaymentGuard = serde_json::from_value(json!({
            "address": "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266",
            "amountMicroUsd": 100000,
            "beforeUsdcMicroUsd": 500000,
            "expiresAtUnix": 1150,
            "checkedUnchanged": false
        }))
        .unwrap();
        assert_eq!(legacy_guard.scheme, None);
        assert_eq!(legacy_guard.nonce, None);

        // Permit2 revoke blocked while uncertain (matches TLA+ Permit2UptoRequiresAllowance).
        assert_eq!(
            validate_permit2_approval_cap(0, true),
            Err(SurplusError::Permit2ChangeBlockedWhileUncertain)
        );
        assert!(validate_permit2_approval_cap(0, false).is_ok());
        assert!(validate_permit2_approval_cap(25_000_000, false).is_ok());
        assert!(matches!(
            validate_permit2_approval_cap(SURPLUS_MAX_PERMIT2_APPROVAL_MICRO_USD + 1, false),
            Err(SurplusError::Permit2AllowanceOutOfRange { .. })
        ));
    }

    #[test]
    fn parses_turn_receipt_payment_response_and_secret_free_mismatch_report() {
        let payment_resp = base64::engine::general_purpose::STANDARD.encode(
            serde_json::to_vec(&json!({
                "success": true,
                "transaction": "0xabc123",
                "network": "eip155:8453",
                "payer": "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266",
                "amount": "42500"
            }))
            .unwrap(),
        );
        let mut headers = BTreeMap::new();
        headers.insert("PAYMENT-RESPONSE".into(), payment_resp);
        headers.insert("X-SI-Provider".into(), "seller-alpha".into());
        headers.insert("X-SI-Actual-Model".into(), "openai/gpt-4o-mini".into());
        headers.insert("X-SI-Cost-USD".into(), "0.0425".into());
        headers.insert("X-SI-Discount-Pct".into(), "34.5".into());
        headers.insert("X-SI-Request-Id".into(), "req_9988".into());
        headers.insert("X-SI-ZDR".into(), "true".into());

        let receipt = SurplusTurnReceipt::from_headers(
            Some("anthropic/claude-sonnet-4:zdr"),
            &headers,
            Some(SurplusPaymentScheme::Upto),
        );
        assert!(receipt.is_model_mismatch());
        assert_eq!(receipt.settled_micro_usd, Some(42_500));
        assert_eq!(receipt.settlement_tx.as_deref(), Some("0xabc123"));
        assert_eq!(receipt.zdr, Some(true));

        let report = receipt.mismatch_report_text();
        assert!(report.contains("anthropic/claude-sonnet-4:zdr"));
        assert!(report.contains("openai/gpt-4o-mini"));
        assert!(report.contains("req_9988"));
        assert!(report.contains("mismatch_detected: true"));
    }
}
