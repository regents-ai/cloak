//! Pure-Rust dual-track OpenGradient integration for Regents Cloak:
//! - Track 1 (`opengradient_private`): Confidential OHTTP (RFC 9180/9458 + chunked-OHTTP-08)
//!   via `chat-api.memchat.io` / `chat-api.opengradient.ai` using Developer API Key or CLI-auth
//!   session (no user wallet), with on-chain `TEERegistry` key resolution & local RSA-PSS verification.
//! - Track 2 (`opengradient_verified`): Direct x402 inference to on-chain registered TEEs with
//!   strict X.509 DER TLS certificate pinning, dedicated `WalletKind::OpenGradient` Base `$OPG`
//!   Permit2 payments, `PRIVATE` (default) or `BATCH_HASHED` settlement, and local RSA-PSS verification.

pub mod ohttp;
pub mod registry;
pub mod service;
pub mod verify;
pub mod x402;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{storage::StorageError, surplus::SurplusError, task_grant::CostStatus};

pub const OG_DEFAULT_DEVELOPER_RELAY_ORIGIN: &str = "https://chat-api.memchat.io";
pub const OG_DEVELOPER_OHTTP_PATH: &str = "/api/v1/developer/ohttp";
pub const OG_CHAT_OHTTP_PATH: &str = "/api/v1/chat/ohttp";
pub const OG_DEFAULT_DEVELOPER_RELAY_URL: &str = "https://chat-api.memchat.io/api/v1/developer/ohttp";
pub const OG_ALIAS_RELAY_ORIGIN: &str = "https://chat-api.opengradient.ai";
pub const OG_CLI_AUTH_URL: &str = "https://chat.opengradient.ai/cli-auth";
pub const OG_REGISTRY_RPC_URL: &str = "https://ogevmdevnet.opengradient.ai";
pub const OG_REGISTRY_CHAIN_ID: u64 = 10740;
pub const OG_TEE_REGISTRY_ADDRESS: &str = "0x703cB174AEadB35D611858369B4b1111dC9Abda6";
pub const OG_TEE_TYPE_LLM_PROXY: u8 = 0;
pub const OG_DEFAULT_EXCLUDED_TEE_IDS: &[&str] = &[
    "0x381a4c1d64f4b00791881b58ffaec635ce7a1b2d1af6af49ef1c162282e46edf",
];
pub const OG_BASE_MAINNET_RPC: &str = "https://base-rpc.publicnode.com";
pub const OG_BASE_CHAIN_ID: u64 = 8453;
pub const OG_BASE_NETWORK: &str = "eip155:8453";
pub const OG_BASE_OPG_ADDRESS: &str = "0xFbC2051AE2265686a469421b2C5A2D5462FbF5eB";
pub const OG_X402_PLACEHOLDER_KEY: &str = "0x1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";
pub const OG_AMBIGUOUS_CHARGE_NOTICE: &str = "Result unknown · charge may have occurred.";
pub const OG_UPSTREAM_DISCLOSURE: &str =
    "OHTTP separates your account/IP from your prompt between relay and enclave, but commercial upstream model providers (OpenAI, Anthropic, Google, xAI) still receive plaintext from the proxy enclave.";

