//! Cloak payment & inference sender: framed host IPC (`Y`/`R`/`S`/`K`/`L`/`P`/`A`),
//! Tempo MPP sessions, Venice & Surplus streaming HTTP proxies, Base Permit2/EIP-3009,
//! Arc/Circle CCTP V2 & Gateway, and Relay cross-rail bridging — all over Tor (or direct).

use std::collections::BTreeMap;
use std::future::Future;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use alloy::network::ReceiptResponse;
use alloy::primitives::{address, keccak256, Address, Bytes, TxKind, B256, U256};
use alloy::providers::{Provider, ProviderBuilder, RootProvider};
use alloy::rpc::client::ClientBuilder;
use alloy::rpc::types::Filter;
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;
use alloy::sol_types::{Eip712Domain, SolEvent, SolStruct};
use mpp::client::channel_ops::{
    encode_precompile_request_close_call, encode_precompile_withdraw_call,
};
use mpp::client::tempo::charge::tx_builder::{build_tempo_tx, estimate_gas, TempoTxOptions};
use mpp::client::tempo::session::recovery::{read_on_chain_channel_state, OnChainChannelState};
use mpp::client::tempo::session::store::{
    ChannelStore, ChannelStoreError, ChannelStoreResult, StoredChannelEntry,
};
use mpp::client::tempo::signing::{sign_and_encode, TempoSigningMode};
use mpp::client::tempo::TempoClientError;
use mpp::client::{Fetch, HttpError, TempoSessionProvider};
use mpp::protocol::core::{format_authorization, parse_www_authenticate_all_bytes};
use mpp::protocol::methods::tempo::session::{ChannelDescriptor, SettlementRoute};
use mpp::protocol::methods::tempo::{CHAIN_ID, USDC};
use mpp::MppError;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempo_alloy::contracts::precompiles::{ITIP20, TIP20_CHANNEL_RESERVE_ADDRESS};
use tempo_alloy::primitives::transaction::Call;
use tempo_alloy::rpc::TempoTransactionRequest;
use tempo_alloy::TempoNetwork;
use zeroize::{Zeroize, Zeroizing};

pub mod arc;
mod boundless;
pub mod relay;

pub const PORT: u32 = 8020;
pub const AUTH_TOKEN_ENV: &str = "CLOAK_SENDER_AUTH_TOKEN";

const TURN: u8 = b'Y';
const AUTH: u8 = b'H';
const REQUEST: u8 = b'R';
const KEEP: u8 = b'S';
const KEPT: u8 = b'K';
const ANSWER: u8 = b'A';
const HEAD: u8 = b'L';
const PIECE: u8 = b'P';
const MAX_FRAME: usize = 16 << 20;

/// Zeroized 32-byte EVM private key wrapper; deserializes via a zeroized hex string
/// and scrubs key bytes automatically on drop.
pub struct SecretKey(Zeroizing<[u8; 32]>);

impl SecretKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for SecretKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = Zeroizing::new(String::deserialize(d)?);
        let body = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X")).unwrap_or(raw.trim());
        if body.len() != 64 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(serde::de::Error::custom("expected 32-byte hex private key"));
        }
        let mut out = Zeroizing::new([0u8; 32]);
        for (i, chunk) in body.as_bytes().chunks_exact(2).enumerate() {
            let hi = (chunk[0] as char).to_digit(16).ok_or_else(|| serde::de::Error::custom("invalid hex"))? as u8;
            let lo = (chunk[1] as char).to_digit(16).ok_or_else(|| serde::de::Error::custom("invalid hex"))? as u8;
            out[i] = (hi << 4) | lo;
        }
        Ok(Self(out))
    }
}

/// Validates a per-session 256-bit (64-hex-char) IPC auth token and returns its SHA-256 digest.
pub fn parse_session_auth_token(raw: &str) -> Result<[u8; 32], &'static str> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("CLOAK_SENDER_AUTH_TOKEN must be a 64-character hex 256-bit token");
    }
    let mut lower = Zeroizing::new(trimmed.to_ascii_lowercase());
    let digest: [u8; 32] = Sha256::digest(lower.as_bytes()).into();
    lower.zeroize();
    Ok(digest)
}

/// Verifies a candidate auth frame payload against the expected SHA-256 token digest in constant time.
pub fn verify_auth_token_ct(expected_sha256: &[u8; 32], candidate: &[u8]) -> bool {
    let Ok(cand_digest) = std::str::from_utf8(candidate).map_err(|_| "").and_then(parse_session_auth_token) else {
        return false;
    };
    expected_sha256.iter().zip(cand_digest.iter()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

const CLOSE_GRACE: u64 = 900;
const REQUEST_LIMIT: Duration = Duration::from_secs(180);
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
const RPC_LIMIT: Duration = Duration::from_secs(25);
const PROVIDER_PROBE_LIMIT: Duration = Duration::from_secs(10);
const DEPOSIT: u128 = 1_000_000;
const BOUNDLESS_USER_AGENT: &str = "Cloak";

const VENICE_HEADERS: [&str; 4] = ["authorization", "sign-in-with-x", "payment-signature", "content-type"];
const SURPLUS_HEADERS: [&str; 9] = [
    "authorization", "content-type", "accept", "payment-signature",
    "x-si-require", "x-si-route-objective", "x-si-route-tolerance-pct", "x-si-support-hint", "x-min-discount",
];

struct ProviderProxySpec {
    id: &'static str,
    origin: &'static str,
    label: &'static str,
    headers: &'static [&'static str],
    paths: &'static [&'static str],
}

const PROVIDER_PROXY_SPECS: &[ProviderProxySpec] = &[
    ProviderProxySpec {
        id: "prime_inference", origin: "https://api.pinference.ai", label: "Prime Inference's",
        headers: &["authorization", "content-type", "accept", "x-prime-team-id"],
        paths: &["/api/v1/models", "/api/v1/chat/completions"],
    },
    ProviderProxySpec {
        id: "openrouter", origin: "https://openrouter.ai", label: "OpenRouter's",
        headers: &["authorization", "content-type", "accept", "http-referer", "x-title"],
        paths: &["/api/v1/models", "/api/v1/providers", "/api/v1/chat/completions", "/api/v1/key", "/api/v1/auth/keys", "/api/v1/generation"],
    },
    ProviderProxySpec {
        id: "engy", origin: "https://api.engy.ai", label: "Engy's",
        headers: &["authorization", "content-type", "accept", "x-engy-region", "x-engy-zdr", "x-engy-proof"],
        paths: &["/v1/models", "/v1/chat/completions"],
    },
    ProviderProxySpec {
        id: "deepinfra", origin: "https://api.deepinfra.com", label: "DeepInfra's",
        headers: &["authorization", "content-type", "accept"],
        paths: &["/v1/openai/models", "/v1/openai/chat/completions"],
    },
    ProviderProxySpec {
        id: "akashml", origin: "https://api.akashml.com", label: "AkashML's",
        headers: &["authorization", "content-type", "accept"],
        paths: &["/v1/models", "/v1/chat/completions"],
    },
    ProviderProxySpec {
        id: "chutes", origin: "https://llm.chutes.ai", label: "Chutes'",
        headers: &["authorization", "content-type", "accept", "x-chutes-instance-id", "x-chutes-nonce"],
        paths: &["/v1/models", "/v1/chat/completions", "/v1/e2ee/"],
    },
];
const VENICE_SIGN_IN: &str = "api.venice.ai wants you to sign in with your Ethereum account:\n";
const BASE_USDC: Address = address!("833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
const BASE_VVV: Address = address!("acfE6019Ed1A7Dc6f7B508C02d1b04ec88cC21bf");
const BASE_SVVV: Address = address!("321b7ff75154472B18EDb199033fF4D116F340Ff");
const BASE_DIEM: Address = address!("F4d97F2da56e8c3098f3a8D538DB630A2606a024");
const BASE_CHAIN: u64 = 8453;
const PERMIT2_ADDRESS: Address = address!("000000000022D473030F116dDEE9F6B43aC78BA3");
const X402_UPTO_PERMIT2_PROXY: Address = address!("4020A4f3b7b90ccA423B9fabCc0CE57C6C240002");
const SURPLUS_PERMIT2_MAX_APPROVAL_MICROS: u128 = 1_000_000_000_000;
const BASE_PERMIT2_MIN_GAS_WEI: u128 = 10_000_000_000_000;
/// Tempo T14 configurable-account precompile (`TIP-1107` / `TIP-1113`).
pub const TEMPO_CONFIGURABLE_ACCOUNT_PRECOMPILE: Address =
    address!("AACC000000000000000000000000000000000000");
/// 4-byte selector for `error RootKeyRetired(address)` (`keccak256("RootKeyRetired(address)")[0..4]`).
const ROOT_KEY_RETIRED_SELECTOR: &str = "5eb7b977";
const TEMPO_CONFIG_LOG_WINDOW_BLOCKS: u64 = 250_000;
const TEMPO_CONFIG_LOG_CHUNK_BLOCKS: u64 = 50_000;
const TEMPO_RPC_URL: &str = "https://tempo.drpc.org";
const TEMPO_RPC_FALLBACK: &str = "https://tempo-mainnet.drpc.org";
const BASE_RPC_URL: &str = "https://base.drpc.org";
const BASE_RPC_FALLBACKS: [&str; 4] = [
    BASE_RPC_URL,
    "https://base.public.blockpi.network/v1/rpc/public",
    "https://1rpc.io/base",
    "https://mainnet.base.org",
];

static OFFLINE_TLS_ROOTS: LazyLock<Arc<rustls::RootCertStore>> = LazyLock::new(|| {
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned());
    Arc::new(roots)
});

/// Strictly offline rustls client config using bundled WebPKI roots with TLS
/// session resumption disabled — prevents OS `trustd`/CryptoAPI AIA/OCSP
/// clearnet leaks and cross-circuit TLS ticket linkage over Tor.
pub fn offline_tls_config() -> Result<rustls::ClientConfig, Stop> {
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)
        .map_err(|e| Stop::failed(format!("offline TLS versions: {e}")))?
        .with_root_certificates(Arc::clone(&OFFLINE_TLS_ROOTS))
        .with_no_client_auth();
    tls.resumption = rustls::client::Resumption::disabled();
    Ok(tls)
}

#[derive(Clone)]
pub struct Network {
    pub provider: String,
    pub rpc: String,
    pub venice: String,
    pub surplus: String,
    pub base: String,
    pub tor: Option<SocketAddr>,
}

impl Network {
    pub fn live() -> Self {
        Self {
            provider: "https://api.inference.boundless.network/mpp".into(),
            rpc: TEMPO_RPC_URL.into(),
            venice: "https://api.venice.ai".into(),
            surplus: "https://api.surplusintelligence.ai".into(),
            base: BASE_RPC_URL.into(),
            tor: Some(SocketAddr::from(([127, 0, 0, 1], 9050))),
        }
    }

    pub fn direct() -> Self { Self { tor: None, ..Self::live() } }
    fn chat(&self) -> String { format!("{}/v1/chat/completions", self.provider) }

