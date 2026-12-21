//! Typed Monerium API v2 domain models, ISO 13616 IBAN MOD-97 validation,
//! exact integer EUR-cents parsing, `placeOrderMessage` & EIP-4361 SIWE builders,
//! and local ERC-7730 clear-signing previews.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::credentials::{keccak256, to_eip55_checksum};
use crate::jcs::sha256_prefixed_jcs;

pub const MONERIUM_SANDBOX_API_BASE: &str = "https://api.monerium.dev";
pub const MONERIUM_PRODUCTION_API_BASE: &str = "https://api.monerium.app";
pub const MONERIUM_OWNERSHIP_MESSAGE: &str = "I hereby declare that I am the address owner.";

/// Conservative large-wire threshold (€2,500.00) that surfaces a clear-sign caution flag.
pub const LARGE_SEPA_CAUTION_CENTS: u64 = 250_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumEnvironment {
    #[default]
    Sandbox,
    Production,
}

impl MoneriumEnvironment {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Production => "production",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Sandbox => "Sandbox",
            Self::Production => "Production (Live EUR)",
        }
    }

    pub const fn api_base(self) -> &'static str {
        match self {
            Self::Sandbox => MONERIUM_SANDBOX_API_BASE,
            Self::Production => MONERIUM_PRODUCTION_API_BASE,
        }
    }

    pub const fn host(self) -> &'static str {
        match self {
            Self::Sandbox => "api.monerium.dev",
            Self::Production => "api.monerium.app",
        }
    }

    pub const fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }

    pub fn parse(raw: &str) -> Result<Self, MoneriumError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "sandbox" | "dev" | "testnet" => Ok(Self::Sandbox),
            "production" | "prod" | "mainnet" | "live" => Ok(Self::Production),
            other => Err(MoneriumError::InvalidInput(format!(
                "unsupported Monerium environment '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumChain {
    #[default]
    Gnosis,
    Base,
    Ethereum,
    Polygon,
}

impl MoneriumChain {
    pub const ALL: &'static [Self] = &[Self::Gnosis, Self::Base, Self::Ethereum, Self::Polygon];

    pub const fn api_name(self) -> &'static str {
        match self {
            Self::Gnosis => "gnosis",
            Self::Base => "base",
            Self::Ethereum => "ethereum",
            Self::Polygon => "polygon",
        }
    }

    pub const fn sandbox_api_name(self) -> &'static str {
        match self {
            Self::Gnosis => "chiado",
            Self::Base => "basesepolia",
            Self::Ethereum => "sepolia",
            Self::Polygon => "amoy",
        }
    }

    pub const fn wire_name_for(self, env: MoneriumEnvironment) -> &'static str {
        match env {
            MoneriumEnvironment::Sandbox => self.sandbox_api_name(),
            MoneriumEnvironment::Production => self.api_name(),
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Gnosis => "Gnosis",
            Self::Base => "Base",
            Self::Ethereum => "Ethereum",
            Self::Polygon => "Polygon",
        }
    }

    pub const fn chain_id(self, env: MoneriumEnvironment) -> u64 {
        match (self, env) {
            (Self::Gnosis, MoneriumEnvironment::Production) => 100,
            (Self::Base, MoneriumEnvironment::Production) => 8_453,
            (Self::Ethereum, MoneriumEnvironment::Production) => 1,
            (Self::Polygon, MoneriumEnvironment::Production) => 137,
            (Self::Gnosis, MoneriumEnvironment::Sandbox) => 10_200,
            (Self::Base, MoneriumEnvironment::Sandbox) => 84_532,
            (Self::Ethereum, MoneriumEnvironment::Sandbox) => 11_155_111,
            (Self::Polygon, MoneriumEnvironment::Sandbox) => 80_002,
        }
    }

    /// Official Monerium EURe v2 contract addresses verified against live
    /// `api.monerium.app/tokens` (Production) and `api.monerium.dev/tokens` (Sandbox).
    pub const fn eure_contract_address(self, env: MoneriumEnvironment) -> Option<&'static str> {
        match (self, env) {
            (Self::Gnosis, MoneriumEnvironment::Production) => {
                Some("0x420CA0f9B9b604cE0fd9C18EF134C705e5Fa3430")
            }
            (Self::Base, MoneriumEnvironment::Production) => {
                Some("0xbf6e2966A9C3D99C9E4D069E04f7Bdb9C8aa762C")
            }
            (Self::Ethereum, MoneriumEnvironment::Production) => {
                Some("0x39b8B6385416f4cA36a20319F70D28621895279D")
            }
            (Self::Polygon, MoneriumEnvironment::Production) => {
                Some("0xE0aEa583266584DafBB3f9C3211d5588c73fEa8d")
            }
            (Self::Gnosis, MoneriumEnvironment::Sandbox) => {
                Some("0x7a47605930002CC2Cd2c3c408D1F33fc2a18aB71")
            }
            (Self::Base, MoneriumEnvironment::Sandbox) => {
                Some("0x29F37F6adCa168B79B8d9567eab9BE3fBF21db85")
            }
            (Self::Ethereum, MoneriumEnvironment::Sandbox) => {
                Some("0x67b34b93ac295c985e856E5B8A20D83026b580Eb")
            }
            (Self::Polygon, MoneriumEnvironment::Sandbox) => {
                Some("0xeD5D0B6C5BEFfDd607639094397C223536B0Bae7")
            }
        }
    }

    pub fn parse(raw: &str) -> Result<Self, MoneriumError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gnosis" | "chiado" | "100" | "10200" => Ok(Self::Gnosis),
            "base" | "base-sepolia" | "basesepolia" | "8453" | "84532" => Ok(Self::Base),
            "ethereum" | "eth" | "sepolia" | "1" | "11155111" => Ok(Self::Ethereum),
            "polygon" | "matic" | "amoy" | "137" | "80002" => Ok(Self::Polygon),
            other => Err(MoneriumError::UnsupportedChain(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumAccountKind {
    #[default]
    SelfCustodyEoa,
    SafeV141,
    PrivateFundsBridge,
}

impl MoneriumAccountKind {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::SelfCustodyEoa => "Cloak Self-Custody Wallet (EOA)",
            Self::SafeV141 => "Safe v1.4.1 Multisig (EIP-1271)",
            Self::PrivateFundsBridge => "Cloak Private Funds Bridge",
        }
    }

    pub const fn signature_kind(self) -> &'static str {
        match self {
            Self::SelfCustodyEoa | Self::PrivateFundsBridge => "EIP-191 personal_sign",
            Self::SafeV141 => "Safe v1.4.1 EIP-1271",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, MoneriumError> {
        match raw.trim() {
            "" | "selfCustodyEoa" | "eoa" => Ok(Self::SelfCustodyEoa),
            "safeV141" | "safe" => Ok(Self::SafeV141),
            "privateFundsBridge" | "privateFunds" => Ok(Self::PrivateFundsBridge),
            other => Err(MoneriumError::InvalidInput(format!(
                "unsupported accountKind '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumRecipientKind {
    Individual,
    #[default]
    Company,
}

impl MoneriumRecipientKind {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Individual => "Individual",
            Self::Company => "Company",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, MoneriumError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "company" | "business" | "corporate" => Ok(Self::Company),
            "individual" | "person" | "personal" => Ok(Self::Individual),
            other => Err(MoneriumError::InvalidInput(format!(
                "unsupported recipientKind '{other}' (expected 'individual' or 'company')"
            ))),
        }
    }
}

/// Validates and normalizes an ISO-3166-1 alpha-2 country code for SEPA counterpart details,
/// falling back to the 2-letter country prefix of a validated IBAN when omitted.
pub fn resolve_recipient_country(
    country_override: Option<&str>,
    normalized_iban: &str,
) -> Result<String, MoneriumError> {
    if let Some(raw) = country_override.map(str::trim).filter(|s| !s.is_empty()) {
        let up = raw.to_ascii_uppercase();
        if up.len() == 2 && up.bytes().all(|b| b.is_ascii_uppercase()) {
            return Ok(up);
        }
        return Err(MoneriumError::InvalidInput(
            "recipient country must be a 2-letter ISO code (e.g. DE, FR, IS)".into(),
        ));
    }
    let prefix = normalized_iban.get(0..2).unwrap_or("");
    if prefix.len() == 2 && prefix.bytes().all(|b| b.is_ascii_uppercase()) {
        return Ok(prefix.to_string());
    }
    Err(MoneriumError::InvalidInput(
        "could not determine 2-letter ISO recipient country from IBAN".into(),
    ))
}

/// Builds the Monerium API v2 `counterpart.details` JSON object (`companyName` + `country`,
/// or `firstName` + `lastName` + `country`).
pub fn build_counterpart_details_json(
    kind: MoneriumRecipientKind,
    recipient_name: &str,
    country_override: Option<&str>,
    normalized_iban: &str,
) -> Result<serde_json::Value, MoneriumError> {
    let clean = recipient_name.trim();
    if clean.is_empty() || clean.len() > 140 {
        return Err(MoneriumError::InvalidInput(
            "recipient name must be between 1 and 140 characters".into(),
        ));
    }
    let country = resolve_recipient_country(country_override, normalized_iban)?;
    match kind {
        MoneriumRecipientKind::Company => Ok(json!({
            "companyName": clean,
            "country": country,
        })),
        MoneriumRecipientKind::Individual => {
            let mut parts = clean.split_whitespace();
            let first = parts.next().unwrap_or("");
            let last = parts.collect::<Vec<_>>().join(" ");
            if first.is_empty() || last.is_empty() {
                return Err(MoneriumError::InvalidInput(
                    "Individual recipients require both first and last name (or choose Company)."
                        .into(),
                ));
            }
            Ok(json!({
                "firstName": first,
                "lastName": last,
                "country": country,
            }))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumOrderKind {
    Issue,
    Redeem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumOrderState {
    Placed,
    Pending,
    Processed,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumProfileSummary {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumAuthContext {
    pub user_id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub default_profile: Option<String>,
    #[serde(default)]
    pub profiles: Vec<MoneriumProfileSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumIban {
    pub iban: String,
    #[serde(default)]
    pub bic: String,
    pub address: String,
    pub chain: String,
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email_notifications: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumBalance {
    pub chain: MoneriumChain,
    pub address: String,
    pub currency: String,
    pub amount: String,
    pub amount_cents: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumCounterpartIdentifier {
    pub standard: String,
    pub iban: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumCounterpartDetails {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumCounterpart {
    pub identifier: MoneriumCounterpartIdentifier,
    pub details: MoneriumCounterpartDetails,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumOrder {
    pub id: String,
    #[serde(default)]
    pub profile: String,
    pub kind: MoneriumOrderKind,
    pub state: MoneriumOrderState,
    pub amount: String,
    #[serde(default)]
    pub currency: String,
    pub chain: String,
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart: Option<MoneriumCounterpart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default)]
    pub placed_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoneriumRiskSeverity {
    Info,
    Caution,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumRiskFlag {
    pub code: String,
    pub severity: MoneriumRiskSeverity,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumClearSignField {
    pub label: String,
    pub value: String,
    pub monospaced: bool,
}

/// Structured ERC-7730-aligned clear-signing preview presented to the human owner
/// before Touch ID / Windows Hello / Polkit authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumClearSignPreview {
    pub schema: String,
    pub protocol: String,
    pub action: String,
    pub summary: String,
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub chain_id: u64,
    pub account_kind: MoneriumAccountKind,
    pub source_address: String,
    pub eure_contract: Option<String>,
    pub recipient_name: String,
    pub recipient_iban_normalized: String,
    pub recipient_iban_display: String,
    pub amount_eur_formatted: String,
    pub amount_eur_decimal: String,
    pub amount_cents: u64,
    pub amount_atomic_18: String,
    pub memo: Option<String>,
    pub place_order_message: String,
    pub place_order_message_sha256: String,
    pub eip191_digest_hex: String,
    pub clear_sign_digest_sha256: String,
    pub requires_production_opt_in: bool,
    pub requires_risk_ack: bool,
    pub fields: Vec<MoneriumClearSignField>,
    pub risks: Vec<MoneriumRiskFlag>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumSiweChallenge {
    pub environment: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub chain_id: u64,
    pub address: String,
    pub domain: String,
    pub uri: String,
    pub nonce: String,
    pub issued_at: String,
    pub expires_at: String,
    pub siwe_message: String,
    pub siwe_eip191_digest_hex: String,
    pub ownership_message: String,
    pub ownership_eip191_digest_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MoneriumError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("unsupported Monerium chain '{0}'")]
    UnsupportedChain(String),
    #[error("invalid EVM address for {field}: expected non-zero 0x + 40 hex chars")]
    InvalidAddress { field: &'static str },
    #[error("invalid IBAN: {0}")]
    InvalidIban(String),
    #[error("invalid EUR amount: {0}")]
    InvalidAmount(String),
    #[error("network blocked by Cloak posture ({code}): {message}")]
    PolicyBlocked { code: String, message: String },
    #[error("disallowed Monerium URL: {0}")]
    DisallowedUrl(String),
    #[error(
        "Monerium production mainnet safety gate requires explicit opt-in and owner confirmation"
    )]
    ProductionOptInRequired,
    #[error("Monerium session is not connected for {0}")]
    NotConnected(String),
    #[error("OAuth error: {0}")]
    OAuthError(String),
    #[error("upstream Monerium API error ({status}): {message}")]
    ApiError { status: u16, message: String },
    #[error("network error: {0}")]
    NetworkError(String),
    #[error("duplicate or in-flight order blocked to prevent double-send: {0}")]
    DuplicateOrder(String),
    #[error("daily EUR outflow limit exceeded: {0}")]
    DailyLimitExceeded(String),
    #[error("approval revalidation failed ({code}): {message}")]
    ApprovalFailed { code: String, message: String },
    #[error("storage error: {0}")]
    StorageError(String),
}

impl MoneriumError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_input",
            Self::UnsupportedChain(_) => "unsupported_chain",
            Self::InvalidAddress { .. } => "invalid_address",
            Self::InvalidIban(_) => "invalid_iban",
            Self::InvalidAmount(_) => "invalid_amount",
            Self::PolicyBlocked { .. } => "policy_blocked",
            Self::DisallowedUrl(_) => "disallowed_url",
            Self::ProductionOptInRequired => "production_opt_in_required",
            Self::NotConnected(_) => "not_connected",
            Self::OAuthError(_) => "oauth_error",
            Self::ApiError { .. } => "monerium_api_error",
            Self::NetworkError(_) => "network_error",
            Self::DuplicateOrder(_) => "duplicate_order_prevented",
            Self::DailyLimitExceeded(_) => "daily_limit_exceeded",
            Self::ApprovalFailed { .. } => "approval_revalidation_failed",
            Self::StorageError(_) => "monerium_storage_error",
        }
    }
}

/// Validates a non-zero 20-byte EVM address and normalizes it with EIP-55 checksum.
pub fn validate_evm_address(raw: &str, field: &'static str) -> Result<String, MoneriumError> {
    let trimmed = raw.trim();
    let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    else {
        return Err(MoneriumError::InvalidAddress { field });
    };
    if hex_part.len() != 40
        || !hex_part.bytes().all(|b| b.is_ascii_hexdigit())
        || hex_part.bytes().all(|b| b == b'0')
    {
        return Err(MoneriumError::InvalidAddress { field });
    }
    let bytes = hex::decode(hex_part).map_err(|_| MoneriumError::InvalidAddress { field })?;
    let arr: [u8; 20] = bytes
        .try_into()
        .map_err(|_| MoneriumError::InvalidAddress { field })?;
    Ok(to_eip55_checksum(&arr))
}

/// Validates an ISO 13616 IBAN (structure, length 15..=34, country length check for major SEPA
/// countries, and MOD-97-10 checksum) and returns the uppercase compact form without spaces.
pub fn validate_and_normalize_iban(raw: &str) -> Result<String, MoneriumError> {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    if compact.len() < 15 || compact.len() > 34 {
        return Err(MoneriumError::InvalidIban(
            "IBAN must be between 15 and 34 characters".into(),
        ));
    }
    let bytes = compact.as_bytes();
    if !bytes[0].is_ascii_uppercase() || !bytes[1].is_ascii_uppercase() {
        return Err(MoneriumError::InvalidIban(
            "IBAN must start with a 2-letter ISO country code".into(),
        ));
    }
    if !bytes[2].is_ascii_digit() || !bytes[3].is_ascii_digit() {
        return Err(MoneriumError::InvalidIban(
            "IBAN check digits (positions 3-4) must be numeric".into(),
        ));
    }
    if !bytes[4..].iter().all(|b| b.is_ascii_alphanumeric()) {
        return Err(MoneriumError::InvalidIban(
            "IBAN must contain only ASCII letters and digits".into(),
        ));
    }
    if let Some(expected_len) = expected_sepa_iban_len(&compact[..2])
        && compact.len() != expected_len
    {
        return Err(MoneriumError::InvalidIban(format!(
            "{} IBANs must be exactly {expected_len} characters (got {})",
            &compact[..2],
            compact.len()
        )));
    }
    if iban_mod97(&compact) != 1 {
        return Err(MoneriumError::InvalidIban(
            "IBAN MOD-97 checksum is invalid".into(),
        ));
    }
    Ok(compact)
}

fn expected_sepa_iban_len(country: &str) -> Option<usize> {
    Some(match country {
        "AT" => 20,
        "BE" => 16,
        "CH" => 21,
        "DE" => 22,
        "DK" => 18,
        "EE" => 20,
        "ES" => 24,
        "FI" => 18,
        "FR" => 27,
        "GB" => 22,
        "IE" => 22,
        "IS" => 26,
        "IT" => 27,
        "LI" => 21,
        "LT" => 20,
        "LU" => 20,
        "LV" => 21,
        "NL" => 18,
        "NO" => 15,
        "PL" => 28,
        "PT" => 25,
        "SE" => 24,
        _ => return None,
    })
}

fn iban_mod97(compact_upper: &str) -> u32 {
    let rearranged = format!("{}{}", &compact_upper[4..], &compact_upper[..4]);
    let mut rem: u32 = 0;
    for b in rearranged.bytes() {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else if b.is_ascii_uppercase() {
            let val = u32::from(b - b'A') + 10;
            rem = (rem * 10 + (val / 10)) % 97;
            rem = (rem * 10 + (val % 10)) % 97;
        }
    }
    rem
}

/// Formats an IBAN in human-readable 4-character groups (e.g. `IS42 0033 1000 ...`).
pub fn format_iban_display(iban: &str) -> String {
    let compact: String = iban
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    compact
        .as_bytes()
        .chunks(4)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses a positive EUR decimal string (`"125"`, `"125.5"`, `"125.50"`) into exact integer
/// euro-cents (`u64`), refusing zero, negative, non-numeric, NaN/Inf, or >2 decimal places.
pub fn parse_eur_to_cents(raw: &str) -> Result<u64, MoneriumError> {
    let trimmed = raw.trim().trim_start_matches('€').trim();
    if trimmed.is_empty() || trimmed.starts_with(['+', '-']) {
        return Err(MoneriumError::InvalidAmount(
            "amount must be a positive EUR value (e.g. 25.00)".into(),
        ));
    }
    let (whole_str, frac_str) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    if frac_str.contains('.')
        || (whole_str.is_empty() && frac_str.is_empty())
        || frac_str.len() > 2
        || !whole_str.bytes().all(|b| b.is_ascii_digit())
        || !frac_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(MoneriumError::InvalidAmount(
            "enter a positive EUR amount with at most 2 decimal places".into(),
        ));
    }
    let whole: u64 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse::<u64>().map_err(|_| {
            MoneriumError::InvalidAmount("EUR amount exceeds supported range".into())
        })?
    };
    let frac: u64 = match frac_str.len() {
        0 => 0,
        1 => u64::from(frac_str.as_bytes()[0] - b'0') * 10,
        2 => {
            u64::from(frac_str.as_bytes()[0] - b'0') * 10 + u64::from(frac_str.as_bytes()[1] - b'0')
        }
        _ => unreachable!(),
    };
    let cents = whole
        .checked_mul(100)
        .and_then(|v| v.checked_add(frac))
        .ok_or_else(|| MoneriumError::InvalidAmount("EUR amount overflow".into()))?;
    if cents == 0 {
        return Err(MoneriumError::InvalidAmount(
            "EUR amount must be greater than zero".into(),
        ));
    }
    Ok(cents)
}

/// Formats integer euro-cents as canonical decimal string (`"125.50"`).
pub fn format_eur_decimal(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// Formats integer euro-cents for humans (`"€1,250.50"`).
pub fn format_eur_cents(cents: u64) -> String {
    let whole = (cents / 100).to_string();
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (idx, ch) in whole.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let whole_fmt: String = grouped.chars().rev().collect();
    format!("€{whole_fmt}.{:02}", cents % 100)
}

/// Converts exact EUR cents to EURe 18-decimal atomic integer string (`cents * 10^16`).
pub fn eur_cents_to_atomic_18(cents: u64) -> String {
    let atomic = u128::from(cents).saturating_mul(10_000_000_000_000_000u128);
    atomic.to_string()
}

/// Computes canonical EIP-191 `personal_sign` digest bytes.
pub fn eip191_message_digest_bytes(message: &str) -> [u8; 32] {
    let bytes = message.as_bytes();
    let prefix = format!("\x19Ethereum Signed Message:\n{}", bytes.len());
    let mut preimage = Vec::with_capacity(prefix.len() + bytes.len());
    preimage.extend_from_slice(prefix.as_bytes());
    preimage.extend_from_slice(bytes);
    keccak256(&preimage)
}

/// Computes canonical EIP-191 `personal_sign` digest (`0x` + 64 hex chars).
pub fn eip191_message_digest_hex(message: &str) -> String {
    format!("0x{}", hex::encode(eip191_message_digest_bytes(message)))
}

/// Verifies a 65-byte EIP-191 EOA signature against `expected_address` via secp256k1 ecrecover.
pub fn verify_eoa_eip191_signature(
    expected_address: &str,
    message: &str,
    signature_hex: &str,
) -> Result<String, MoneriumError> {
    let expected = validate_evm_address(expected_address, "address")?;
    let digest = eip191_message_digest_bytes(message);
    let recovered = crate::surplus::recover_eth_signer(&digest, signature_hex.trim())
        .map_err(|e| MoneriumError::InvalidInput(format!("EIP-191 signature invalid: {e}")))?;
    if !recovered.eq_ignore_ascii_case(&expected) {
        return Err(MoneriumError::InvalidInput(format!(
            "EIP-191 signature recovered {recovered}, expected {expected}"
        )));
    }
    Ok(recovered)
}

/// Builds the canonical Monerium v2 `placeOrderMessage` string signed for SEPA redeem orders.
pub fn build_place_order_message(
    amount_cents: u64,
    normalized_iban: &str,
    placed_at: DateTime<Utc>,
) -> Result<String, MoneriumError> {
    if amount_cents == 0 {
        return Err(MoneriumError::InvalidAmount(
            "order amount must be greater than zero".into(),
        ));
    }
    let iban = validate_and_normalize_iban(normalized_iban)?;
    let amt = format_eur_decimal(amount_cents);
    let ts = placed_at.format("%Y-%m-%dT%H:%M:%SZ");
    Ok(format!("Send EUR {amt} to {iban} at {ts}"))
}

/// Builds a canonical EIP-4361 Sign-In with Ethereum (SIWE) challenge bound to Monerium's
/// pinned API origin and the exact target chain ID, plus Monerium's canonical ownership proof.
pub fn build_eip4361_siwe_message(
    env: MoneriumEnvironment,
    chain: MoneriumChain,
    address: &str,
    nonce: &str,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<MoneriumSiweChallenge, MoneriumError> {
    let checksum_addr = validate_evm_address(address, "address")?;
    let clean_nonce = nonce.trim();
    if clean_nonce.len() < 8
        || clean_nonce.len() > 64
        || !clean_nonce.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(MoneriumError::InvalidInput(
            "SIWE nonce must be 8-64 ASCII alphanumeric characters".into(),
        ));
    }
    let chain_id = chain.chain_id(env);
    let domain = env.host().to_string();
    let uri = env.api_base().to_string();
    let issued_str = issued_at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let expires_str = expires_at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let siwe_message = format!(
        "{domain} wants you to sign in with your Ethereum account:\n\
         {checksum_addr}\n\n\
         Link this self-custody wallet to your Monerium {env_label} IBAN profile via Regents Cloak.\n\n\
         URI: {uri}\n\
         Version: 1\n\
         Chain ID: {chain_id}\n\
         Nonce: {clean_nonce}\n\
         Issued At: {issued_str}\n\
         Expiration Time: {expires_str}",
        env_label = env.display_name(),
    );
    let siwe_eip191_digest_hex = eip191_message_digest_hex(&siwe_message);
    let ownership_eip191_digest_hex = eip191_message_digest_hex(MONERIUM_OWNERSHIP_MESSAGE);
    Ok(MoneriumSiweChallenge {
        environment: env,
        chain,
        chain_id,
        address: checksum_addr,
        domain,
        uri,
        nonce: clean_nonce.to_string(),
        issued_at: issued_str,
        expires_at: expires_str,
        siwe_message,
        siwe_eip191_digest_hex,
        ownership_message: MONERIUM_OWNERSHIP_MESSAGE.to_string(),
        ownership_eip191_digest_hex,
    })
}

/// Input parameters for constructing a deterministic ERC-7730 clear-sign preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearSignPreviewInput<'a> {
    pub env: MoneriumEnvironment,
    pub chain: MoneriumChain,
    pub account_kind: MoneriumAccountKind,
    pub source_address: &'a str,
    pub recipient_name: &'a str,
    pub recipient_iban: &'a str,
    pub amount_cents: u64,
    pub memo: Option<&'a str>,
    pub is_first_time_iban: bool,
    pub via_tor: bool,
    pub placed_at: DateTime<Utc>,
}

/// Builds a deterministic ERC-7730 clear-sign preview for an outgoing EURe -> SEPA Instant wire.
pub fn build_clear_sign_preview(
    input: &ClearSignPreviewInput<'_>,
) -> Result<MoneriumClearSignPreview, MoneriumError> {
    let env = input.env;
    let chain = input.chain;
    let account_kind = input.account_kind;
    let source_address = input.source_address;
    let recipient_name = input.recipient_name;
    let recipient_iban = input.recipient_iban;
    let amount_cents = input.amount_cents;
    let memo = input.memo;
    let is_first_time_iban = input.is_first_time_iban;
    let via_tor = input.via_tor;
    let placed_at = input.placed_at;
    let source = validate_evm_address(source_address, "sourceAddress")?;
    let iban = validate_and_normalize_iban(recipient_iban)?;
    let clean_name = recipient_name.trim();
    if clean_name.is_empty() || clean_name.len() > 140 {
        return Err(MoneriumError::InvalidInput(
            "recipient name must be between 1 and 140 characters".into(),
        ));
    }
    let clean_memo = memo
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(140).collect::<String>());
    let place_order_message = build_place_order_message(amount_cents, &iban, placed_at)?;
    let place_order_message_sha256 = sha256_prefixed_jcs(&json!({
        "schema": "cloak.monerium.place_order_message.v1",
        "message": place_order_message,
    }))
    .map_err(|e| MoneriumError::InvalidInput(e.to_string()))?;
    let eip191_digest_hex = eip191_message_digest_hex(&place_order_message);
    let chain_id = chain.chain_id(env);
    let eure_contract = chain.eure_contract_address(env).map(str::to_string);
    let amount_eur_decimal = format_eur_decimal(amount_cents);
    let amount_eur_formatted = format_eur_cents(amount_cents);
    let amount_atomic_18 = eur_cents_to_atomic_18(amount_cents);
    let iban_display = format_iban_display(&iban);

    let mut risks = Vec::new();
    if env.is_production() {
        risks.push(MoneriumRiskFlag {
            code: "production_live_eur".into(),
            severity: MoneriumRiskSeverity::Critical,
            title: "Live Production SEPA transfer".into(),
            detail: format!(
                "Burns {amount_eur_formatted} EURe on {} mainnet and sends a real irreversible SEPA transfer.",
                chain.display_name()
            ),
        });
    }
    if is_first_time_iban {
        risks.push(MoneriumRiskFlag {
            code: "first_time_iban".into(),
            severity: MoneriumRiskSeverity::Caution,
            title: "First transfer to this IBAN".into(),
            detail: format!(
                "Double-check recipient '{clean_name}' and IBAN {iban_display}. SEPA Instant wires cannot be reversed once settled."
            ),
        });
    }
    if amount_cents >= LARGE_SEPA_CAUTION_CENTS {
        risks.push(MoneriumRiskFlag {
            code: "large_sepa_transfer".into(),
            severity: MoneriumRiskSeverity::Caution,
            title: "Large SEPA transfer amount".into(),
            detail: format!(
                "This transfer ({amount_eur_formatted}) exceeds the €2,500.00 review caution threshold."
            ),
        });
    }
    if account_kind == MoneriumAccountKind::SafeV141 {
        risks.push(MoneriumRiskFlag {
            code: "safe_eip1271_multisig".into(),
            severity: MoneriumRiskSeverity::Info,
            title: "Safe v1.4.1 multisig signing".into(),
            detail: "Monerium validates EIP-1271 signatures onchain; remaining Safe signers must confirm before burn executes.".into(),
        });
    }
    if !via_tor {
        risks.push(MoneriumRiskFlag {
            code: "direct_https_transport".into(),
            severity: MoneriumRiskSeverity::Info,
            title: "Direct HTTPS connection".into(),
            detail: concat!(
                "Monerium receives your verified KYC profile and network IP on direct HTTPS. ",
                "Enable Tor in global Connections to hide your IP."
            )
            .into(),
        });
    }

    let mut fields = vec![
        MoneriumClearSignField {
            label: "Environment".into(),
            value: env.display_name().into(),
            monospaced: false,
        },
        MoneriumClearSignField {
            label: "Network".into(),
            value: format!("{} (Chain {chain_id})", chain.display_name()),
            monospaced: false,
        },
        MoneriumClearSignField {
            label: "Signing Account".into(),
            value: format!("{} · {source}", account_kind.display_name()),
            monospaced: true,
        },
        MoneriumClearSignField {
            label: "Amount".into(),
            value: format!("{amount_eur_formatted} ({amount_eur_decimal} EURe)"),
            monospaced: true,
        },
        MoneriumClearSignField {
            label: "Recipient".into(),
            value: clean_name.to_string(),
            monospaced: false,
        },
        MoneriumClearSignField {
            label: "Destination IBAN".into(),
            value: iban_display.clone(),
            monospaced: true,
        },
    ];
    if let Some(ref contract) = eure_contract {
        fields.push(MoneriumClearSignField {
            label: "EURe Contract".into(),
            value: contract.clone(),
            monospaced: true,
        });
    }
    if let Some(ref m) = clean_memo {
        fields.push(MoneriumClearSignField {
            label: "SEPA Reference".into(),
            value: m.clone(),
            monospaced: false,
        });
    }

    let clear_sign_digest_sha256 = sha256_prefixed_jcs(&json!({
        "schema": "erc7730.cloak.monerium.redeem.v1",
        "environment": env.as_str(),
        "chain": chain.api_name(),
        "chainId": chain_id,
        "accountKind": account_kind,
        "sourceAddress": source.to_ascii_lowercase(),
        "recipientName": clean_name,
        "recipientIban": iban,
        "amountCents": amount_cents,
        "memo": clean_memo,
        "placeOrderMessageSha256": place_order_message_sha256,
        "eip191DigestHex": eip191_digest_hex,
    }))
    .map_err(|e| MoneriumError::InvalidInput(e.to_string()))?;

    let requires_risk_ack = env.is_production()
        || risks.iter().any(|r| {
            matches!(
                r.severity,
                MoneriumRiskSeverity::Critical | MoneriumRiskSeverity::Caution
            )
        });

    Ok(MoneriumClearSignPreview {
        schema: "erc7730.cloak.monerium.redeem.v1".into(),
        protocol: "Monerium EURe v2 · SEPA Instant".into(),
        action: if account_kind == MoneriumAccountKind::SafeV141 {
            "Safe v1.4.1 EURe -> SEPA Instant Wire".into()
        } else {
            "Redeem EURe to SEPA Instant IBAN".into()
        },
        summary: format!(
            "Burn {amount_eur_formatted} EURe on {} and wire to {clean_name} ({iban_display})",
            chain.display_name()
        ),
        environment: env,
        chain,
        chain_id,
        account_kind,
        source_address: source,
        eure_contract,
        recipient_name: clean_name.to_string(),
        recipient_iban_normalized: iban,
        recipient_iban_display: iban_display,
        amount_eur_formatted,
        amount_eur_decimal,
        amount_cents,
        amount_atomic_18,
        memo: clean_memo,
        place_order_message,
        place_order_message_sha256,
        eip191_digest_hex,
        clear_sign_digest_sha256,
        requires_production_opt_in: env.is_production(),
        requires_risk_ack,
        fields,
        risks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn iban_validation_checks_mod97_country_lengths_and_formatting() {
        let valid = validate_and_normalize_iban("de89 3704 0044 0532 0130 00").unwrap();
        assert_eq!(valid, "DE89370400440532013000");
        assert_eq!(format_iban_display(&valid), "DE89 3704 0044 0532 0130 00");
        // Valid Iceland IBAN
        assert!(validate_and_normalize_iban("IS140159260076545510730339").is_ok());
        // Bad checksum
        assert!(validate_and_normalize_iban("DE89370400440532013001").is_err());
        // Wrong length for DE (21 instead of 22)
        assert!(validate_and_normalize_iban("DE8937040044053201300").is_err());
        // Invalid characters
        assert!(validate_and_normalize_iban("DE89-3704-0044-0532-0130-$$").is_err());
    }

    #[test]
    fn eur_cents_parser_is_exact_and_rejects_bad_values() {
        assert_eq!(parse_eur_to_cents("10").unwrap(), 1_000);
        assert_eq!(parse_eur_to_cents("10.5").unwrap(), 1_050);
        assert_eq!(parse_eur_to_cents("€125.05").unwrap(), 12_505);
        assert_eq!(format_eur_cents(125_050), "€1,250.50");
        assert_eq!(eur_cents_to_atomic_18(100), "1000000000000000000");
        assert!(parse_eur_to_cents("0").is_err());
        assert!(parse_eur_to_cents("0.00").is_err());
        assert!(parse_eur_to_cents("-5.00").is_err());
        assert!(parse_eur_to_cents("1.234").is_err());
        assert!(parse_eur_to_cents("NaN").is_err());
    }

    #[test]
    fn place_order_message_siwe_and_clear_sign_preview_are_deterministic() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 16, 10, 30, 0).unwrap();
        let msg = build_place_order_message(5_025, "DE89 3704 0044 0532 0130 00", ts).unwrap();
        assert_eq!(
            msg,
            "Send EUR 50.25 to DE89370400440532013000 at 2026-12-16T10:30:00Z"
        );

        let siwe = build_eip4361_siwe_message(
            MoneriumEnvironment::Sandbox,
            MoneriumChain::Gnosis,
            "0x59cfc408d310697f9d3598e1be75b0157a072407",
            "cloaknonce12345",
            ts,
            ts + chrono::Duration::minutes(10),
        )
        .unwrap();
        assert!(
            siwe.siwe_message
                .contains("api.monerium.dev wants you to sign in")
        );
        assert!(siwe.siwe_message.contains("Chain ID: 10200"));
        assert_eq!(siwe.ownership_message, MONERIUM_OWNERSHIP_MESSAGE);

        let preview = build_clear_sign_preview(&ClearSignPreviewInput {
            env: MoneriumEnvironment::Production,
            chain: MoneriumChain::Base,
            account_kind: MoneriumAccountKind::SafeV141,
            source_address: "0x59cfc408d310697f9d3598e1be75b0157a072407",
            recipient_name: "Northwind GmbH",
            recipient_iban: "DE89370400440532013000",
            amount_cents: 300_000,
            memo: Some("Invoice 2026-42"),
            is_first_time_iban: true,
            via_tor: true,
            placed_at: ts,
        })
        .unwrap();
        assert!(preview.requires_production_opt_in);
        assert!(preview.requires_risk_ack);
        assert_eq!(
            preview.eure_contract.as_deref(),
            Some("0xbf6e2966A9C3D99C9E4D069E04f7Bdb9C8aa762C")
        );
        assert!(
            preview
                .risks
                .iter()
                .any(|r| r.code == "production_live_eur")
        );
        assert!(preview.risks.iter().any(|r| r.code == "first_time_iban"));
        assert!(
            preview
                .risks
                .iter()
                .any(|r| r.code == "large_sepa_transfer")
        );
        assert!(
            preview
                .risks
                .iter()
                .any(|r| r.code == "safe_eip1271_multisig")
        );
        assert!(preview.clear_sign_digest_sha256.starts_with("sha256:"));
    }

    #[test]
    fn eoa_eip191_signature_verification_matches_signer_and_rejects_wrong_address() {
        let key_hex = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
        let expected_addr = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
        let other_addr = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";
        let msg = "Send EUR 42.00 to DE89370400440532013000 at 2026-12-16T10:00:00Z";
        let sig = crate::colony_crypto::personal_sign_utf8(key_hex, msg).unwrap();

        let recovered = verify_eoa_eip191_signature(expected_addr, msg, &sig).unwrap();
        assert_eq!(recovered, expected_addr);
        assert!(verify_eoa_eip191_signature(other_addr, msg, &sig).is_err());
        assert!(verify_eoa_eip191_signature(expected_addr, "tampered", &sig).is_err());
    }
}