#[derive(Debug, Error)]
pub enum OpenGradientError {
    #[error("{0}")]
    ProfileBlocked(String),
    #[error("OpenGradient Private credentials not configured. Add an API key or sign in under Cloud AI → OpenGradient.")]
    NotConfigured,
    #[error("OpenGradient Base wallet not created yet. Create an isolated OpenGradient wallet under Cloud AI → OpenGradient.")]
    WalletMissing,
    #[error("OpenGradient Tor transport required, but no verified Tor SOCKS5 proxy is running ({0}).")]
    TorNotQualified(String),
    #[error("OpenGradient URL rejected by allowlist: {0}")]
    DisallowedUrl(String),
    #[error("OpenGradient TEE registry error: {0}")]
    Registry(String),
    #[error("OpenGradient OHTTP cryptographic error: {0}")]
    Crypto(String),
    #[error("OpenGradient TEE verification failed (plaintext withheld): {0}")]
    VerificationFailed(String),
    #[error("OpenGradient request rejected before dispatch: {0}")]
    UnsupportedRequest(String),
    #[error("OpenGradient relay/gateway returned HTTP {status} ({code}): {message}")]
    Upstream { status: u16, code: String, message: String, retryable: bool },
    #[error("OpenGradient x402 payment rejected: {0}")]
    Payment(String),
    #[error("OpenGradient prior x402 payment is still pending; reconcile before signing another payment ({0}).")]
    PaymentUncertainPending(String),
    #[error("Blocked by Cloak Spend Guardrails: {0}")]
    BudgetRejected(String),
    #[error("OpenGradient Chat session refresh uncertain ({0}); reconnect to avoid replaying rotated tokens.")]
    RefreshUncertain(String),
    #[error("Secret storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("Permit2/EIP-712 error: {0}")]
    Surplus(#[from] SurplusError),
}

impl OpenGradientError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ProfileBlocked(_) => "security_profile_blocked",
            Self::NotConfigured => "opengradient_not_configured",
            Self::WalletMissing => "opengradient_wallet_missing",
            Self::TorNotQualified(_) => "opengradient_tor_not_qualified",
            Self::DisallowedUrl(_) => "opengradient_disallowed_url",
            Self::Registry(_) => "opengradient_registry_error",
            Self::Crypto(_) => "opengradient_crypto_error",
            Self::VerificationFailed(_) => "opengradient_verification_failed",
            Self::UnsupportedRequest(_) => "opengradient_unsupported_request",
            Self::Upstream { .. } => "opengradient_upstream_error",
            Self::Payment(_) => "opengradient_payment_error",
            Self::PaymentUncertainPending(_) => "opengradient_payment_uncertain",
            Self::BudgetRejected(_) => "budget_limit_exceeded",
            Self::RefreshUncertain(_) => "opengradient_refresh_uncertain",
            Self::Storage(_) => "opengradient_storage_error",
            Self::Surplus(_) => "opengradient_permit2_error",
        }
    }

    pub const fn http_status(&self) -> u16 {
        match self {
            Self::ProfileBlocked(_) | Self::DisallowedUrl(_) => 403,
            Self::NotConfigured | Self::RefreshUncertain(_) => 401,
            Self::WalletMissing | Self::Payment(_) | Self::BudgetRejected(_) => 402,
            Self::PaymentUncertainPending(_) => 409,
            Self::UnsupportedRequest(_) => 422,
            Self::TorNotQualified(_) | Self::Registry(_) => 503,
            Self::Crypto(_) | Self::VerificationFailed(_) => 502,
            Self::Upstream { status, .. } => *status,
            Self::Storage(_) | Self::Surplus(_) => 500,
        }
    }

    pub fn is_definite_pre_dispatch(&self) -> bool {
        matches!(
            self,
            Self::ProfileBlocked(_)
                | Self::NotConfigured
                | Self::WalletMissing
                | Self::TorNotQualified(_)
                | Self::DisallowedUrl(_)
                | Self::Registry(_)
                | Self::UnsupportedRequest(_)
                | Self::PaymentUncertainPending(_)
                | Self::BudgetRejected(_)
                | Self::RefreshUncertain(_)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenGradientMode {
    ConfidentialOhttp,
    WalletVerified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenGradientSettlementMode {
    #[default]
    Private,
    BatchHashed,
}

impl OpenGradientSettlementMode {
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::BatchHashed => "batch",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "private" => Some(Self::Private),
            "batch" | "batch_hashed" | "batchhashed" | "batch-hashed" => Some(Self::BatchHashed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenGradientAuthKind {
    None,
    DeveloperApiKey,
    ChatSession,
    RefreshUncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientTeeSummary {
    pub tee_id: String,
    pub endpoint: String,
    pub payment_address: String,
    pub pcr_hash: String,
    pub ohttp_key_id: u8,
    pub has_ohttp: bool,
    pub has_tls_pin: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientModelInfo {
    pub id: String,
    pub name: String,
    pub upstream_provider: String,
    pub context_length: u64,
    pub supports_tools: bool,
    pub supports_structured_outputs: bool,
    pub ohttp_supported: bool,
    pub x402_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientProofReceipt {
    pub operation_id: Uuid,
    pub mode: OpenGradientMode,
    pub model: String,
    pub upstream_provider: String,
    pub tee_id: String,
    pub tee_endpoint: String,
    pub pcr_hash: String,
    pub request_hash: String,
    pub output_hash: String,
    pub timestamp: u64,
    pub signature_b64: String,
    pub verified_locally: bool,
    pub tls_cert_pinned: bool,
    pub relay_saw_plaintext: bool,
    pub enclave_saw_client_ip: bool,
    pub upstream_provider_received_plaintext: bool,
    pub settlement_mode: Option<OpenGradientSettlementMode>,
    pub payment_tx_hash: Option<String>,
    pub processing_hash: Option<String>,
    pub settlement_tx_hash: Option<String>,
    pub settlement_blob_id: Option<String>,
    pub cost_opg_wei: Option<String>,
    pub cost_usd: Option<f64>,
    pub cost_status: CostStatus,
    pub charge_notice: Option<String>,
    pub disclosure: String,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientOpgWalletStatus {
    pub address: Option<String>,
    pub opg_balance_wei: String,
    pub opg_balance_display: String,
    pub permit2_allowance_wei: String,
    pub permit2_allowance_display: String,
    pub eth_balance_wei: String,
    pub has_minimum_gas: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientSuiteStatus {
    pub allowed_in_current_profile: bool,
    pub profile_notice: Option<String>,
    pub auth_kind: OpenGradientAuthKind,
    pub account_email: Option<String>,
    pub relay_url: String,
    pub registry_rpc_url: String,
    pub registry_address: String,
    pub expected_pcr_hash: Option<String>,
    pub settlement_mode: OpenGradientSettlementMode,
    pub send_model_hint: bool,
    pub verify_before_release: bool,
    pub tor_qualified: bool,
    pub wallet_address: Option<String>,
    pub payment_uncertain_pending: bool,
    pub unresolved_operations: usize,
    pub recent_receipts: Vec<OpenGradientProofReceipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientChatResult {
    pub operation_id: Uuid,
    pub body: serde_json::Value,
    pub text: String,
    pub receipt: OpenGradientProofReceipt,
}

pub fn validate_opengradient_relay_url(raw: &str) -> Result<reqwest::Url, OpenGradientError> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("..") || lower.contains("%2e") || lower.contains("%2f") || lower.contains('\\') {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    }
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| OpenGradientError::DisallowedUrl(raw.into()))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    }
    let host = url.host_str().unwrap_or("");
    let host_ok = host == "chat-api.memchat.io" || host == "chat-api.opengradient.ai";
    let path = url.path();
    let path_ok = path == OG_DEVELOPER_OHTTP_PATH || path == OG_CHAT_OHTTP_PATH;
    if host_ok && path_ok { Ok(url) } else { Err(OpenGradientError::DisallowedUrl(raw.into())) }
}

pub fn validate_registry_rpc_url(raw: &str) -> Result<reqwest::Url, OpenGradientError> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| OpenGradientError::DisallowedUrl(raw.into()))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    }
    let host = url.host_str().unwrap_or("");
    if host == "ogevmdevnet.opengradient.ai" || host.ends_with(".opengradient.ai") {
        Ok(url)
    } else {
        Err(OpenGradientError::DisallowedUrl(raw.into()))
    }
}

fn is_disallowed_ipv4(v4: std::net::Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0xc0) == 64;
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || is_cgnat
}

pub fn validate_supabase_url(raw: &str) -> Result<reqwest::Url, OpenGradientError> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| OpenGradientError::DisallowedUrl(raw.into()))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    }
    let Some(host) = url.host_str() else {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    };
    let clean = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if clean.parse::<std::net::IpAddr>().is_ok() {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    }
    let allowed = clean.ends_with(".supabase.co")
        || clean == "opengradient.ai"
        || clean.ends_with(".opengradient.ai")
        || clean == "memchat.io"
        || clean.ends_with(".memchat.io");
    if allowed {
        Ok(url)
    } else {
        Err(OpenGradientError::DisallowedUrl(raw.into()))
    }
}

pub fn validate_tee_endpoint_url(raw: &str) -> Result<reqwest::Url, OpenGradientError> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| OpenGradientError::DisallowedUrl(raw.into()))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(OpenGradientError::DisallowedUrl(raw.into()));
    }
    let Some(host) = url.host_str() else { return Err(OpenGradientError::DisallowedUrl(raw.into())); };
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                if is_disallowed_ipv4(v4) {
                    return Err(OpenGradientError::DisallowedUrl(raw.into()));
                }
            }
            std::net::IpAddr::V6(v6) => {
                if v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
                    || v6.to_ipv4_mapped().is_some_and(is_disallowed_ipv4)
                    || v6.to_ipv4().is_some_and(is_disallowed_ipv4)
                {
                    return Err(OpenGradientError::DisallowedUrl(raw.into()));
                }
            }
        }
    } else {
        let l = clean_host.to_ascii_lowercase();
        if l == "localhost" || l.ends_with(".local") || l.ends_with(".internal") {
            return Err(OpenGradientError::DisallowedUrl(raw.into()));
        }
    }
    Ok(url)
}