    fn client_builder(&self, id: &str, connect: Duration, timeout: Duration, ua: Option<&str>) -> Result<reqwest::ClientBuilder, Stop> {
        let mut b = reqwest::Client::builder()
            .tls_backend_preconfigured(offline_tls_config()?)
            .no_proxy()
            .referer(false)
            .pool_max_idle_per_host(0)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect)
            .timeout(timeout);
        if let Some(ua) = ua { b = b.user_agent(ua); }
        if let Some(tor) = self.tor {
            b = b.proxy(reqwest::Proxy::all(format!("socks5h://{id}:cloak@{tor}"))?);
        }
        Ok(b)
    }

    fn build_client(&self, id: &str, connect: Duration, timeout: Duration, ua: Option<&str>) -> Result<reqwest::Client, Stop> {
        Ok(self.client_builder(id, connect, timeout, ua)?.build()?)
    }

    pub(crate) fn client(&self, id: &str) -> Result<reqwest::Client, Stop> {
        self.build_client(id, CONNECT_LIMIT, REQUEST_LIMIT, None)
    }
    fn boundless_client(&self, id: &str, attribute_cloak: bool) -> Result<reqwest::Client, Stop> {
        self.build_client(id, CONNECT_LIMIT, REQUEST_LIMIT, attribute_cloak.then_some(BOUNDLESS_USER_AGENT))
    }
    pub(crate) fn rpc_client(&self, id: &str) -> Result<reqwest::Client, Stop> {
        self.build_client(id, CONNECT_LIMIT, RPC_LIMIT, None)
    }
    fn probe_client(&self, id: &str) -> Result<reqwest::Client, Stop> {
        self.build_client(id, PROVIDER_PROBE_LIMIT, PROVIDER_PROBE_LIMIT, None)
    }

    fn rpc(&self, client: &reqwest::Client) -> Result<RootProvider<TempoNetwork>, Stop> {
        let url = self.rpc.parse().map_err(|e| Stop::failed(format!("RPC address: {e}")))?;
        Ok(ProviderBuilder::<_, _, TempoNetwork>::default()
            .connect_client(ClientBuilder::default().http_with_client(client.clone(), url)))
    }

    fn session(
        &self, signer: PrivateKeySigner, client: &reqwest::Client, rpc: &reqwest::Client, keep: Arc<dyn ChannelStore>,
    ) -> Result<TempoSessionProvider, Stop> {
        let origin = self.provider.parse().map_err(|e| Stop::failed(format!("provider address: {e}")))?;
        Ok(TempoSessionProvider::new(signer, &self.rpc)?
            .with_http_client(rpc.clone())
            .with_hint_client(client.clone())
            .with_currencies([USDC])
            .with_fee_token(usdc())
            .with_default_deposit(DEPOSIT)
            .with_channel_store(keep)
            .with_origin(&origin)?)
    }
}

pub(crate) fn usdc() -> Address { USDC.parse().expect("the toolkit's USDC.e address") }
pub(crate) fn fresh() -> String { hex(B256::random().as_slice()) }
pub(crate) fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn is_identity(id: &str) -> bool { id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) }

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Create,
    Wallet { address: Address, deposit: Option<Deposit> },
    Models,
    #[serde(alias = "send_with_budget")]
    Send(Send),
    Close { key: SecretKey, deposit: Deposit, model: String },
    Withdraw { key: SecretKey, deposit: Deposit },
    Venice(Venice),
    VeniceSign { key: SecretKey, message: String },
    VeniceTyped { key: SecretKey, typed: String },
    VeniceFunds { address: Address },
    VeniceTokens { address: Address },
    Surplus(Surplus),
    ProviderProxy {
        provider: String,
        #[serde(flatten)]
        proxy: HttpProxy,
    },
    BoundlessRead { network: String, query: boundless::Query },
    SurplusPermit2Status { address: Address },
    SurplusPaymentNonceStatus { address: Address, scheme: String, nonce: String },
    SurplusPermit2Approve { key: SecretKey, amount: Amount },
    SurplusPermit2Typed { key: SecretKey, typed: String },
    ArcStatus { address: Address },
    ArcTransfer { key: SecretKey, to: Address, amount: Amount },
    CircleCctpBurn {
        key: SecretKey,
        #[serde(rename = "sourceDomain")] source_domain: u32,
        #[serde(rename = "destinationDomain")] destination_domain: u32,
        recipient: Address,
        amount: Amount,
        #[serde(rename = "maxFee")] max_fee: Amount,
        #[serde(rename = "minFinalityThreshold")] min_finality_threshold: u32,
    },
    CircleCctpAttestation {
        #[serde(rename = "sourceDomain")] source_domain: u32,
        #[serde(rename = "txHash")] tx_hash: B256,
    },
    CircleCctpMint {
        key: SecretKey,
        #[serde(rename = "destinationDomain")] destination_domain: u32,
        message: Bytes,
        attestation: Bytes,
    },
    CircleGatewayDeposit {
        key: SecretKey,
        #[serde(rename = "sourceDomain")] source_domain: u32,
        amount: Amount,
    },
    CircleGatewayTransfer {
        key: SecretKey,
        #[serde(rename = "sourceDomain")] source_domain: u32,
        #[serde(rename = "destinationDomain")] destination_domain: u32,
        recipient: Address,
        amount: Amount,
        #[serde(rename = "maxFee")] max_fee: Amount,
        #[serde(rename = "enableForwarder", default)] enable_forwarder: bool,
        #[serde(rename = "executeMint", default)] execute_mint: bool,
    },
    CircleGatewayEstimate {
        #[serde(rename = "sourceDomain")] source_domain: u32,
        #[serde(rename = "destinationDomain")] destination_domain: u32,
        depositor: Address,
        recipient: Address,
        amount: Amount,
        #[serde(rename = "maxFee")] max_fee: Amount,
        #[serde(rename = "enableForwarder", default)] enable_forwarder: bool,
    },
    CircleGatewayStatus { #[serde(rename = "transferId")] transfer_id: String },
    RelayQuote {
        #[serde(rename = "originChainId")] origin_chain_id: u64,
        #[serde(rename = "destinationChainId")] destination_chain_id: u64,
        user: Address,
        recipient: Address,
        #[serde(rename = "amountAtomic")] amount_atomic: String,
    },
    RelayStatus { #[serde(rename = "requestId")] request_id: String },
    RelayArcDeposit { key: SecretKey, to: Address, amount: Amount },
    RelayTempoDeposit { key: SecretKey, to: Address, amount: Amount },
    RelayBasePermit {
        key: SecretKey,
        #[serde(rename = "requestId")] request_id: String,
        #[serde(rename = "permitApi")] permit_api: String,
        to: Address,
        amount: Amount,
        #[serde(rename = "validAfter")] valid_after: u64,
        #[serde(rename = "validBefore")] valid_before: u64,
        nonce: B256,
    },
}

impl Request {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Wallet { .. } => "wallet",
            Self::Models => "models",
            Self::Send(_) => "send",
            Self::Close { .. } => "close",
            Self::Withdraw { .. } => "withdraw",
            Self::Venice(_) => "venice",
            Self::VeniceSign { .. } => "venice_sign",
            Self::VeniceTyped { .. } => "venice_typed",
            Self::VeniceFunds { .. } => "venice_funds",
            Self::VeniceTokens { .. } => "venice_tokens",
            Self::Surplus(_) => "surplus",
            Self::ProviderProxy { .. } => "provider_proxy",
            Self::BoundlessRead { .. } => "boundless_read",
            Self::SurplusPermit2Status { .. } => "surplus_permit2_status",
            Self::SurplusPaymentNonceStatus { .. } => "surplus_payment_nonce_status",
            Self::SurplusPermit2Approve { .. } => "surplus_permit2_approve",
            Self::SurplusPermit2Typed { .. } => "surplus_permit2_typed",
            Self::ArcStatus { .. } => "arc_status",
            Self::ArcTransfer { .. } => "arc_transfer",
            Self::CircleCctpBurn { .. } => "circle_cctp_burn",
            Self::CircleCctpAttestation { .. } => "circle_cctp_attestation",
            Self::CircleCctpMint { .. } => "circle_cctp_mint",
            Self::CircleGatewayDeposit { .. } => "circle_gateway_deposit",
            Self::CircleGatewayTransfer { .. } => "circle_gateway_transfer",
            Self::CircleGatewayEstimate { .. } => "circle_gateway_estimate",
            Self::CircleGatewayStatus { .. } => "circle_gateway_status",
            Self::RelayQuote { .. } => "relay_quote",
            Self::RelayStatus { .. } => "relay_status",
            Self::RelayArcDeposit { .. } => "relay_arc_deposit",
            Self::RelayTempoDeposit { .. } => "relay_tempo_deposit",
            Self::RelayBasePermit { .. } => "relay_base_permit",
        }
    }
}

#[derive(Deserialize)]
pub struct HttpProxy {
    identity: String,
    method: VeniceMethod,
    url: String,
    headers: BTreeMap<String, String>,
    body: Option<String>,
}
pub type Venice = HttpProxy;
pub type Surplus = HttpProxy;

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum VeniceMethod { Get, Post }

