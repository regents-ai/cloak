//! Zama network capability gate, SSRF + pinned-origin endpoint checks, and input validation.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

use crate::integration_kit::{BoundedHttpError, EvmRpcClient, IntegrationHttp, strip_0x};
use crate::regents_work::validate_tor_socks_proxy;
use crate::security_profile::SecurityProfile;
use crate::taskmarket_tempo::TorSocksResolver;

pub const ZAMA_MAINNET_AUDITED: bool = option_env!("CLOAK_ZAMA_MAINNET_AUDITED").is_some();
pub const ZAMA_BLOCKED_TELEMETRY_HEADER_PREFIX: &str = "x-zama-sdk-";
pub const ZAMA_MAX_ENDPOINT_URL_LEN: usize = 2_048;
const MAX_ZAMA_BROKER_BODY_BYTES: usize = 2 * 1024 * 1024;
const ZAMA_BROKER_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaNetwork {
    Sepolia,
    EthereumMainnet,
    PolygonMainnet,
}

impl ZamaNetwork {
    pub const fn chain_id(self) -> u64 {
        match self { Self::Sepolia => 11_155_111, Self::EthereumMainnet => 1, Self::PolygonMainnet => 137 }
    }
    pub const fn as_str(self) -> &'static str {
        match self { Self::Sepolia => "sepolia", Self::EthereumMainnet => "ethereumMainnet", Self::PolygonMainnet => "polygonMainnet" }
    }
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Sepolia => "Sepolia Testnet",
            Self::EthereumMainnet => "Ethereum Mainnet",
            Self::PolygonMainnet => "Polygon Mainnet",
        }
    }
    pub const fn is_mainnet(self) -> bool { !matches!(self, Self::Sepolia) }
    pub const fn requires_relayer_api_key(self) -> bool { self.is_mainnet() }
    pub fn parse(raw: &str) -> Result<Self, ZamaError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sepolia" | "11155111" => Ok(Self::Sepolia),
            "ethereum" | "ethereummainnet" | "ethereum_mainnet" | "mainnet" | "1" => Ok(Self::EthereumMainnet),
            "polygon" | "polygonmainnet" | "polygon_mainnet" | "137" => Ok(Self::PolygonMainnet),
            other => Err(ZamaError::UnsupportedNetwork(other.into())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaEndpointRole {
    ChainRpc,
    FheCoprocessorRpc,
    RelayerApi,
}

impl ZamaEndpointRole {
    pub const fn broker_role(self) -> &'static str {
        match self {
            Self::ChainRpc => "zama_chain_rpc",
            Self::FheCoprocessorRpc => "zama_fhe_rpc",
            Self::RelayerApi => "zama_relayer",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaEgressDecision {
    pub allowed: bool,
    pub use_tor: bool,
    pub code: String,
    pub reason: Option<String>,
    pub identity_privacy_caveat: String,
    pub telemetry_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ZamaError {
    #[error("unsupported Zama network '{0}'")]
    UnsupportedNetwork(String),
    #[error("invalid EVM address for {field}: expected non-zero 0x + 40 hex chars")]
    InvalidAddress { field: &'static str },
    #[error("invalid 32-byte transaction hash for {field}: expected non-zero 0x + 64 hex chars")]
    InvalidTxHash { field: &'static str },
    #[error("invalid positive atomic integer for {field}")]
    InvalidAmount { field: &'static str },
    #[error("disallowed Zama endpoint URL for {role:?}: {reason}")]
    DisallowedEndpointUrl { role: ZamaEndpointRole, reason: String },
    #[error("wrapper contract is unverified or revoked in Zama registry")]
    WrapperRevokedOrInvalid,
    #[error("wildcard decryption grant requires explicit opt-in")]
    WildcardOptInRequired,
    #[error("explicit expiry is required by default")]
    ExpiryRequiredByDefault,
    #[error("duplicate in-flight operation '{0}' — reconcile existing activity first")]
    DuplicateInFlightOperation(String),
    #[error("balance disclosure to agents requires an explicit owner grant")]
    BalanceDisclosureGrantRequired,
    #[error("onchain transaction hash is required before marking {action} active, submitted, or revoked")]
    OnchainTxHashRequired { action: &'static str },
    #[error("approval revalidation failed ({code}): {message}")]
    ApprovalRevalidationFailed { code: String, message: String },
    #[error("journal I/O error: {0}")]
    JournalIo(String),
}

impl ZamaError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedNetwork(_) => "unsupported_network",
            Self::InvalidAddress { .. } => "invalid_address",
            Self::InvalidTxHash { .. } => "invalid_tx_hash",
            Self::InvalidAmount { .. } => "invalid_amount",
            Self::DisallowedEndpointUrl { .. } => "disallowed_endpoint_url",
            Self::WrapperRevokedOrInvalid => "wrapper_revoked_or_invalid",
            Self::WildcardOptInRequired => "wildcard_opt_in_required",
            Self::ExpiryRequiredByDefault => "expiry_required_by_default",
            Self::DuplicateInFlightOperation(_) => "duplicate_in_flight_operation",
            Self::BalanceDisclosureGrantRequired => "balance_disclosure_grant_required",
            Self::OnchainTxHashRequired { .. } => "onchain_tx_hash_required",
            Self::ApprovalRevalidationFailed { .. } => "approval_revalidation_failed",
            Self::JournalIo(_) => "zama_journal_error",
        }
    }
}

/// Evaluates live Zama network eligibility with separate identity-privacy, Mainnet audit-lock,
/// and Tor (`socks5h://` or verified Unix socket — NEVER plain `socks5://`) checks.
pub fn evaluate_zama_egress(
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
    network: ZamaNetwork,
    has_user_relayer_api_key: bool,
) -> ZamaEgressDecision {
    let caveat = concat!(
        "Zama keeps balances and transfer amounts confidential, while addresses and ",
        "transaction activity remain publicly visible onchain."
    );
    let mk = |allowed: bool, use_tor: bool, code: &str, reason: Option<&str>| ZamaEgressDecision {
        allowed, use_tor, code: code.into(), reason: reason.map(str::to_string),
        identity_privacy_caveat: caveat.into(), telemetry_disabled: true,
    };
    if offline_enforced {
        return mk(
            false, false, "offline_session_active",
            Some("Strict Offline Session blocks all Zama RPC, FHE, and relayer traffic."),
        );
    }
    match profile {
        SecurityProfile::LocalOnly => mk(
            false, false, "local_only_profile",
            Some("Local only blocks Zama network access. Switch Connections to All modes."),
        ),
        SecurityProfile::AnonCloud => mk(false, false, "anon_profile_linkable_activity", Some(concat!(
            "Live Zama operations are blocked under Anon only because wallet addresses and ",
            "transaction activity remain public onchain. Switch to All modes to use Zama."
        ))),
        SecurityProfile::PrivateCloud => {
            if network.is_mainnet() && !ZAMA_MAINNET_AUDITED {
                return mk(false, false, "mainnet_not_audited", Some(
                    "Zama Mainnet is compile-locked off in this preview build; Sepolia testnet only until security sign-off.",
                ));
            }
            if network.requires_relayer_api_key() && !has_user_relayer_api_key {
                return mk(false, false, "mainnet_relayer_key_required", Some(
                    "Mainnet Zama relayer access requires a user-provided relayer API key stored in Cloak Keychain (never embedded).",
                ));
            }
            if !prefer_tor { return mk(true, false, "allowed_direct", None); }
            let raw_proxy = tor_socks_proxy.map(str::trim).unwrap_or("");
            if raw_proxy.is_empty() {
                return mk(
                    false, false, "tor_not_running",
                    Some("Tor routing is enabled for Zama, but no verified Tor circuit is running."),
                );
            }
            let is_remote_dns = raw_proxy.to_ascii_lowercase().starts_with("socks5h://") || raw_proxy.starts_with('/');
            if !is_remote_dns || validate_tor_socks_proxy(true, Some(raw_proxy), "invalid_tor_proxy").is_err() {
                return mk(false, false, "invalid_tor_proxy", Some(
                    "Tor proxy must be a loopback socks5h:// URL (remote DNS) or safe Unix socket path; plain socks5:// is refused.",
                ));
            }
            mk(true, true, "allowed_tor", None)
        }
    }
}

pub fn is_blocked_zama_telemetry_header(header_name: &str) -> bool {
    let lower = header_name.trim().to_ascii_lowercase();
    lower.starts_with(ZAMA_BLOCKED_TELEMETRY_HEADER_PREFIX)
        || matches!(lower.as_str(), "host" | "cookie" | "proxy-authorization" | "proxy-connection")
}

fn validate_nonzero_hex(raw: &str, hex_len: usize) -> Option<&str> {
    let t = raw.trim();
    let body = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    (body.len() == hex_len && body.bytes().all(|b| b.is_ascii_hexdigit()) && !body.bytes().all(|b| b == b'0')).then_some(body)
}

pub fn validate_evm_address(raw: &str, field: &'static str) -> Result<String, ZamaError> {
    Ok(format!("0x{}", validate_nonzero_hex(raw, 40).ok_or(ZamaError::InvalidAddress { field })?))
}

/// Validates a non-zero 32-byte EVM transaction hash (`0x` + 64 ASCII hex chars).
pub fn validate_tx_hash(raw: &str, field: &'static str) -> Result<String, ZamaError> {
    Ok(format!("0x{}", validate_nonzero_hex(raw, 64).ok_or(ZamaError::InvalidTxHash { field })?.to_ascii_lowercase()))
}

pub fn validate_positive_atomic_u128(raw: &str, field: &'static str) -> Result<u128, ZamaError> {
    let t = raw.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) { return Err(ZamaError::InvalidAmount { field }); }
    t.parse::<u128>().ok().filter(|&v| v > 0).ok_or(ZamaError::InvalidAmount { field })
}

fn is_non_canonical_numeric_host(host: &str) -> bool {
    let mut labels = host.split('.').peekable();
    labels.peek().is_some() && labels.all(|label| {
        !label.is_empty() && if label.starts_with("0x") || label.starts_with("0X") {
            let b = strip_0x(label);
            !b.is_empty() && b.bytes().all(|c| c.is_ascii_hexdigit())
        } else {
            label.bytes().all(|c| c.is_ascii_digit())
        }
    })
}

/// Validates a Zama endpoint URL against SSRF, scheme downgrades, userinfo smuggling, and private IPs.
pub fn validate_zama_endpoint_url(
    raw_url: &str,
    role: ZamaEndpointRole,
    allow_loopback_http: bool,
) -> Result<String, ZamaError> {
    let trimmed = raw_url.trim();
    let err = |reason: &str| ZamaError::DisallowedEndpointUrl { role, reason: reason.into() };
    if trimmed.is_empty() || trimmed.len() > ZAMA_MAX_ENDPOINT_URL_LEN {
        return Err(err("URL is empty or exceeds 2048 bytes"));
    }
    let parsed = Url::parse(trimmed).map_err(|_| err("URL could not be parsed"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() { return Err(err("URL userinfo is forbidden")); }
    let lower = parsed.host_str().ok_or_else(|| err("URL missing host"))?.to_ascii_lowercase();
    let unbracketed = lower.trim_matches(['[', ']']);
    if unbracketed.contains('%') { return Err(err("IPv6 zone identifiers are forbidden")); }
    if allow_loopback_http && parsed.scheme() == "http" && unbracketed == "127.0.0.1" { return Ok(parsed.to_string()); }
    if parsed.scheme() != "https" { return Err(err("HTTPS is required")); }
    let host = unbracketed.trim_end_matches('.');
    if IntegrationHttp::is_private_or_local_host(host) { return Err(err("local, internal, or non-public host/IP is blocked")); }
    if is_non_canonical_numeric_host(host) { return Err(err("non-canonical numeric IP literal is blocked")); }
    Ok(parsed.to_string())
}

/// Pins a worker broker URL strictly to the host-configured `(scheme, host, port)` for `role`.
pub fn validate_zama_broker_url_for_role(
    raw_url: &str,
    role: ZamaEndpointRole,
    pinned_endpoint_url: &str,
    allow_loopback_http: bool,
) -> Result<String, ZamaError> {
    let valid_req = validate_zama_endpoint_url(raw_url, role, allow_loopback_http)?;
    let valid_pin = validate_zama_endpoint_url(pinned_endpoint_url, role, allow_loopback_http)?;
    let parse = |u: &str, msg: &str| Url::parse(u).map_err(|_| ZamaError::DisallowedEndpointUrl { role, reason: msg.into() });
    let (req_u, pin_u) = (parse(&valid_req, "request URL parse failed")?, parse(&valid_pin, "pinned URL parse failed")?);
    if req_u.scheme() != pin_u.scheme() || req_u.host_str() != pin_u.host_str()
        || req_u.port_or_known_default() != pin_u.port_or_known_default()
    {
        return Err(ZamaError::DisallowedEndpointUrl {
            role, reason: "destination origin does not match pinned endpoint for this role".into(),
        });
    }
    Ok(valid_req)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaBrokerHttpOutcome {
    pub status: u16,
    pub body_base64: String,
    pub sha256_hex: String,
}

#[derive(Debug, Clone)]
pub struct ZamaBrokerHttpRequest<'a> {
    pub role: ZamaEndpointRole,
    pub pinned_endpoint_url: &'a str,
    pub url: &'a str,
    pub method: &'a str,
    pub headers: &'a BTreeMap<String, String>,
    pub body_base64: Option<&'a str>,
    pub relayer_api_key: Option<&'a str>,
    pub via_tor: bool,
}

/// Executes a host-proxied `broker_http` request for Zama RPC / FHE / Relayer traffic.
pub async fn execute_zama_broker_http(
    tor: &TorSocksResolver,
    req: &ZamaBrokerHttpRequest<'_>,
) -> Result<ZamaBrokerHttpOutcome, String> {
    let valid_url = validate_zama_broker_url_for_role(req.url, req.role, req.pinned_endpoint_url, false).map_err(|e| e.to_string())?;
    let http_method = match req.method.trim().to_ascii_uppercase().as_str() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        other => return Err(format!("Unsupported Zama broker method '{other}'.")),
    };
    let client = tor.build_http_client(
        req.via_tor, ZAMA_BROKER_TIMEOUT, Some("RegentsCloak-Zama/0.12"),
        "Private Funds Tor circuit is unavailable for Zama traffic.",
        |e| e, |e| format!("Failed creating Zama HTTP client: {e}"),
    )?;
    let mut builder = client.request(http_method, &valid_url);
    for (k, v) in req.headers {
        let low = k.trim().to_ascii_lowercase();
        if low.is_empty() || is_blocked_zama_telemetry_header(&low) || matches!(low.as_str(), "authorization" | "x-api-key") {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(low.as_bytes()),
            reqwest::header::HeaderValue::from_str(v.trim()),
        ) {
            builder = builder.header(name, val);
        }
    }
    if req.role == ZamaEndpointRole::RelayerApi
        && let Some(key) = req.relayer_api_key.map(str::trim).filter(|k| !k.is_empty())
        && let Ok(val) = reqwest::header::HeaderValue::from_str(key)
    {
        builder = builder.header("x-api-key", val);
    }
    if let Some(b64) = req.body_base64.filter(|s| !s.is_empty()) {
        let body = B64.decode(b64).map_err(|_| "Invalid base64 body in Zama broker_http.".to_owned())?;
        if body.len() > MAX_ZAMA_BROKER_BODY_BYTES { return Err("Zama broker request exceeded 2 MiB limit.".into()); }
        builder = builder.body(body);
    }
    let mut resp = builder.send().await.map_err(|e| format!("Zama broker request failed: {e}"))?;
    let status = resp.status().as_u16();
    if (300..400).contains(&status) { return Err(format!("Refused HTTP {status} redirect in Zama broker.")); }
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_ZAMA_BROKER_BODY_BYTES).await.map_err(|e| match e {
        BoundedHttpError::Oversized => "Zama broker response exceeded 2 MiB limit.".to_string(),
        BoundedHttpError::Transport => "Failed reading Zama broker response.".to_string(),
    })?;
    Ok(ZamaBrokerHttpOutcome { status, body_base64: B64.encode(&bytes), sha256_hex: hex::encode(Sha256::digest(&bytes)) })
}

/// Executes a JSON-RPC call against a pinned Zama chain RPC strictly through `execute_zama_broker_http`.
pub async fn zama_eth_rpc_call(
    tor: &TorSocksResolver,
    rpc_url: &str,
    via_tor: bool,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let payload = serde_json::to_vec(&EvmRpcClient::json_rpc_request(1, method, params))
        .map_err(|e| format!("Failed encoding JSON-RPC: {e}"))?;
    let headers = BTreeMap::from([("content-type".into(), "application/json".into())]);
    let b64 = B64.encode(payload);
    let outcome = execute_zama_broker_http(tor, &ZamaBrokerHttpRequest {
        role: ZamaEndpointRole::ChainRpc, pinned_endpoint_url: rpc_url, url: rpc_url,
        method: "POST", headers: &headers, body_base64: Some(&b64), relayer_api_key: None, via_tor,
    }).await?;
    if !(200..300).contains(&outcome.status) { return Err(format!("Zama RPC returned HTTP {}.", outcome.status)); }
    let raw = B64.decode(&outcome.body_base64).map_err(|_| "Invalid base64 RPC response.".to_owned())?;
    let parsed: Value = serde_json::from_slice(&raw).map_err(|_| "Zama RPC returned invalid JSON.".to_owned())?;
    if let Some(err) = parsed.get("error") {
        return Err(format!("Zama RPC error: {}", err.get("message").and_then(Value::as_str).unwrap_or("unknown RPC error")));
    }
    parsed.get("result").cloned().ok_or_else(|| "Zama RPC response missing result.".to_owned())
}