pub fn format_wei_18(decimal_wei: &str) -> String {
    let t = decimal_wei.trim().trim_start_matches('0');
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return "0.0000 OPG".into();
    }
    let padded = if t.len() <= 18 { format!("{:0>19}", t) } else { t.to_string() };
    let (whole, frac) = padded.split_at(padded.len() - 18);
    let whole_trimmed = whole.trim_start_matches('0');
    let w = if whole_trimmed.is_empty() { "0" } else { whole_trimmed };
    format!("{w}.{} OPG", &frac[..4])
}

pub fn opg_decimal_to_wei_string(opg_str: &str) -> Result<String, OpenGradientError> {
    let s = opg_str.trim();
    if s.is_empty() || s.starts_with('-') {
        return Err(OpenGradientError::Payment("OPG amount must be a positive decimal number".into()));
    }
    let mut parts = s.split('.');
    let whole = parts.next().unwrap_or("");
    let frac = parts.next().unwrap_or("");
    if parts.next().is_some() || (whole.is_empty() && frac.is_empty())
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
        || frac.len() > 18
    {
        return Err(OpenGradientError::Payment(format!("invalid OPG decimal amount '{opg_str}'")));
    }
    let combined = format!("{whole}{frac:0<18}");
    let trimmed = combined.trim_start_matches('0');
    if trimmed.is_empty() {
        return Err(OpenGradientError::Payment("OPG amount must be greater than zero".into()));
    }
    // Validate fits in uint256
    crate::surplus::parse_decimal_uint256_be(trimmed)?;
    Ok(trimmed.to_string())
}