alloy::sol! {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TransferWithAuthorization {
        address from; address to; uint256 value; uint256 validAfter; uint256 validBefore; bytes32 nonce;
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TokenPermissions { address token; uint256 amount; }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Witness { address to; address facilitator; uint256 validAfter; }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PermitWitnessTransferFrom {
        TokenPermissions permitted; address spender; uint256 nonce; uint256 deadline; Witness witness;
    }
    #[sol(rpc)]
    interface IERC20 {
        event Transfer(address indexed from, address indexed to, uint256 value);
        event AuthorizationUsed(address indexed authorizer, bytes32 indexed nonce);
        function balanceOf(address owner) external view returns (uint256);
        function allowance(address owner, address spender) external view returns (uint256);
        function approve(address spender, uint256 value) external returns (bool);
        function transfer(address to, uint256 value) external returns (bool);
        function authorizationState(address authorizer, bytes32 nonce) external view returns (bool);
    }
    #[sol(rpc)]
    interface IPermit2 {
        function nonceBitmap(address owner, uint256 wordPos) external view returns (uint256);
    }
    #[sol(rpc)]
    interface IConfigurableAccount {
        struct ConfigurableAccountOwner {
            address owner;
            uint8 weight;
        }
        function getConfigCommitment(address account) external view returns (bytes32 commitment);
        event AccountUpgraded(
            address indexed account,
            bytes32 indexed commitment,
            bytes32 salt,
            uint8 threshold,
            ConfigurableAccountOwner[] owners
        );
        event ConfigurableAccountConfigUpdated(
            address indexed account,
            bytes32 salt,
            uint64 version,
            uint8 threshold,
            ConfigurableAccountOwner[] owners
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TempoAccountOwnerSnapshot {
    pub owner: Address,
    pub weight: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TempoAccountConfigSnapshot {
    pub commitment: B256,
    pub root_key_retired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owners: Option<Vec<TempoAccountOwnerSnapshot>>,
}

/// Computes the exact `TIP-1107` configuration commitment stored in Tempo's account trie.
pub fn compute_tempo_config_commitment(salt: B256, version: u64, threshold: u8, owners: &[(Address, u8)]) -> B256 {
    let mut buf = Vec::with_capacity(33 + 32 + 8 + 2 + owners.len() * 21);
    buf.extend_from_slice(b"tempo:configurable-account:config");
    buf.extend_from_slice(salt.as_slice());
    buf.extend_from_slice(&version.to_be_bytes());
    buf.push(threshold);
    buf.push(u8::try_from(owners.len()).unwrap_or(u8::MAX));
    for &(owner, weight) in owners {
        buf.extend_from_slice(owner.as_slice());
        buf.push(weight);
    }
    keccak256(buf)
}

/// Recognizes Tempo T14 `RootKeyRetired(address)` errors across RPC text and 4-byte revert selectors.
pub fn is_root_key_retired_error(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("rootkeyretired") || lower.contains("root key retired") || lower.contains(ROOT_KEY_RETIRED_SELECTOR)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Permit2Typed { types: Value, primary_type: String, domain: Permit2Domain, message: PermitWitnessTransferFrom }
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Permit2Domain { name: String, chain_id: u64, verifying_contract: Address }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Typed { types: Value, primary_type: String, domain: TypedDomain, message: TransferWithAuthorization }
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TypedDomain { name: String, version: String, chain_id: u64, verifying_contract: Address }

#[derive(Deserialize)]
pub struct Send {
    maximum_micro_usd: Option<u64>,
    key: SecretKey,
    deposit: Option<Deposit>,
    body: String,
    identity: String,
    #[serde(default)]
    attribute_cloak: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Amount(pub u128);
impl Serialize for Amount {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.collect_str(&self.0) }
}
impl<'de> Deserialize<'de> for Amount {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map(Amount).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deposit {
    key: String,
    channel_id: B256,
    cumulative_amount: Amount,
    deposit: Amount,
    descriptor: ChannelDescriptor,
    #[serde(skip_serializing_if = "Option::is_none")] settlement_route: Option<SettlementRoute>,
    escrow: Address,
    chain_id: u64,
    opened: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pending_open: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] close_requested_at: Option<u64>,
}

impl Deposit {
    fn new(key: &str, e: &StoredChannelEntry) -> Self {
        Self {
            key: key.to_owned(), channel_id: e.channel_id, cumulative_amount: Amount(e.cumulative_amount),
            deposit: Amount(e.deposit), descriptor: e.descriptor.clone(), settlement_route: e.settlement_route.clone(),
            escrow: e.escrow, chain_id: e.chain_id, opened: e.opened, pending_open: e.pending_open.clone(), origin: e.origin.clone(),
            close_requested_at: None,
        }
    }
    fn entry(&self) -> StoredChannelEntry {
        StoredChannelEntry {
            channel_id: self.channel_id, cumulative_amount: self.cumulative_amount.0, deposit: self.deposit.0,
            descriptor: self.descriptor.clone(), settlement_route: self.settlement_route.clone(), escrow: self.escrow,
            chain_id: self.chain_id, opened: self.opened, pending_open: self.pending_open.clone(), origin: self.origin.clone(),
        }
    }
    fn usable(&self) -> bool {
        self.opened
            && self.pending_open.is_none()
            && self.close_requested_at.is_none_or(|ts| ts == 0)
            && self.deposit > self.cumulative_amount
    }
}

#[derive(Debug, Serialize)]
pub struct Stop { code: Code, detail: String }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code { NoFunds, WalletRefused, RootKeyRetired, ModelUnavailable, TorDown, TorExitBlocked, Failed }

impl Stop {
    pub(crate) fn new(code: Code, detail: impl Into<String>) -> Self { Self { code, detail: detail.into() } }
    pub(crate) fn failed(detail: impl Into<String>) -> Self { Self::new(Code::Failed, detail) }
    pub fn code(&self) -> Code { self.code }
    fn from_transport(err: &(dyn std::error::Error + 'static)) -> Self {
        let detail = err.to_string();
        let code = if is_root_key_retired_error(&detail) {
            Code::RootKeyRetired
        } else if unreachable(err) {
            Code::TorDown
        } else {
            Code::Failed
        };
        Self::new(code, detail)
    }
    fn venice(error: reqwest::Error) -> Self {
        let stripped = error.without_url();
        let code = if has_reqwest(Some(&stripped), reqwest::Error::is_connect) { Code::TorDown } else { Code::Failed };
        Self::new(code, stripped.to_string())
    }
}

fn has_reqwest(mut next: Option<&(dyn std::error::Error + 'static)>, pred: fn(&reqwest::Error) -> bool) -> bool {
    while let Some(err) = next {
        if err.downcast_ref::<reqwest::Error>().is_some_and(pred) { return true; }
        next = err.source();
    }
    false
}
fn unreachable(error: &(dyn std::error::Error + 'static)) -> bool {
    has_reqwest(Some(error), |e| e.is_connect() || e.is_timeout())
}

impl From<reqwest::Error> for Stop { fn from(e: reqwest::Error) -> Self { Self::from_transport(&e) } }
impl From<alloy::transports::TransportError> for Stop { fn from(e: alloy::transports::TransportError) -> Self { Self::from_transport(&e) } }
impl From<alloy::contract::Error> for Stop { fn from(e: alloy::contract::Error) -> Self { Self::from_transport(&e) } }

impl From<MppError> for Stop {
    fn from(error: MppError) -> Self {
        let detail = error.to_string();
        let code = if is_root_key_retired_error(&detail) {
            Code::RootKeyRetired
        } else {
            match &error {
                MppError::InsufficientBalance(_) | MppError::Tempo(TempoClientError::InsufficientBalance { .. }) => Code::NoFunds,
                MppError::PaymentRequired { .. } | MppError::VerificationFailed(_) | MppError::PaymentActionRequired(_) => Code::WalletRefused,
                _ if unreachable(&error) => Code::TorDown,
                _ => Code::Failed,
            }
        };
        Self::new(code, detail)
    }
}
impl From<HttpError> for Stop {
    fn from(error: HttpError) -> Self {
        match error { HttpError::Payment(e) => e.into(), HttpError::Request(e) => e.into(), e => Self::failed(e.to_string()) }
    }
}

pub struct Frames<S> { stream: S }
impl<S: Read + Write> Frames<S> {
    pub fn new(stream: S) -> Self { Self { stream } }

    pub fn read(&mut self) -> io::Result<Option<(u8, Vec<u8>)>> {
        let mut head = [0; 5];
        match self.stream.read_exact(&mut head) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            r => r?,
        }
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        if len > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
        }
        let mut payload = vec![0; len];
        self.stream.read_exact(&mut payload)?;
        Ok(Some((head[0], payload)))
    }

    pub fn write(&mut self, kind: u8, payload: &[u8]) -> io::Result<()> {
        let len = u32::try_from(payload.len()).ok().filter(|&l| l as usize <= MAX_FRAME)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
        let mut frame = Vec::with_capacity(5 + payload.len());
        frame.push(kind);
        frame.extend(len.to_be_bytes());
        frame.extend(payload);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }
}

pub fn serve<S: Read + Write + std::marker::Send + 'static>(
    runtime: &tokio::runtime::Runtime, network: &Network, stream: S,
) -> io::Result<(&'static str, &'static str)> {
    serve_with_auth(runtime, network, stream, None)
}

pub fn serve_authenticated<S: Read + Write + std::marker::Send + 'static>(
    runtime: &tokio::runtime::Runtime, network: &Network, stream: S, expected_auth_sha256: &[u8; 32],
) -> io::Result<(&'static str, &'static str)> {
    serve_with_auth(runtime, network, stream, Some(expected_auth_sha256))
}

fn serve_with_auth<S: Read + Write + std::marker::Send + 'static>(
    runtime: &tokio::runtime::Runtime, network: &Network, stream: S, expected_auth_sha256: Option<&[u8; 32]>,
) -> io::Result<(&'static str, &'static str)> {
    let frames = Arc::new(Mutex::new(Frames::new(stream)));
    frames.lock().unwrap().write(TURN, &[])?;
    if let Some(expected_hash) = expected_auth_sha256 {
        let auth_bytes = match frames.lock().unwrap().read()? {
            Some((AUTH, payload)) => Zeroizing::new(payload),
            _ => return Err(io::Error::new(io::ErrorKind::PermissionDenied, "missing sender auth frame")),
        };
        let authed = verify_auth_token_ct(expected_hash, &auth_bytes);
        drop(auth_bytes);
        if !authed {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "invalid sender auth token"));
        }
    }
    let req_bytes = match frames.lock().unwrap().read()? {
        Some((REQUEST, payload)) => Zeroizing::new(payload),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "expected a request")),
    };
    let parsed = serde_json::from_slice::<Request>(&req_bytes);
    // Zeroize raw request frame (which may carry a hex EVM private key) immediately after parsing.
    drop(req_bytes);
    let (name, result) = match parsed {
        Ok(req) => (req.name(), runtime.block_on(run(network, req, frames.clone()))),
        Err(e) => ("unreadable", Err(Stop::failed(format!("unreadable request at line {} column {}", e.line(), e.column())))),
    };
    let (outcome, reply) = match result {
        Ok(v) => ("ok", json!({ "ok": v })),
        Err(s) => (code_name(s.code), json!({ "stop": s })),
    };
    let reply_bytes = Zeroizing::new(serde_json::to_vec(&reply)?);
    frames.lock().unwrap().write(ANSWER, &reply_bytes)?;
    drop(reply_bytes);
    Ok((name, outcome))
}

fn code_name(code: Code) -> &'static str {
    match code {
        Code::NoFunds => "no_funds", Code::WalletRefused => "wallet_refused",
        Code::RootKeyRetired => "root_key_retired",
        Code::ModelUnavailable => "model_unavailable", Code::TorDown => "tor_down",
        Code::TorExitBlocked => "tor_exit_blocked", Code::Failed => "failed",
    }
}

async fn run<S: Read + Write + std::marker::Send + 'static>(
    network: &Network, request: Request, frames: Arc<Mutex<Frames<S>>>,
) -> Result<Value, Stop> {
    match request {
        Request::Create => {
            let s = PrivateKeySigner::random();
            Ok(json!({ "key": s.to_bytes(), "address": s.address() }))
        }
        Request::Wallet { address, deposit } => wallet(network, address, deposit).await,
        Request::Models => Ok(json!({ "models": listed(&network.client(&fresh())?, network).await? })),
        Request::Send(s) => { let keep = Keep::new(s.deposit.clone(), frames); s.run(network, keep).await }
        Request::Close { key, deposit, model } => close(network, &key, deposit, &model, frames).await,
        Request::Withdraw { key, deposit } => withdraw(network, &key, deposit).await,
        Request::Venice(req) => req.run_proxy(network, frames, &network.venice, "Venice's", &VENICE_HEADERS, |_, p| p.starts_with("/api/v1/")).await,
        Request::Surplus(req) => req.run_proxy(network, frames, &network.surplus, "Surplus Intelligence's", &SURPLUS_HEADERS, is_allowed_surplus_path).await,
        Request::ProviderProxy { provider, proxy } if provider == "boundless_x402" => {
            boundless::send(network, proxy, frames).await
        }
        Request::ProviderProxy { provider, proxy } => {
            let spec = PROVIDER_PROXY_SPECS.iter().find(|s| s.id == provider)
                .ok_or_else(|| Stop::failed("unknown provider proxy target"))?;
            proxy.run_proxy(network, frames, spec.origin, spec.label, spec.headers, |raw, path| {
                let lower = raw.to_ascii_lowercase();
                !lower.contains("..") && !lower.contains("%2e") && !lower.contains("%2f") && !lower.contains('\\')
                    && spec.paths.iter().any(|p| path == *p || path.starts_with(p))
            }).await
        }
        Request::BoundlessRead { network: chain, query } => query.run(network, &chain).await,
        Request::SurplusPermit2Status { address } => surplus_permit2_status(network, address).await,
        Request::SurplusPaymentNonceStatus { address, scheme, nonce } => surplus_payment_nonce_status(network, address, &scheme, &nonce).await,
        Request::SurplusPermit2Approve { key, amount } => surplus_permit2_approve(network, &key, amount).await,
        Request::SurplusPermit2Typed { key, typed } => {
            let t = serde_json::from_str::<Permit2Typed>(&typed).ok().filter(Permit2Typed::is_surplus_permit2_upto_on_base)
                .ok_or_else(|| Stop::failed("the typed data is not a Surplus x402 upto Permit2 USDC authorization on Base"))?;
            Ok(json!({ "signature": sign_hash_hex(&signer(&key)?, &t.message.eip712_signing_hash(&permit2_on_base()), None)? }))
        }
        Request::VeniceSign { key, message } => {
            if !message.starts_with(VENICE_SIGN_IN) { return Err(Stop::failed("the message is not a Venice sign-in")); }
            let sig = signer(&key)?.sign_message_sync(message.as_bytes()).map_err(|e| Stop::failed(e.to_string()))?;
            Ok(json!({ "signature": format!("0x{}", hex(&sig.as_bytes())) }))
        }
        Request::VeniceTyped { key, typed } => {
            let t = serde_json::from_str::<Typed>(&typed).ok().filter(Typed::is_usdc_transfer_on_base)
                .ok_or_else(|| Stop::failed("the typed data is not a USDC transfer on Base"))?;
            Ok(json!({ "signature": sign_hash_hex(&signer(&key)?, &t.message.eip712_signing_hash(&usdc_on_base()), None)? }))
        }
        Request::VeniceFunds { address } => funds(network, address).await,
        Request::VeniceTokens { address } => venice_tokens(network, address).await,
        Request::ArcStatus { address } => arc::arc_status(network, address).await,
        Request::ArcTransfer { key, to, amount } => arc::arc_transfer(network, &key, to, amount).await,
        Request::CircleCctpBurn { key, source_domain, destination_domain, recipient, amount, max_fee, min_finality_threshold } =>
            arc::circle_cctp_burn(network, &key, source_domain, destination_domain, recipient, amount, max_fee, min_finality_threshold).await,
        Request::CircleCctpAttestation { source_domain, tx_hash } => arc::circle_cctp_attestation(network, source_domain, tx_hash).await,
        Request::CircleCctpMint { key, destination_domain, message, attestation } => arc::circle_cctp_mint(network, &key, destination_domain, message, attestation).await,
        Request::CircleGatewayDeposit { key, source_domain, amount } => arc::circle_gateway_deposit(network, &key, source_domain, amount).await,
        Request::CircleGatewayTransfer { key, source_domain, destination_domain, recipient, amount, max_fee, enable_forwarder, execute_mint } =>
            arc::circle_gateway_transfer(network, &key, source_domain, destination_domain, recipient, amount, max_fee, enable_forwarder, execute_mint).await,
        Request::CircleGatewayEstimate { source_domain, destination_domain, depositor, recipient, amount, max_fee, enable_forwarder } =>
            arc::circle_gateway_estimate(network, source_domain, destination_domain, depositor, recipient, amount, max_fee, enable_forwarder).await,
        Request::CircleGatewayStatus { transfer_id } => arc::circle_gateway_status(network, &transfer_id).await,
        Request::RelayQuote { origin_chain_id, destination_chain_id, user, recipient, amount_atomic } =>
            relay::relay_quote(network, origin_chain_id, destination_chain_id, user, recipient, &amount_atomic).await,
        Request::RelayStatus { request_id } => relay::relay_status(network, &request_id).await,
        Request::RelayArcDeposit { key, to, amount } => relay::relay_arc_deposit(network, &key, to, amount).await,
        Request::RelayTempoDeposit { key, to, amount } => relay::relay_tempo_deposit(network, &key, to, amount).await,
        Request::RelayBasePermit { key, request_id, permit_api, to, amount, valid_after, valid_before, nonce } =>
            relay::relay_base_permit(network, &key, &request_id, &permit_api, to, amount, valid_after, valid_before, nonce).await,
    }
}

pub(crate) fn signer(key: &SecretKey) -> Result<PrivateKeySigner, Stop> {
    let mut raw = B256::from_slice(key.as_bytes());
    let res = PrivateKeySigner::from_bytes(&raw).map_err(|e| Stop::failed(e.to_string()));
    raw.0.zeroize();
    res
}

pub(crate) fn sign_hash_hex(pk: &PrivateKeySigner, hash: &B256, label: Option<&str>) -> Result<String, Stop> {
    let sig = pk.sign_hash_sync(hash).map_err(|e| match label {
        Some(l) => Stop::failed(format!("{l}: {e}")),
        None => Stop::failed(e.to_string()),
    })?;
    Ok(format!("0x{}", hex(&sig.as_bytes())))
}

pub(crate) fn usdc_on_base() -> Eip712Domain {
    Eip712Domain::new(Some("USD Coin".into()), Some("2".into()), Some(U256::from(BASE_CHAIN)), Some(BASE_USDC), None)
}

fn permit2_on_base() -> Eip712Domain {
    Eip712Domain::new(Some("Permit2".into()), None, Some(U256::from(BASE_CHAIN)), Some(PERMIT2_ADDRESS), None)
}

impl Typed {
    fn is_usdc_transfer_on_base(&self) -> bool {
        self.primary_type == "TransferWithAuthorization"
            && self.domain == TypedDomain { name: "USD Coin".into(), version: "2".into(), chain_id: BASE_CHAIN, verifying_contract: BASE_USDC }
            && self.types == json!({
                "EIP712Domain": [
                    {"name": "name", "type": "string"}, {"name": "version", "type": "string"},
                    {"name": "chainId", "type": "uint256"}, {"name": "verifyingContract", "type": "address"},
                ],
                "TransferWithAuthorization": [
                    {"name": "from", "type": "address"}, {"name": "to", "type": "address"}, {"name": "value", "type": "uint256"},
                    {"name": "validAfter", "type": "uint256"}, {"name": "validBefore", "type": "uint256"}, {"name": "nonce", "type": "bytes32"},
                ],
            })
    }
}

impl Permit2Typed {
    fn is_surplus_permit2_upto_on_base(&self) -> bool {
        self.primary_type == "PermitWitnessTransferFrom"
            && self.domain == Permit2Domain { name: "Permit2".into(), chain_id: BASE_CHAIN, verifying_contract: PERMIT2_ADDRESS }
            && self.types == json!({
                "EIP712Domain": [
                    {"name": "name", "type": "string"}, {"name": "chainId", "type": "uint256"}, {"name": "verifyingContract", "type": "address"},
                ],
                "PermitWitnessTransferFrom": [
                    {"name": "permitted", "type": "TokenPermissions"}, {"name": "spender", "type": "address"},
                    {"name": "nonce", "type": "uint256"}, {"name": "deadline", "type": "uint256"}, {"name": "witness", "type": "Witness"},
                ],
                "TokenPermissions": [{"name": "token", "type": "address"}, {"name": "amount", "type": "uint256"}],
                "Witness": [{"name": "to", "type": "address"}, {"name": "facilitator", "type": "address"}, {"name": "validAfter", "type": "uint256"}],
            })
            && self.message.permitted.token == BASE_USDC
            && !self.message.permitted.amount.is_zero()
            && self.message.spender == X402_UPTO_PERMIT2_PROXY
            && !self.message.witness.to.is_zero()
            && !self.message.witness.facilitator.is_zero()
            && self.message.deadline > self.message.witness.validAfter
    }
}

pub(crate) fn clamp_allowance_u64(allowance: U256) -> u128 {
    u128::from(u64::try_from(allowance).unwrap_or(u64::MAX))
}

pub fn permit2_nonce_word_and_bit(nonce: U256) -> (U256, u8) {
    (nonce >> 8, (nonce & U256::from(0xffu8)).to::<u8>())
}

pub(crate) fn tempo_fee_with_headroom(price: u128) -> u128 {
    (price.saturating_mul(125) / 100).max(price)
}

pub(crate) fn base_rpc_urls(network: &Network) -> Vec<&str> {
    if network.base == BASE_RPC_URL { BASE_RPC_FALLBACKS.to_vec() } else { vec![network.base.as_str()] }
}

pub(crate) fn read_http_provider(network: &Network, raw_url: &str, label: &str) -> Result<RootProvider, Stop> {
    let url = raw_url.parse().map_err(|e| Stop::failed(format!("{label}: {e}")))?;
    Ok(ProviderBuilder::default().connect_client(ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url)))
}