pub fn curated_opengradient_models() -> Vec<OpenGradientModelInfo> {
    let rows = [
        ("anthropic/claude-haiku-4-5", "Claude Haiku 4.5", "anthropic", 200_000, true, true),
        ("anthropic/claude-sonnet-4-6", "Claude Sonnet 4.6", "anthropic", 200_000, true, true),
        ("anthropic/claude-opus-4-6", "Claude Opus 4.6", "anthropic", 200_000, true, true),
        ("openai/gpt-5", "GPT-5", "openai", 256_000, true, true),
        ("openai/gpt-5-mini", "GPT-5 Mini", "openai", 256_000, true, true),
        ("openai/gpt-5.4", "GPT-5.4", "openai", 256_000, true, true),
        ("openai/o3", "o3", "openai", 200_000, true, true),
        ("google/gemini-2.5-pro", "Gemini 2.5 Pro", "google", 1_000_000, true, true),
        ("google/gemini-2.5-flash", "Gemini 2.5 Flash", "google", 1_000_000, true, true),
        ("x-ai/grok-4", "Grok 4", "x-ai", 256_000, true, true),
    ];
    rows.into_iter()
        .map(|(id, name, prov, ctx, tools, structured)| OpenGradientModelInfo {
            id: id.into(),
            name: name.into(),
            upstream_provider: prov.into(),
            context_length: ctx,
            supports_tools: tools,
            supports_structured_outputs: structured,
            ohttp_supported: true,
            x402_supported: true,
        })
        .collect()
}