pub(crate) async fn with_base_rpc<T, F, Fut>(network: &Network, mut f: F) -> Result<T, Stop>
where
    F: FnMut(RootProvider) -> Fut,
    Fut: Future<Output = Result<T, Stop>>,
{
    let mut last_err = None;
    for raw_url in base_rpc_urls(network) {
        let base = read_http_provider(network, raw_url, "Base RPC address")?;
        match f(base).await {
            Ok(v) => return Ok(v),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

async fn surplus_permit2_status(network: &Network, address: Address) -> Result<Value, Stop> {
    with_base_rpc(network, |base| async move {
        let usdc = IERC20::new(BASE_USDC, &base);
        let balance = usdc.balanceOf(address).call().await?;
        let allowance = usdc.allowance(address, PERMIT2_ADDRESS).call().await?;
        let eth_wei = base.get_balance(address).await.map_err(|e| Stop::failed(format!("Base ETH balance read: {e}")))?;
        let units = u128::try_from(balance).map_err(|_| Stop::failed("Base USDC balance exceeds u128"))?;
        Ok(json!({
            "usdcBalance": Amount(units),
            "permit2Allowance": Amount(clamp_allowance_u64(allowance)),
            "ethBalanceWei": eth_wei.to_string(),
            "hasMinimumGas": eth_wei >= U256::from(BASE_PERMIT2_MIN_GAS_WEI),
        }))
    }).await
}

async fn surplus_payment_nonce_status(network: &Network, address: Address, scheme: &str, nonce: &str) -> Result<Value, Stop> {
    let trimmed = nonce.trim();
    match scheme {
        "exact" => {
            let parsed: B256 = trimmed.parse().map_err(|e| Stop::failed(format!("invalid EIP-3009 nonce: {e}")))?;
            with_base_rpc(network, |base| async move {
                let used = IERC20::new(BASE_USDC, &base).authorizationState(address, parsed).call().await?;
                Ok(json!({ "settled": used, "scheme": "exact" }))
            }).await
        }
        "upto" => {
            let parsed = U256::from_str_radix(trimmed, 10).map_err(|e| Stop::failed(format!("invalid Permit2 uint256 nonce: {e}")))?;
            let (word, bit) = permit2_nonce_word_and_bit(parsed);
            with_base_rpc(network, |base| async move {
                let bitmap = IPermit2::new(PERMIT2_ADDRESS, &base).nonceBitmap(address, word).call().await?;
                let used = ((bitmap >> bit) & U256::from(1u8)) != U256::ZERO;
                Ok(json!({ "settled": used, "scheme": "upto" }))
            }).await
        }
        other => Err(Stop::failed(format!("unsupported Surplus nonce scheme '{other}'"))),
    }
}

async fn surplus_permit2_approve(network: &Network, key: &SecretKey, amount: Amount) -> Result<Value, Stop> {
    if amount.0 > SURPLUS_PERMIT2_MAX_APPROVAL_MICROS {
        return Err(Stop::failed("Permit2 approval amount exceeds safety ceiling ($1,000,000 USDC)"));
    }
    let (_, _, owner, provider) = arc::connect_domain_signer(network, key, arc::BASE_DOMAIN).await?;
    let eth_wei = provider.get_balance(owner).await.map_err(|e| Stop::failed(format!("Base ETH balance check: {e}")))?;
    if eth_wei < U256::from(BASE_PERMIT2_MIN_GAS_WEI) {
        return Err(Stop::failed("Add at least 0.00001 ETH on Base to this wallet to pay one-time Permit2 approval gas"));
    }
    let pending = IERC20::new(BASE_USDC, &provider).approve(PERMIT2_ADDRESS, U256::from(amount.0))
        .send().await.map_err(|e| Stop::failed(format!("Base USDC Permit2 approve send: {e}")))?;
    let tx_hash = *pending.tx_hash();
    let receipt = pending.get_receipt().await.map_err(|e| Stop::failed(format!("Base USDC Permit2 approve receipt: {e}")))?;
    arc::require_success_receipt(receipt, "Base USDC Permit2 approve")?;
    Ok(json!({ "txHash": format!("{tx_hash:#x}"), "approvedAmount": amount }))
}

async fn funds(network: &Network, address: Address) -> Result<Value, Stop> {
    with_base_rpc(network, |base| async move {
        let bal = IERC20::new(BASE_USDC, &base).balanceOf(address).call().await?;
        let units = u128::try_from(bal).map_err(|_| Stop::failed("Base USDC balance exceeds u128"))?;
        Ok(json!({ "balance": Amount(units) }))
    }).await
}

async fn venice_tokens(network: &Network, address: Address) -> Result<Value, Stop> {
    with_base_rpc(network, |base| async move {
        let (c1, c2, c3) = (IERC20::new(BASE_VVV, &base), IERC20::new(BASE_SVVV, &base), IERC20::new(BASE_DIEM, &base));
        let (b1, b2, b3) = (c1.balanceOf(address), c2.balanceOf(address), c3.balanceOf(address));
        let (vvv, svvv, diem) = tokio::try_join!(b1.call(), b2.call(), b3.call())?;
        Ok(json!({ "vvvWei": vvv.to_string(), "svvvWei": svvv.to_string(), "diemWei": diem.to_string() }))
    }).await
}

impl HttpProxy {
    fn build_request(
        &self, expected_origin: &str, label: &str, allowed_headers: &[&'static str], allow_path: impl FnOnce(&str, &str) -> bool,
    ) -> Result<reqwest::Request, Stop> {
        if !is_identity(&self.identity) {
            return Err(Stop::failed("the conversation's identity is not 32 bytes of hex"));
        }
        let origin = reqwest::Url::parse(expected_origin).map_err(|e| Stop::failed(format!("{label} origin: {e}")))?;
        let url = reqwest::Url::parse(&self.url).ok()
            .filter(|u| u.origin() == origin.origin() && u.username().is_empty() && u.password().is_none() && allow_path(&self.url, u.path()))
            .ok_or_else(|| Stop::failed(format!("the address is not {label} API")))?;
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = allowed_headers.iter().copied().find(|a| a == name)
                .ok_or_else(|| Stop::failed(format!("a header name {label} requests do not carry")))?;
            let mut hv = HeaderValue::from_str(value).map_err(|_| Stop::failed(format!("the {name} header does not read")))?;
            hv.set_sensitive(true);
            headers.insert(HeaderName::from_static(name), hv);
        }
        let method = match self.method { VeniceMethod::Get => reqwest::Method::GET, VeniceMethod::Post => reqwest::Method::POST };
        let mut req = reqwest::Request::new(method, url);
        *req.headers_mut() = headers;
        *req.body_mut() = self.body.clone().map(Into::into);
        Ok(req)
    }

    async fn run_proxy<S: Read + Write>(
        self, network: &Network, frames: Arc<Mutex<Frames<S>>>,
        expected_origin: &str, label: &str, allowed_headers: &[&'static str], allow_path: impl FnOnce(&str, &str) -> bool,
    ) -> Result<Value, Stop> {
        let req = self.build_request(expected_origin, label, allowed_headers, allow_path)?;
        let resp = network.client(&self.identity)?.execute(req).await.map_err(Stop::venice)?;
        Self::forward(resp, frames, |_| true).await
    }

    async fn forward<S: Read + Write>(
        mut resp: reqwest::Response, frames: Arc<Mutex<Frames<S>>>, keep_header: impl Fn(&str) -> bool,
    ) -> Result<Value, Stop> {
        let mut headers = BTreeMap::<String, String>::new();
        for (k, v) in resp.headers() {
            if !keep_header(k.as_str()) { continue; }
            let s = String::from_utf8_lossy(v.as_bytes());
            headers.entry(k.as_str().to_owned()).and_modify(|j| *j = format!("{j}, {s}")).or_insert_with(|| s.into_owned());
        }
        hand_on(&frames, HEAD, json!({ "status": resp.status().as_u16(), "headers": headers }).to_string().as_bytes())?;
        while let Some(chunk) = resp.chunk().await.map_err(Stop::venice)? {
            for piece in chunk.chunks(MAX_FRAME) { hand_on(&frames, PIECE, piece)?; }
        }
        Ok(json!({}))
    }
}

fn is_allowed_surplus_path(raw_url: &str, path: &str) -> bool {
    let lower = raw_url.to_ascii_lowercase();
    if lower.contains("..") || lower.contains("%2e") || lower.contains("%2f") || lower.contains('\\') {
        return false;
    }
    if matches!(
        path,
        "/v1/models" | "/v1/prices" | "/v1/chat/completions" | "/v1/buyer/me"
            | "/v1/buyer/preferences" | "/api/providers" | "/api/markets" | "/zdr/v1/chat/completions"
    ) {
        return true;
    }
    if let Some(rest) = path.strip_prefix("/v1/requests/") {
        return !rest.is_empty() && !rest.contains('/') && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    }
    if let Some(rest) = path.strip_prefix("/api/markets/") {
        return !rest.is_empty() && !rest.contains('/') && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    }
    if let Some(prefix) = path.strip_suffix("/v1/chat/completions") {
        let segs: Vec<&str> = prefix.split('/').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() || segs.len() > 2 { return false; }
        let (mut zdr, mut min) = (false, false);
        for seg in segs {
            if seg == "zdr" && !zdr { zdr = true; }
            else if let Some(d) = seg.strip_prefix("min") {
                if min || d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) || !d.parse::<u8>().is_ok_and(|p| (1..=99).contains(&p)) {
                    return false;
                }
                min = true;
            } else { return false; }
        }
        return zdr || min;
    }
    false
}

fn hand_on<S: Read + Write>(frames: &Mutex<Frames<S>>, kind: u8, payload: &[u8]) -> Result<(), Stop> {
    tokio::task::block_in_place(|| frames.lock().unwrap().write(kind, payload)).map_err(|_| Stop::failed("the host has gone"))
}

async fn balance(rpc: &RootProvider<TempoNetwork>, owner: Address) -> Result<u128, Stop> {
    let bal = ITIP20::new(usdc(), rpc).balanceOf(owner).call().await?;
    u128::try_from(bal).map_err(|_| Stop::failed("Tempo balance exceeds u128"))
}

async fn with_tempo_fallback<T, F, Fut>(network: &Network, rpc: &RootProvider<TempoNetwork>, f: F) -> Result<T, Stop>
where
    F: Fn(&RootProvider<TempoNetwork>) -> Fut,
    Fut: Future<Output = Result<T, Stop>>,
{
    match f(rpc).await {
        Ok(v) => Ok(v),
        Err(first) if network.rpc == TEMPO_RPC_URL => {
            let fb = Network { rpc: TEMPO_RPC_FALLBACK.into(), ..network.clone() };
            let retry_rpc = fb.rpc(&fb.rpc_client(&fresh())?)?;
            f(&retry_rpc).await.or(Err(first))
        }
        Err(e) => Err(e),
    }
}

pub(crate) async fn connect_verified_tempo_rpc(network: &Network) -> Result<RootProvider<TempoNetwork>, Stop> {
    let mut urls = vec![network.rpc.as_str()];
    if network.rpc == TEMPO_RPC_URL { urls.push(TEMPO_RPC_FALLBACK); }
    let mut last_err = None;
    for raw_url in urls {
        let net = Network { rpc: raw_url.into(), ..network.clone() };
        match net.client(&fresh()).and_then(|c| net.rpc(&c)) {
            Ok(cand) => match cand.get_chain_id().await {
                Ok(CHAIN_ID) => return Ok(cand),
                Ok(other) => last_err = Some(Stop::failed(format!("Tempo RPC chain ID mismatch: expected {CHAIN_ID}, got {other}"))),
                Err(e) => last_err = Some(Stop::from(e)),
            },
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Tempo RPC unavailable")))
}

async fn ensure_root_key_active(rpc: &RootProvider<TempoNetwork>, addr: Address, prefix: Option<&str>) -> Result<(), Stop> {
    let commitment = config_commitment(rpc, addr).await;
    if !commitment.is_zero() {
        let p = prefix.map(|l| format!("{l}: ")).unwrap_or_default();
        return Err(Stop::new(
            Code::RootKeyRetired,
            format!("{p}Tempo address {addr:#x} was upgraded to a T14 configurable account ({commitment:#x}); original single key is retired"),
        ));
    }
    Ok(())
}

async fn balance_live(network: &Network, rpc: &RootProvider<TempoNetwork>, owner: Address) -> Result<u128, Stop> {
    with_tempo_fallback(network, rpc, |r| { let r = r.clone(); async move { balance(&r, owner).await } }).await
}

async fn config_commitment(rpc: &RootProvider<TempoNetwork>, account: Address) -> B256 {
    IConfigurableAccount::new(TEMPO_CONFIGURABLE_ACCOUNT_PRECOMPILE, rpc)
        .getConfigCommitment(account)
        .call()
        .await
        .unwrap_or(B256::ZERO)
}

async fn resolve_verified_config_event(
    rpc: &RootProvider<TempoNetwork>, account: Address, live_commitment: B256,
) -> Option<(u64, u8, Vec<TempoAccountOwnerSnapshot>)> {
    let head = rpc.get_block_number().await.ok()?;
    let floor = head.saturating_sub(TEMPO_CONFIG_LOG_WINDOW_BLOCKS);
    let topic_account = B256::from(account.into_word());
    let mut to = head;
    loop {
        let from = to.saturating_sub(TEMPO_CONFIG_LOG_CHUNK_BLOCKS.saturating_sub(1)).max(floor);
        let filter = Filter::new()
            .address(TEMPO_CONFIGURABLE_ACCOUNT_PRECOMPILE)
            .event_signature(vec![
                IConfigurableAccount::ConfigurableAccountConfigUpdated::SIGNATURE_HASH,
                IConfigurableAccount::AccountUpgraded::SIGNATURE_HASH,
            ])
            .topic1(topic_account)
            .from_block(from)
            .to_block(to);
        if let Ok(logs) = rpc.get_logs(&filter).await {
            for log in logs.into_iter().rev() {
                let decoded = if let Ok(ev) = log.log_decode::<IConfigurableAccount::ConfigurableAccountConfigUpdated>() {
                    let d = ev.inner.data;
                    Some((d.salt, d.version, d.threshold, live_commitment, d.owners))
                } else if let Ok(ev) = log.log_decode::<IConfigurableAccount::AccountUpgraded>() {
                    let d = ev.inner.data;
                    Some((d.salt, 1, d.threshold, d.commitment, d.owners))
                } else {
                    None
                };
                if let Some((salt, version, threshold, ev_commitment, raw_owners)) = decoded {
                    let pairs: Vec<(Address, u8)> = raw_owners.iter().map(|o| (o.owner, o.weight)).collect();
                    if ev_commitment == live_commitment
                        && compute_tempo_config_commitment(salt, version, threshold, &pairs) == live_commitment
                    {
                        let owners = pairs.into_iter().map(|(owner, weight)| TempoAccountOwnerSnapshot { owner, weight }).collect();
                        return Some((version, threshold, owners));
                    }
                }
            }
        }
        if from <= floor { break; }
        to = from.saturating_sub(1);
    }
    None
}

async fn account_config_on(rpc: &RootProvider<TempoNetwork>, account: Address) -> Option<TempoAccountConfigSnapshot> {
    let commitment = config_commitment(rpc, account).await;
    if commitment.is_zero() { return None; }
    let verified = resolve_verified_config_event(rpc, account, commitment).await;
    Some(TempoAccountConfigSnapshot {
        commitment,
        root_key_retired: true,
        version: verified.as_ref().map(|v| v.0),
        threshold: verified.as_ref().map(|v| v.1),
        owners: verified.map(|v| v.2),
    })
}

pub async fn inspect_tempo_account_config(network: &Network, account: Address) -> Result<Option<TempoAccountConfigSnapshot>, Stop> {
    let rpc = network.rpc(&network.rpc_client(&fresh())?)?;
    Ok(account_config_live(network, &rpc, account).await)
}

async fn account_config_live(network: &Network, rpc: &RootProvider<TempoNetwork>, account: Address) -> Option<TempoAccountConfigSnapshot> {
    with_tempo_fallback(network, rpc, |r| {
        let r = r.clone();
        async move { account_config_on(&r, account).await.ok_or_else(|| Stop::failed("")) }
    }).await.ok()
}

async fn channel_state_live(network: &Network, rpc: &RootProvider<TempoNetwork>, channel_id: B256) -> Result<OnChainChannelState, Stop> {
    with_tempo_fallback(network, rpc, |r| {
        let r = r.clone();
        async move { read_on_chain_channel_state(&r, channel_id).await.map_err(Stop::from) }
    }).await
}

#[derive(Deserialize)] struct Models { data: Vec<Listed> }
#[derive(Deserialize)] struct Listed { id: String, pricing: Option<Pricing> }
#[derive(Deserialize, Serialize)] struct Pricing { input: f64, output: f64 }

async fn listed(client: &reqwest::Client, network: &Network) -> Result<String, Stop> {
    let url = format!("{}/v1/models", network.provider);
    match client.get(&url).send().await.and_then(reqwest::Response::error_for_status) {
        Ok(r) => Ok(r.text().await?),
        Err(first) => match network.rpc_client(&fresh())?.get(&url).send().await.and_then(reqwest::Response::error_for_status) {
            Ok(r) => Ok(r.text().await?),
            Err(_) => Err(Stop::from(first)),
        },
    }
}

async fn wallet(network: &Network, address: Address, deposit: Option<Deposit>) -> Result<Value, Stop> {
    let probe = network.probe_client(&fresh())?;
    let rpc = network.rpc(&network.rpc_client(&fresh())?)?;
    let setup = async {
        let text = probe.get(format!("{}/setup", network.provider)).send().await?.error_for_status()?.text().await?;
        Ok::<_, Stop>(text.contains(&CHAIN_ID.to_string()) && text.to_lowercase().contains(&USDC.to_lowercase()))
    };
    let models = async {
        let text = probe.get(format!("{}/v1/models", network.provider)).send().await?.error_for_status()?.text().await?;
        let ms: Models = serde_json::from_str(&text).map_err(|e| Stop::failed(format!("the provider's models: {e}")))?;
        Ok::<_, Stop>(ms.data.into_iter().filter_map(|m| Some(json!({ "id": m.id, "pricing": m.pricing? }))).collect::<Vec<_>>())
    };
    let (bal_res, setup_res, models_res, account_config) =
        tokio::join!(balance_live(network, &rpc, address), setup, models, account_config_live(network, &rpc, address));
    let balance = bal_res?;
    let (setup, models, provider_unreachable) = match (setup_res, models_res) {
        (Ok(s), Ok(m)) => (s, m, false),
        _ => (false, Vec::new(), true),
    };
    let deposit = match deposit {
        Some(dep) => {
            let st = channel_state_live(network, &rpc, dep.channel_id).await?;
            json!({
                "deposit": Amount(st.deposit), "spent": dep.cumulative_amount, "closeRequestedAt": st.close_requested_at,
                "withdrawAt": (st.close_requested_at > 0).then(|| st.close_requested_at + CLOSE_GRACE),
                "gone": st.deposit == 0 && dep.pending_open.is_none(),
            })
        }
        None => Value::Null,
    };
    let mut out = json!({ "balance": Amount(balance), "least": Amount(DEPOSIT), "setup": setup, "models": models, "deposit": deposit });
    if provider_unreachable { out["providerUnreachable"] = json!(true); }
    if let Some(cfg) = account_config { out["accountConfig"] = json!(cfg); }
    Ok(out)
}

impl Send {
    async fn run<S: Read + Write + std::marker::Send + 'static>(self, network: &Network, keep: Keep<S>) -> Result<Value, Stop> {
        if !is_identity(&self.identity) {
            return Err(Stop::failed("the conversation's identity is not 32 bytes of hex"));
        }
        let pk = signer(&self.key)?;
        let rpc = network.client(&fresh())?;
        if !self.deposit.as_ref().is_some_and(Deposit::usable) {
            let tempo_rpc = network.rpc(&rpc)?;
            let opening_landed = if let Some(dep) = self.deposit.as_ref().filter(|d| {
                (!d.opened || d.pending_open.is_some())
                    && d.close_requested_at.is_none_or(|ts| ts == 0)
                    && d.deposit > d.cumulative_amount
            }) {
                channel_state_live(network, &tempo_rpc, dep.channel_id)
                    .await
                    .is_ok_and(|st| st.deposit > dep.cumulative_amount.0 && st.close_requested_at == 0)
            } else {
                false
            };
            if !opening_landed {
                if balance(&tempo_rpc, pk.address()).await? < DEPOSIT {
                    return Err(Stop::new(Code::NoFunds, "the balance is below one deposit"));
                }
                ensure_root_key_active(&tempo_rpc, pk.address(), None).await?;
            }
        }
        let client = network.boundless_client(&self.identity, self.attribute_cloak)?;
        let payer = network.session(pk, &client, &rpc, Arc::new(keep))?;
        let payer = match self.maximum_micro_usd {
            Some(maximum) => payer.with_max_atomic_amount(alloy::primitives::U256::from(maximum)),
            None => payer,
        };
        let resp = client.post(network.chat())
            .header("Accept-Payment", "tempo/session")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(self.body)
            .send_with_payment(&payer)
            .await?;
        answer(resp).await
    }
}

#[derive(Deserialize)] struct Problem { error: Option<ProblemDetail> }
#[derive(Deserialize)] struct ProblemDetail { code: Option<Value>, #[serde(rename = "type")] kind: Option<String> }

async fn answer(response: reqwest::Response) -> Result<Value, Stop> {
    let status = response.status();
    if !status.is_success() {
        let cf = response.headers().contains_key("cf-mitigated");
        let body = response.bytes().await.unwrap_or_default();
        let problem = serde_json::from_slice::<Problem>(&body).ok().and_then(|p| p.error);
        let code = problem.as_ref().and_then(|p| p.code.as_ref()).map(Value::to_string).unwrap_or_default();
        let kind = problem.and_then(|p| p.kind).unwrap_or_default();
        let detail = format!("the provider answered {status} {code} {kind}");
        let prefix = String::from_utf8_lossy(&body[..body.len().min(512)]).to_lowercase();
        let waf = cf || (520..=526).contains(&status.as_u16())
            || (status.as_u16() == 403 && code.is_empty()
                && (prefix.trim_start().starts_with("<!doctype") || prefix.trim_start().starts_with("<html")
                    || prefix.contains("cloudflare") || prefix.contains("just a moment")));
        if waf { return Err(Stop::new(Code::TorExitBlocked, detail)); }
        return Err(match status.as_u16() {
            403 if code.contains("model_access_required") => Stop::new(Code::ModelUnavailable, detail),
            404 => Stop::new(Code::ModelUnavailable, detail),
            401..=403 => Stop::new(Code::WalletRefused, detail),
            _ => Stop::failed(detail),
        });
    }
    Ok(json!({ "completion": response.text().await? }))
}

async fn close<S: Read + Write + std::marker::Send + 'static>(
    network: &Network, key: &SecretKey, deposit: Deposit, model: &str, frames: Arc<Mutex<Frames<S>>>,
) -> Result<Value, Stop> {
    let pk = signer(key)?;
    let (client, rpc) = (network.client(&fresh())?, network.client(&fresh())?);
    let (channel, spent) = (deposit.channel_id.to_string(), deposit.cumulative_amount.0);
    let payer = network.session(pk, &client, &rpc, Arc::new(Keep::new(Some(deposit), frames)))?;
    let probe_model = |m: &str| {
        client.post(network.chat()).header("Accept-Payment", "tempo/session")
            .json(&json!({ "model": m, "messages": [{ "role": "user", "content": "Hello" }], "stream": false })).send()
    };
    let extract = |r: &reqwest::Response| {
        parse_www_authenticate_all_bytes(r.headers().get_all(reqwest::header::WWW_AUTHENTICATE).iter().map(|v| v.as_bytes()))
            .into_iter().filter_map(Result::ok)
            .find(|c| c.method.as_str() == "tempo" && c.intent.as_str() == "session")
    };
    let mut probe = probe_model(model).await?;
    let mut challenge = extract(&probe);
    if challenge.is_none() {
        if let Ok(raw) = listed(&client, network).await {
            if let Ok(ms) = serde_json::from_str::<Models>(&raw) {
                if let Some(alt) = ms.data.iter().find(|m| m.id != model) {
                    if let Ok(retry) = probe_model(&alt.id).await {
                        probe = retry;
                        challenge = extract(&probe);
                    }
                }
            }
        }
    }
    let challenge = challenge.ok_or_else(|| Stop::failed(format!("the provider answered {} with no session challenge", probe.status())))?;
    if !payer.restore(&challenge).await? { return Err(Stop::failed("the deposit is not open on the network")); }
    let cred = payer.close_credential_at_for_challenge(&challenge, &channel, spent).await?;
    let closed = client.post(network.chat()).header(reqwest::header::AUTHORIZATION, format_authorization(&cred)?).send().await?;
    if !closed.status().is_success() {
        return Err(Stop::failed(format!("the provider answered the close with {}", closed.status())));
    }
    Ok(json!({}))
}

fn check_withdraw_grace(close_requested_at: u64, now_secs: u64) -> Result<(), Stop> {
    let withdraw_at = close_requested_at.saturating_add(CLOSE_GRACE);
    if now_secs < withdraw_at {
        let remaining = withdraw_at - now_secs;
        return Err(Stop::failed(format!(
            "Tempo channel close grace period has not elapsed ({remaining}s remaining; withdrawable at {withdraw_at})"
        )));
    }
    Ok(())
}

async fn withdraw(network: &Network, key: &SecretKey, deposit: Deposit) -> Result<Value, Stop> {
    let pk = signer(key)?;
    let rpc = network.rpc(&network.rpc_client(&fresh())?)?;
    let st = channel_state_live(network, &rpc, deposit.channel_id).await?;
    let (step, input) = if st.close_requested_at == 0 {
        ("requested", encode_precompile_request_close_call(&deposit.descriptor)?)
    } else {
        let now = match rpc.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await {
            Ok(Some(block)) => block.header.inner.inner.inner.timestamp,
            _ => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Stop::failed("system clock before unix epoch"))?
                .as_secs(),
        };
        check_withdraw_grace(st.close_requested_at, now)?;
        ("withdrawn", encode_precompile_withdraw_call(&deposit.descriptor)?)
    };
    let tx = submit_tempo_call(&rpc, &pk, TIP20_CHANNEL_RESERVE_ADDRESS, input, "Tempo channel transaction").await?;
    Ok(json!({ "step": step, "transaction": tx }))
}

/// Estimates gas, signs, broadcasts, and confirms a single Tempo call paid in `USDC.e`.
pub(crate) async fn submit_tempo_call(
    rpc: &RootProvider<TempoNetwork>, pk: &PrivateKeySigner, target: Address, input: Bytes, label: &str,
) -> Result<B256, Stop> {
    let from = pk.address();
    ensure_root_key_active(rpc, from, Some(label)).await?;
    let calls = vec![Call { to: TxKind::Call(target), value: U256::ZERO, input }];
    let nonce = rpc.get_transaction_count(from).pending().await?;
    let price = rpc.get_gas_price().await?;
    let max_fee = tempo_fee_with_headroom(price);
    let mut opts = TempoTxOptions {
        calls, chain_id: CHAIN_ID, fee_token: usdc(), nonce, nonce_key: U256::ZERO,
        gas_limit: 0, max_fee_per_gas: max_fee, max_priority_fee_per_gas: price,
        fee_payer: false, valid_before: None, key_authorization: None,
    };
    let mut est = TempoTransactionRequest { calls: opts.calls.clone(), ..Default::default() }.with_fee_token(usdc());
    est.inner.from = Some(from);
    est.inner.chain_id = Some(CHAIN_ID);
    est.inner.nonce = Some(nonce);
    est.inner.max_fee_per_gas = Some(max_fee);
    est.inner.max_priority_fee_per_gas = Some(price);
    opts.gas_limit = estimate_gas(rpc, est).await?;
    let signed = sign_and_encode(build_tempo_tx(opts), pk, &TempoSigningMode::Direct)?;
    let pending = rpc.send_raw_transaction(&signed).await?;
    let tx_hash = *pending.tx_hash();
    let receipt = pending.get_receipt().await.map_err(|e| {
        Stop::failed(format!("{label} broadcast (tx {tx_hash:#x}) but receipt confirmation failed: {e}"))
    })?;
    if !receipt.status() {
        return Err(Stop::failed(format!("{label} reverted on-chain (tx {tx_hash:#x})")));
    }
    Ok(tx_hash)
}

struct Keep<S> { deposit: Mutex<Option<Deposit>>, frames: Arc<Mutex<Frames<S>>> }
impl<S: Read + Write> Keep<S> {
    fn new(deposit: Option<Deposit>, frames: Arc<Mutex<Frames<S>>>) -> Self {
        Self { deposit: Mutex::new(deposit), frames }
    }
    fn tell(&self, deposit: Option<&Deposit>) -> ChannelStoreResult<()> {
        let payload = serde_json::to_vec(&deposit).map_err(|e| ChannelStoreError::Io(e.to_string()))?;
        tokio::task::block_in_place(|| {
            let mut f = self.frames.lock().unwrap();
            f.write(KEEP, &payload)?;
            match f.read()? {
                Some((KEPT, _)) => Ok(()),
                _ => Err(io::Error::other("the host did not keep the deposit")),
            }
        }).map_err(|e| ChannelStoreError::Io(e.to_string()))
    }
}

#[async_trait::async_trait]
impl<S: Read + Write + std::marker::Send + 'static> ChannelStore for Keep<S> {
    async fn get(&self, key: &str) -> ChannelStoreResult<Option<StoredChannelEntry>> {
        Ok(self.deposit.lock().unwrap().as_ref().filter(|k| k.key == key).map(Deposit::entry))
    }
    async fn set(&self, entry: &StoredChannelEntry) -> ChannelStoreResult<()> { self.set_at(&entry.key(), entry).await }
    async fn set_at(&self, key: &str, entry: &StoredChannelEntry) -> ChannelStoreResult<()> {
        let mut kept = self.deposit.lock().unwrap();
        let mut next = Deposit::new(key, entry);
        match kept.as_ref() {
            Some(c) if c.key != key => return Err(ChannelStoreError::InvalidEntry("one deposit at a time".into())),
            Some(c) if c.channel_id == entry.channel_id => {
                next.cumulative_amount = next.cumulative_amount.max(c.cumulative_amount);
                next.deposit = next.deposit.max(c.deposit);
                next.origin = match (&c.origin, &entry.origin) {
                    (Some(cur), Some(orig)) if cur != orig => return Err(ChannelStoreError::InvalidEntry("stored channel origin mismatch".into())),
                    (Some(cur), _) => Some(cur.clone()),
                    (None, orig) => orig.clone(),
                };
            }
            _ => {}
        }
        self.tell(Some(&next))?;
        *kept = Some(next);
        Ok(())
    }
    async fn find_channel(&self, channel_id: B256) -> ChannelStoreResult<Option<String>> {
        Ok(self.deposit.lock().unwrap().as_ref().filter(|k| k.channel_id == channel_id).map(|k| k.key.clone()))
    }
    async fn delete(&self, key: &str) -> ChannelStoreResult<()> {
        let mut kept = self.deposit.lock().unwrap();
        if kept.as_ref().is_some_and(|c| c.key == key) {
            self.tell(None)?;
            *kept = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)] use std::os::unix::net::UnixStream as TestStream;
    #[cfg(not(unix))] use std::net::TcpStream as TestStream;

    #[cfg(unix)]
    fn test_stream_pair() -> (TestStream, TestStream) { TestStream::pair().unwrap() }
    #[cfg(not(unix))]
    fn test_stream_pair() -> (TestStream, TestStream) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (c, l.accept().unwrap().0)
    }

    fn entry(channel: u8, cumulative: u128) -> StoredChannelEntry {
        let a = "0x0000000000000000000000000000000000000001".to_owned();
        StoredChannelEntry {
            channel_id: B256::with_last_byte(channel), cumulative_amount: cumulative, deposit: 1_000_000,
            descriptor: ChannelDescriptor {
                payer: a.clone(), payee: a.clone(), operator: a.clone(), token: USDC.into(),
                salt: B256::ZERO.to_string(), authorized_signer: a, expiring_nonce_hash: B256::ZERO.to_string(),
            },
            settlement_route: None, escrow: TIP20_CHANNEL_RESERVE_ADDRESS, chain_id: CHAIN_ID,
            opened: true, pending_open: None, origin: None,
        }
    }

    fn host(stream: TestStream) -> std::thread::JoinHandle<Vec<Value>> {
        std::thread::spawn(move || {
            let (mut f, mut kept) = (Frames::new(stream), vec![]);
            while let Ok(Some((KEEP, p))) = f.read() {
                kept.push(serde_json::from_slice(&p).unwrap());
                f.write(KEPT, &[]).unwrap();
            }
            kept
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_change_to_the_deposit_is_kept_by_the_host() {
        let (sender, other) = test_stream_pair();
        let kept = host(other);
        let keep = Keep::new(None, Arc::new(Mutex::new(Frames::new(sender))));
        keep.set_at("scope", &entry(1, 10)).await.unwrap();
        keep.set_at("scope", &entry(1, 5)).await.unwrap();
        assert_eq!(keep.get("scope").await.unwrap().unwrap().cumulative_amount, 10);
        assert_eq!(keep.find_channel(B256::with_last_byte(1)).await.unwrap().as_deref(), Some("scope"));
        assert!(keep.set_at("other", &entry(2, 1)).await.is_err());
        keep.delete("scope").await.unwrap();
        assert!(keep.get("scope").await.unwrap().is_none());
        drop(keep);
        let kept = kept.join().unwrap();
        assert_eq!((kept.len(), &kept[0]["cumulativeAmount"], &kept[1]["cumulativeAmount"], kept[2].is_null()), (3, &json!("10"), &json!("10"), true));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_the_host_did_not_keep_is_not_taken() {
        let (sender, other) = test_stream_pair();
        drop(other);
        let keep = Keep::new(None, Arc::new(Mutex::new(Frames::new(sender))));
        assert!(keep.set_at("scope", &entry(1, 10)).await.is_err());
        assert!(keep.get("scope").await.unwrap().is_none());
    }

    async fn run_mock_boundless_send(attribute_cloak: Option<bool>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).await.unwrap();
            let reply = r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#;
            s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes()).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let pk = PrivateKeySigner::random();
        let mut req_json = json!({
            "op": "send", "key": pk.to_bytes(), "deposit": Deposit::new("scope", &entry(1, 0)),
            "body": r#"{"model":"test","messages":[{"role":"user","content":"hi"}]}"#, "identity": "a".repeat(64),
        });
        if let Some(flag) = attribute_cloak { req_json["attribute_cloak"] = json!(flag); }
        let Request::Send(send) = serde_json::from_value::<Request>(req_json).unwrap() else { panic!("expected Send"); };
        let net = Network {
            provider: format!("http://{addr}/mpp"), rpc: format!("http://{addr}/rpc"),
            venice: format!("http://{addr}/venice"), surplus: format!("http://{addr}/surplus"),
            base: format!("http://{addr}/base"), tor: None,
        };
        let (sender, _other) = test_stream_pair();
        let deposit = send.deposit.clone();
        let out = send.run(&net, Keep::new(deposit, Arc::new(Mutex::new(Frames::new(sender))))).await.unwrap();
        assert!(out["completion"].as_str().unwrap().contains("ok"));
        srv.await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn boundless_user_agent_is_absent_by_default_and_sent_only_on_opt_in() {
        assert!(!run_mock_boundless_send(None).await.to_ascii_lowercase().contains("\r\nuser-agent:"));
        assert!(!run_mock_boundless_send(Some(false)).await.to_ascii_lowercase().contains("\r\nuser-agent:"));
        assert!(run_mock_boundless_send(Some(true)).await.lines().any(|l| l.eq_ignore_ascii_case("user-agent: Cloak")));
    }

    #[test]
    fn permit2_domain_separator_and_witness_type_match_base_mainnet_and_x402_spec() {
        use alloy::primitives::b256;
        assert_eq!(permit2_on_base().separator(), b256!("3b6f35e4fce979ef8eac3bcdc8c3fc38fe7911bb0c69c8fe72bf1fd1a17e6f07"));
        assert_eq!(
            PermitWitnessTransferFrom::eip712_encode_type(),
            "PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)Witness(address to,address facilitator,uint256 validAfter)"
        );
    }

    #[test]
    fn permit2_typed_validation_enforces_strict_base_usdc_upto_proxy() {
        let valid = json!({
            "types": {
                "EIP712Domain": [{"name":"name","type":"string"},{"name":"chainId","type":"uint256"},{"name":"verifyingContract","type":"address"}],
                "PermitWitnessTransferFrom": [{"name":"permitted","type":"TokenPermissions"},{"name":"spender","type":"address"},{"name":"nonce","type":"uint256"},{"name":"deadline","type":"uint256"},{"name":"witness","type":"Witness"}],
                "TokenPermissions": [{"name":"token","type":"address"},{"name":"amount","type":"uint256"}],
                "Witness": [{"name":"to","type":"address"},{"name":"facilitator","type":"address"},{"name":"validAfter","type":"uint256"}],
            },
            "primaryType": "PermitWitnessTransferFrom",
            "domain": {"name": "Permit2", "chainId": 8453, "verifyingContract": "0x000000000022D473030F116dDEE9F6B43aC78BA3"},
            "message": {
                "permitted": {"token": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", "amount": "3301"},
                "spender": "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002",
                "nonce": "123456789012345678901234567890", "deadline": "1800000120",
                "witness": {"to": "0x0F99fc0CBD7A114b2DA171FDa5A0167858f7afC2", "facilitator": "0x0F99fc0CBD7A114b2DA171FDa5A0167858f7afC2", "validAfter": "0"},
            },
        });
        let parsed: Permit2Typed = serde_json::from_value(valid.clone()).unwrap();
        assert!(parsed.is_surplus_permit2_upto_on_base());
        let sk = PrivateKeySigner::random();
        let hash = parsed.message.eip712_signing_hash(&permit2_on_base());
        assert_eq!(sk.sign_hash_sync(&hash).unwrap().recover_address_from_prehash(&hash).unwrap(), sk.address());

        for mut bad in [
            { let mut v = valid.clone(); v["message"]["spender"] = json!("0x402085c248EeA27D92E8b30b2C58ed07f9E20001"); v },
            { let mut v = valid.clone(); v["domain"]["chainId"] = json!(1); v },
            { let mut v = valid.clone(); v["message"]["permitted"]["amount"] = json!("0"); v },
            { let mut v = valid.clone(); v["message"]["deadline"] = json!("100"); v["message"]["witness"]["validAfter"] = json!("100"); v },
        ] {
            let _ = &mut bad;
            assert!(!serde_json::from_value::<Permit2Typed>(bad).unwrap().is_surplus_permit2_upto_on_base());
        }
        let mut with_ver = valid;
        with_ver["domain"]["version"] = json!("1");
        assert!(serde_json::from_value::<Permit2Typed>(with_ver).is_err());
    }

    #[test]
    fn routed_sender_uses_offline_webpki_tls_without_resumption() {
        let cfg = offline_tls_config().expect("offline TLS config");
        assert!(matches!(cfg.resumption, rustls::client::Resumption { .. }));
        assert!(!OFFLINE_TLS_ROOTS.is_empty());
        assert!(Network::live().client(&fresh()).is_ok());
    }

    #[test]
    fn allowance_clamp_handles_uint256_max_without_u64_overflow() {
        assert_eq!(clamp_allowance_u64(U256::ZERO), 0);
        assert_eq!(clamp_allowance_u64(U256::from(25_000_000u64)), 25_000_000);
        for v in [U256::from(u64::MAX), U256::from(u128::MAX), U256::MAX] {
            assert_eq!(clamp_allowance_u64(v), u128::from(u64::MAX));
        }
    }

    #[test]
    fn tempo_fee_headroom_adds_25_percent_and_saturates_cleanly() {
        assert_eq!((tempo_fee_with_headroom(0), tempo_fee_with_headroom(100), tempo_fee_with_headroom(1_000_000_000), tempo_fee_with_headroom(u128::MAX)),
            (0, 125, 1_250_000_000, u128::MAX));
    }

    #[test]
    fn permit2_nonce_bitmap_splits_word_and_bit() {
        assert_eq!(permit2_nonce_word_and_bit(U256::ZERO), (U256::ZERO, 0));
        assert_eq!(permit2_nonce_word_and_bit(U256::from(255u64)), (U256::ZERO, 255));
        assert_eq!(permit2_nonce_word_and_bit(U256::from(256u64)), (U256::from(1u64), 0));
        let large = U256::from_str_radix("123456789012345678901234567890", 10).unwrap();
        let (word, bit) = permit2_nonce_word_and_bit(large);
        assert_eq!((word << 8) | U256::from(bit), large);
    }

    #[test]
    fn tempo_t14_commitment_matches_live_moderato_vector_and_detects_retired_root() {
        // Real Tempo Moderato T14 AccountUpgraded event (block 47997682, account 0x065837405db9253a4d83ef67c5391e5d98d1b15f).
        let salt: B256 = "0xe36f4aacb738983974e7d0d7d206bf5aa73fd91db604183f14f83db8338ef664".parse().unwrap();
        let owners = [
            (address!("025e16abf4ea0ef97b149cf6271a5f4e8c96db6f"), 1u8),
            (address!("b3714873bc5ae8718620e4ecc9c449a580391343"), 1u8),
            (address!("d467d07643b2552a6e5e4438ff30e1950d9b3fdb"), 2u8),
        ];
        let expected: B256 = "0xc3bd9b0d4519c7c08e49f21cff9d4f3ea08622ed7fc1d88571bc47592bc53ff8".parse().unwrap();
        assert_eq!(compute_tempo_config_commitment(salt, 1, 2, &owners), expected);
        assert_ne!(compute_tempo_config_commitment(salt, 2, 2, &owners), expected);

        assert!(is_root_key_retired_error("execution reverted: RootKeyRetired(0x1234)"));
        assert!(is_root_key_retired_error("server returned custom error 0x5eb7b9770000000000000000000000001111111111111111111111111111111111111111"));
        assert!(is_root_key_retired_error("Tempo rejected transaction: root key retired"));
        assert!(!is_root_key_retired_error("execution reverted: insufficient balance"));
    }

    #[tokio::test]
    async fn provider_proxy_spec_enforces_origin_path_and_header_allowlists() {
        let (sender, _other) = test_stream_pair();
        let frames = Arc::new(Mutex::new(Frames::new(sender)));
        let net = Network::direct();
        let id = "a".repeat(64);
        let req = Request::ProviderProxy { provider: "evil".into(), proxy: HttpProxy { method: VeniceMethod::Get, url: "https://evil.com/v1/models".into(), headers: BTreeMap::new(), body: None, identity: id.clone() } };
        assert!(run(&net, req, Arc::clone(&frames)).await.is_err());
        for (url, hdrs) in [
            ("https://evil.example/api/v1/models", BTreeMap::new()),
            ("https://api.pinference.ai/api/v1/../admin", BTreeMap::new()),
            ("https://api.pinference.ai/api/v1/models%2f..%2fsecret", BTreeMap::new()),
            ("https://api.pinference.ai/api/v1/models", BTreeMap::from([("cookie".into(), "a=b".into())])),
        ] {
            let req = Request::ProviderProxy { provider: "prime_inference".into(), proxy: HttpProxy { method: VeniceMethod::Get, url: url.into(), headers: hdrs, body: None, identity: id.clone() } };
            assert!(run(&net, req, Arc::clone(&frames)).await.is_err(), "should reject {url}");
        }
        let bad_id = Request::ProviderProxy { provider: "chutes".into(), proxy: HttpProxy { method: VeniceMethod::Post, url: "https://llm.chutes.ai/v1/chat/completions".into(), headers: BTreeMap::new(), body: None, identity: "direct".into() } };
        let err = run(&net, bad_id, Arc::clone(&frames)).await.unwrap_err();
        assert_eq!(err.code(), Code::Failed);
        assert!(err.detail.contains("32 bytes of hex"));
        assert_eq!(PROVIDER_PROXY_SPECS.len(), 6);
    }

    #[test]
    fn deposit_usable_requires_opened_no_pending_open_and_not_closing() {
        let addr = address!("0000000000000000000000000000000000000001");
        let base = Deposit {
            key: "k".into(),
            channel_id: B256::repeat_byte(1),
            cumulative_amount: Amount(0),
            deposit: Amount(1_000_000),
            descriptor: ChannelDescriptor {
                payer: addr.to_string(), payee: addr.to_string(), operator: addr.to_string(), token: usdc().to_string(),
                salt: B256::ZERO.to_string(), authorized_signer: addr.to_string(), expiring_nonce_hash: B256::ZERO.to_string(),
            },
            settlement_route: None,
            escrow: TIP20_CHANNEL_RESERVE_ADDRESS,
            chain_id: CHAIN_ID,
            opened: true,
            pending_open: None,
            origin: None,
            close_requested_at: None,
        };
        assert!(base.usable());
        let mut not_opened = base.clone();
        not_opened.opened = false;
        assert!(!not_opened.usable());
        let mut pending = base.clone();
        pending.pending_open = Some("challenge".into());
        assert!(!pending.usable());
        let mut closing = base.clone();
        closing.close_requested_at = Some(1_700_000_000);
        assert!(!closing.usable());
        let mut depleted = base.clone();
        depleted.cumulative_amount = Amount(1_000_000);
        assert!(!depleted.usable());
    }

    #[test]
    fn withdraw_grace_enforces_900s_cooldown() {
        let req_at = 1_800_000_000u64;
        assert!(check_withdraw_grace(req_at, req_at).is_err());
        assert!(check_withdraw_grace(req_at, req_at + CLOSE_GRACE - 1).is_err());
        assert!(check_withdraw_grace(req_at, req_at + CLOSE_GRACE).is_ok());
    }

    #[test]
    fn authenticated_ipc_rejects_missing_or_wrong_token_and_accepts_valid_256bit_token() {
        let token = "ab".repeat(32);
        let digest = parse_session_auth_token(&token).expect("valid 256-bit hex token");
        assert!(parse_session_auth_token("too-short").is_err());
        assert!(verify_auth_token_ct(&digest, token.as_bytes()));
        assert!(!verify_auth_token_ct(&digest, "cd".repeat(32).as_bytes()));
        assert!(!verify_auth_token_ct(&digest, b"not-hex"));

        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let net = Network::direct();

        // 1. Missing AUTH frame -> PermissionDenied.
        let (server, client) = test_stream_pair();
        let h = std::thread::spawn(move || {
            let mut f = Frames::new(client);
            assert_eq!(f.read().unwrap().unwrap().0, TURN);
            f.write(REQUEST, br#"{"op":"create"}"#).unwrap();
        });
        let err = serve_authenticated(&rt, &net, server, &digest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        h.join().unwrap();

        // 2. Wrong AUTH token -> PermissionDenied.
        let (server, client) = test_stream_pair();
        let h = std::thread::spawn(move || {
            let mut f = Frames::new(client);
            assert_eq!(f.read().unwrap().unwrap().0, TURN);
            f.write(AUTH, "ff".repeat(32).as_bytes()).unwrap();
            let _ = f.write(REQUEST, br#"{"op":"create"}"#);
        });
        let err = serve_authenticated(&rt, &net, server, &digest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        h.join().unwrap();

        // 3. Valid AUTH token -> processes Request::Create cleanly.
        let (server, client) = test_stream_pair();
        let tok_clone = token.clone();
        let h = std::thread::spawn(move || {
            let mut f = Frames::new(client);
            assert_eq!(f.read().unwrap().unwrap().0, TURN);
            f.write(AUTH, tok_clone.as_bytes()).unwrap();
            f.write(REQUEST, br#"{"op":"create"}"#).unwrap();
            let (kind, payload) = f.read().unwrap().unwrap();
            assert_eq!(kind, ANSWER);
            let parsed: Value = serde_json::from_slice(&payload).unwrap();
            assert!(parsed["ok"]["address"].is_string());
        });
        let (name, outcome) = serve_authenticated(&rt, &net, server, &digest).unwrap();
        assert_eq!((name, outcome), ("create", "ok"));
        h.join().unwrap();
    }
}
