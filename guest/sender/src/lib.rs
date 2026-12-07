//! The guest's sender, Token Inference's one way to a remote model
//! (decisions 10 and 25 in docs/plan.md). The host connects to it on the guest's
//! vsock port and, once it has its turn, sends one request; the sender pays
//! for it through the official MPP toolkit, or carries it to Venice, and
//! answers. Every connection it makes, to the provider, to the Tempo network,
//! to Venice's API and to Base alike, goes through the guest's Tor port with
//! a SOCKS user name of its own, and names are resolved by Tor: the guest has
//! no other way out.
//!
//! One connection, in frames of a kind byte, a four-byte big-endian length
//! and the payload:
//!
//! ```text
//! sender: Y            your turn; connections are served one at a time
//! host:   R <request>  JSON, below
//! sender: S <deposit>  the deposit's new state (JSON, or null when gone),
//! host:   K            once it is sealed on the Mac; zero or more of these
//! sender: L <head>     a Venice answer's {"status", "headers"}, once
//! sender: P <bytes>    its body as it arrives; zero or more of these
//! sender: A <reply>    {"ok": ...} or {"stop": {"code", "detail"}}
//! ```
//!
//! The host builds each request when its turn comes, from what it has kept,
//! so a request never carries a deposit older than the last one kept. The
//! wallet's key comes in the requests that sign and stays in this process's
//! memory only while one runs. No key, signature or header value reaches a
//! stop's words, nor the log, which has each request's name and outcome.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::network::{EthereumWallet, ReceiptResponse};
use alloy::primitives::{address, Address, Bytes, TxKind, B256, U256};
use alloy::providers::{Provider, ProviderBuilder, RootProvider};
use alloy::rpc::client::ClientBuilder;
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::{Signer, SignerSync};
use alloy::sol_types::{Eip712Domain, SolStruct};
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
use tempo_alloy::contracts::precompiles::{ITIP20, TIP20_CHANNEL_RESERVE_ADDRESS};
use tempo_alloy::primitives::transaction::Call;
use tempo_alloy::rpc::TempoTransactionRequest;
use tempo_alloy::TempoNetwork;

pub mod arc;
pub mod relay;

/// The guest's vsock port the host connects to.
pub const PORT: u32 = 8020;

const TURN: u8 = b'Y';
const REQUEST: u8 = b'R';
const KEEP: u8 = b'S';
const KEPT: u8 = b'K';
const ANSWER: u8 = b'A';
const HEAD: u8 = b'L';
const PIECE: u8 = b'P';
/// The largest frame either side takes.
const MAX_FRAME: usize = 16 << 20;

/// How long a deposit's owner waits, after asking the network to close it,
/// before taking it back.
const CLOSE_GRACE: u64 = 900;
/// Each request through Tor, from connecting to the last byte.
const REQUEST_LIMIT: Duration = Duration::from_secs(180);
/// Maximum time to establish a SOCKS5 + TLS connection over Tor so a dead exit
/// fails fast instead of stalling for 3 minutes.
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
/// Per-attempt timeout for short JSON-RPC calls over Tor (balance / channel state).
const RPC_LIMIT: Duration = Duration::from_secs(25);
/// Fast probe timeout for Boundless HTTP `/setup` and `/v1/models` during wallet
/// reads so emergency on-chain Withdraw stays responsive if Boundless is down.
const PROVIDER_PROBE_LIMIT: Duration = Duration::from_secs(10);
/// The least balance a first deposit needs, checked before anything reaches
/// the provider: its suggested deposit, 1 USDC.e on 14 November 2026. The
/// toolkit opens and tops up each deposit at the size the provider's
/// challenge suggests, and at this size only when one suggests none.
const DEPOSIT: u128 = 1_000_000;

/// Optional opt-in HTTP `User-Agent` sent ONLY on Boundless inference requests
/// when the user explicitly enables Boundless attribution in Settings (off by
/// default; blocked in `On this Mac only` and `zkAPI only`). Never sent on
/// Tempo/Base/Arc RPCs, Venice, or zkAPI.
const BOUNDLESS_USER_AGENT: &str = "Cloak";

/// The only header names a Venice request carries: the key, the wallet's
/// sign-in, a top-up's payment and the body's type.
const VENICE_HEADERS: [&str; 4] = [
    "authorization",
    "sign-in-with-x",
    "payment-signature",
    "content-type",
];
/// The only header names a Surplus Intelligence request carries: buyer API key,
/// x402 payment signature, routing/privacy controls, and body content type.
const SURPLUS_HEADERS: [&str; 9] = [
    "authorization",
    "content-type",
    "accept",
    "payment-signature",
    "x-si-require",
    "x-si-route-objective",
    "x-si-route-tolerance-pct",
    "x-si-support-hint",
    "x-min-discount",
];
/// The start of every message `venice_sign` signs: Venice's sign-in.
const VENICE_SIGN_IN: &str = "api.venice.ai wants you to sign in with your Ethereum account:\n";
/// USDC on Base, the one token `venice_typed` signs for and `venice_funds`
/// reads.
const BASE_USDC: Address = address!("833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
/// Official Venice ecosystem ERC-20 contracts on Base Mainnet (all 18 decimals).
const BASE_VVV: Address = address!("acfE6019Ed1A7Dc6f7B508C02d1b04ec88cC21bf");
const BASE_SVVV: Address = address!("321b7ff75154472B18EDb199033fF4D116F340Ff");
const BASE_DIEM: Address = address!("F4d97F2da56e8c3098f3a8D538DB630A2606a024");
const BASE_CHAIN: u64 = 8453;
/// Canonical Uniswap Permit2 contract deployed via CREATE2 on Base Mainnet.
const PERMIT2_ADDRESS: Address = address!("000000000022D473030F116dDEE9F6B43aC78BA3");
/// Canonical x402 v2 `x402UptoPermit2Proxy` contract on Base Mainnet.
const X402_UPTO_PERMIT2_PROXY: Address = address!("4020A4f3b7b90ccA423B9fabCc0CE57C6C240002");
/// Hard upper bound ($1,000,000 USDC) on a single explicit Permit2 approval.
const SURPLUS_PERMIT2_MAX_APPROVAL_MICROS: u128 = 1_000_000_000_000;
/// Minimum Base ETH balance (0.00001 ETH = 10^13 wei) required before broadcasting
/// a one-time Base USDC `approve(Permit2)` transaction.
const BASE_PERMIT2_MIN_GAS_WEI: u128 = 10_000_000_000_000;
/// Tor-accessible Tempo Mainnet JSON-RPC endpoint (chain 4217).
/// Tempo's default `rpc.tempo.xyz` sits behind Cloudflare and returns HTTP 403
/// on Tor exit nodes, preventing balance reads and channel opens over Tor.
const TEMPO_RPC_URL: &str = "https://tempo.drpc.org";
const TEMPO_RPC_FALLBACK: &str = "https://tempo-mainnet.drpc.org";
/// Tor-accessible Base Mainnet JSON-RPC endpoints (chain 8453).
/// `mainnet.base.org` intermittently returns HTTP 403 on Tor exit nodes, so
/// `funds()` tries Tor-friendly public Base RPCs in order before falling back.
const BASE_RPC_URL: &str = "https://base.drpc.org";
const BASE_RPC_FALLBACKS: [&str; 4] = [
    BASE_RPC_URL,
    "https://base.public.blockpi.network/v1/rpc/public",
    "https://1rpc.io/base",
    "https://mainnet.base.org",
];

/// Where the sender's requests go: the provider's MPP root, the Tempo
/// network's RPC, Venice's API origin, Surplus Intelligence's API origin,
/// Base's RPC and an optional Tor SOCKS5 port (`Some` in the Linux guest,
/// `None` for direct host mode on macOS).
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

    /// Direct HTTPS (no Tor SOCKS5 proxy) for optional fast host-side Token
    /// Inference on macOS.
    pub fn direct() -> Self {
        Self {
            provider: "https://api.inference.boundless.network/mpp".into(),
            rpc: TEMPO_RPC_URL.into(),
            venice: "https://api.venice.ai".into(),
            surplus: "https://api.surplusintelligence.ai".into(),
            base: BASE_RPC_URL.into(),
            tor: None,
        }
    }

    fn chat(&self) -> String {
        format!("{}/v1/chat/completions", self.provider)
    }

    fn build_client(
        &self,
        identity: &str,
        connect: Duration,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<reqwest::Client, Stop> {
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect)
            .timeout(timeout);
        if let Some(ua) = user_agent {
            builder = builder.user_agent(ua);
        }
        if let Some(tor) = self.tor {
            let proxy = reqwest::Proxy::all(format!("socks5h://{identity}:cloak@{tor}"))?;
            builder = builder.proxy(proxy);
        }
        Ok(builder.build()?)
    }

    /// A client whose connections go through Tor as `identity` when `self.tor`
    /// is set (with names resolved by Tor), or directly when `self.tor` is
    /// `None`; no proxy from the environment, no redirect followed and no
    /// extra headers beyond what HTTP needs.
    fn client(&self, identity: &str) -> Result<reqwest::Client, Stop> {
        self.build_client(identity, CONNECT_LIMIT, REQUEST_LIMIT, None)
    }

    /// Client for Boundless `/v1/chat/completions` requests: identical to
    /// [`Self::client`] when `attribute_cloak` is `false` (no `User-Agent`),
    /// and sets `User-Agent: Cloak` ONLY when `attribute_cloak` is `true`.
    fn boundless_client(&self, identity: &str, attribute_cloak: bool) -> Result<reqwest::Client, Stop> {
        let ua = attribute_cloak.then_some(BOUNDLESS_USER_AGENT);
        self.build_client(identity, CONNECT_LIMIT, REQUEST_LIMIT, ua)
    }

    /// Shorter-timeout client for JSON-RPC reads so fallback RPCs can all
    /// be tried quickly if one endpoint or Tor exit stalls.
    fn rpc_client(&self, identity: &str) -> Result<reqwest::Client, Stop> {
        self.build_client(identity, CONNECT_LIMIT, RPC_LIMIT, None)
    }

    fn probe_client(&self, identity: &str) -> Result<reqwest::Client, Stop> {
        self.build_client(identity, PROVIDER_PROBE_LIMIT, PROVIDER_PROBE_LIMIT, None)
    }

    fn rpc(&self, client: &reqwest::Client) -> Result<RootProvider<TempoNetwork>, Stop> {
        let url = self
            .rpc
            .parse()
            .map_err(|e| Stop::failed(format!("RPC address: {e}")))?;
        Ok(ProviderBuilder::<_, _, TempoNetwork>::default()
            .connect_client(ClientBuilder::default().http_with_client(client.clone(), url)))
    }

    /// The toolkit's session payer for `signer`, paying in USDC.e only, its
    /// RPC through `rpc` and its requests to the provider through `client`.
    /// No most per deposit: the toolkit's only one caps what a deposit pays
    /// in all, and the balance is the limit.
    fn session(
        &self,
        signer: PrivateKeySigner,
        client: &reqwest::Client,
        rpc: &reqwest::Client,
        keep: Arc<dyn ChannelStore>,
    ) -> Result<TempoSessionProvider, Stop> {
        let origin = self
            .provider
            .parse()
            .map_err(|e| Stop::failed(format!("provider address: {e}")))?;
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

fn usdc() -> Address {
    USDC.parse().expect("the toolkit's USDC.e address")
}

/// A fresh SOCKS user name for traffic that belongs to no conversation, so
/// Tor gives it a circuit of its own.
fn fresh() -> String {
    hex(B256::random().as_slice())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A conversation's SOCKS user name: 32 bytes of hex.
fn is_identity(identity: &str) -> bool {
    identity.len() == 64 && identity.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What the host asks.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// A new wallet key, made by the toolkit's own key code.
    Create,
    /// The wallet's balance and the least a first deposit needs, whether the
    /// provider's setup still names the network and token, the models and
    /// their prices, and the deposit's state on the network.
    Wallet {
        address: Address,
        deposit: Option<Deposit>,
    },
    /// The provider's list of models, as it gives it.
    Models,
    Send(Send),
    /// Closes the deposit with the provider, which refunds what is unspent.
    Close {
        key: B256,
        deposit: Deposit,
        model: String,
    },
    /// The network's own close, without the provider: the first press asks
    /// to close, one after the grace period takes the deposit back.
    Withdraw {
        key: B256,
        deposit: Deposit,
    },
    Venice(Venice),
    /// The EIP-191 signature of a Venice sign-in by `key`. No network.
    VeniceSign {
        key: B256,
        message: String,
    },
    /// The EIP-712 signature by `key` of `typed`, `eth_signTypedData_v4`
    /// JSON for a transfer of USDC on Base (EIP-3009's
    /// TransferWithAuthorization), and of nothing else. No network.
    VeniceTyped {
        key: B256,
        typed: String,
    },
    /// The address's USDC on Base.
    VeniceFunds {
        address: Address,
    },
    /// Read-only on-chain Base holdings (`VVV`, `sVVV`, and liquid `DIEM`, 18 decimals).
    VeniceTokens {
        address: Address,
    },
    /// One streaming request to Surplus Intelligence's API, sent over Tor as
    /// `identity` (or direct HTTPS in host mode).
    Surplus(Surplus),
    /// Base USDC balance, Permit2 allowance, and native Base ETH gas readiness
    /// for Surplus Intelligence x402 `upto` exact-usage billing.
    SurplusPermit2Status {
        address: Address,
    },
    /// Checks on-chain whether a signed Surplus x402 authorization nonce (`exact` EIP-3009
    /// or `upto` Permit2) has already been consumed on Base Mainnet (8453).
    SurplusPaymentNonceStatus {
        address: Address,
        scheme: String,
        nonce: String,
    },
    /// Broadcasts an explicit bounded `BASE_USDC.approve(PERMIT2_ADDRESS, amount)`
    /// on Base Mainnet (chain 8453) to enable (or revoke when `amount == 0`)
    /// Surplus x402 `upto` exact-usage billing.
    SurplusPermit2Approve {
        key: B256,
        amount: Amount,
    },
    /// Signs an x402 v2 `upto` Permit2 `PermitWitnessTransferFrom` EIP-712
    /// authorization strictly pinned to Permit2 + Base USDC + `x402UptoPermit2Proxy`.
    /// No network.
    SurplusPermit2Typed {
        key: B256,
        typed: String,
    },
    /// Live Arc Mainnet (chainID 5042) balances, Circle Gateway unified balances,
    /// and Circle CCTP V2 Arc → Base fee quote.
    ArcStatus {
        address: Address,
    },
    /// Executes a live 6-decimal ERC-20 USDC transfer on Arc Mainnet (5042).
    ArcTransfer {
        key: B256,
        to: Address,
        amount: Amount,
    },
    /// Executes Circle CCTP V2 `TokenMessengerV2.depositForBurn` on Arc (26) or Base (6).
    CircleCctpBurn {
        key: B256,
        #[serde(rename = "sourceDomain")]
        source_domain: u32,
        #[serde(rename = "destinationDomain")]
        destination_domain: u32,
        recipient: Address,
        amount: Amount,
        #[serde(rename = "maxFee")]
        max_fee: Amount,
        #[serde(rename = "minFinalityThreshold")]
        min_finality_threshold: u32,
    },
    /// Polls Circle IRIS v2 for a CCTP V2 burn attestation.
    CircleCctpAttestation {
        #[serde(rename = "sourceDomain")]
        source_domain: u32,
        #[serde(rename = "txHash")]
        tx_hash: B256,
    },
    /// Executes Circle CCTP V2 `MessageTransmitterV2.receiveMessage` on the destination chain.
    CircleCctpMint {
        key: B256,
        #[serde(rename = "destinationDomain")]
        destination_domain: u32,
        message: Bytes,
        attestation: Bytes,
    },
    /// Approves and deposits USDC into Circle `GatewayWallet` on Arc (26) or Base (6).
    CircleGatewayDeposit {
        key: B256,
        #[serde(rename = "sourceDomain")]
        source_domain: u32,
        amount: Amount,
    },
    /// Signs a Circle Gateway EIP-712 `BurnIntent`, requests attestation via `/v1/transfer`,
    /// and optionally calls `GatewayMinter.gatewayMint` on the destination chain.
    CircleGatewayTransfer {
        key: B256,
        #[serde(rename = "sourceDomain")]
        source_domain: u32,
        #[serde(rename = "destinationDomain")]
        destination_domain: u32,
        recipient: Address,
        amount: Amount,
        #[serde(rename = "maxFee")]
        max_fee: Amount,
        #[serde(rename = "enableForwarder", default)]
        enable_forwarder: bool,
        #[serde(rename = "executeMint", default)]
        execute_mint: bool,
    },
    /// Quotes live Circle Gateway base + forwarding fees via `POST /v1/estimate` (no private key).
    CircleGatewayEstimate {
        #[serde(rename = "sourceDomain")]
        source_domain: u32,
        #[serde(rename = "destinationDomain")]
        destination_domain: u32,
        depositor: Address,
        recipient: Address,
        amount: Amount,
        #[serde(rename = "maxFee")]
        max_fee: Amount,
        #[serde(rename = "enableForwarder", default)]
        enable_forwarder: bool,
    },
    /// Queries live Circle Gateway forwarding/settlement status via `GET /v1/transfer/{transferId}`.
    CircleGatewayStatus {
        #[serde(rename = "transferId")]
        transfer_id: String,
    },
    /// Quotes a live Relay.link cross-rail transfer across Arc, Base, Tempo, and Ethereum.
    RelayQuote {
        #[serde(rename = "originChainId")]
        origin_chain_id: u64,
        #[serde(rename = "destinationChainId")]
        destination_chain_id: u64,
        user: Address,
        recipient: Address,
        #[serde(rename = "amountAtomic")]
        amount_atomic: String,
    },
    /// Polls live Relay.link intent settlement status (`GET /intents/status/v3`).
    RelayStatus {
        #[serde(rename = "requestId")]
        request_id: String,
    },
    /// Sends a plain native Arc USDC deposit to a reviewed Relay deposit address (`chainID 5042`).
    RelayArcDeposit {
        key: B256,
        to: Address,
        amount: Amount,
    },
    /// Sends a locally-encoded Tempo `USDC.e` transfer to a reviewed Relay deposit address (`chainID 4217`).
    RelayTempoDeposit {
        key: B256,
        to: Address,
        amount: Amount,
    },
    /// Signs and submits a gasless EIP-3009 Base USDC `ReceiveWithAuthorization` permit to Relay.
    RelayBasePermit {
        key: B256,
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "permitApi")]
        permit_api: String,
        to: Address,
        amount: Amount,
        #[serde(rename = "validAfter")]
        valid_after: u64,
        #[serde(rename = "validBefore")]
        valid_before: u64,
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

/// One request to Venice's API, as the Mac built it, sent through Tor as the
/// conversation's identity. Its answer streams: `L`, `P` frames, then `A`.
#[derive(Deserialize)]
pub struct Venice {
    identity: String,
    method: VeniceMethod,
    url: String,
    headers: BTreeMap<String, String>,
    /// JSON text, as the Mac built it.
    body: Option<String>,
}

/// One request to Surplus Intelligence's API (`https://api.surplusintelligence.ai`),
/// sent through Tor as the conversation's identity. Its answer streams: `L`, `P`
/// frames, then `A`.
#[derive(Deserialize)]
pub struct Surplus {
    identity: String,
    method: VeniceMethod,
    url: String,
    headers: BTreeMap<String, String>,
    /// JSON text, as the Mac built it.
    body: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum VeniceMethod {
    Get,
    Post,
}

alloy::sol! {
    /// EIP-3009's transfer, as USDC's typed data names it.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TransferWithAuthorization {
        address from;
        address to;
        uint256 value;
        uint256 validAfter;
        uint256 validBefore;
        bytes32 nonce;
    }

    /// x402 v2 `upto` Permit2 `TokenPermissions` struct.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TokenPermissions {
        address token;
        uint256 amount;
    }

    /// x402 v2 `upto` Permit2 `Witness` struct binding recipient + facilitator + validAfter.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Witness {
        address to;
        address facilitator;
        uint256 validAfter;
    }

    /// x402 v2 `upto` Permit2 `PermitWitnessTransferFrom` root message.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PermitWitnessTransferFrom {
        TokenPermissions permitted;
        address spender;
        uint256 nonce;
        uint256 deadline;
        Witness witness;
    }

    #[sol(rpc)]
    interface IERC20 {
        function balanceOf(address owner) external view returns (uint256);
        function allowance(address owner, address spender) external view returns (uint256);
        function approve(address spender, uint256 value) external returns (bool);
        function authorizationState(address authorizer, bytes32 nonce) external view returns (bool);
    }

    #[sol(rpc)]
    interface IPermit2 {
        function nonceBitmap(address owner, uint256 wordPos) external view returns (uint256);
    }
}

/// What `surplus_permit2_typed` takes: a PermitWitnessTransferFrom in Uniswap
/// Permit2's domain on Base (no `version` field), spending Base USDC through
/// `x402UptoPermit2Proxy` alone.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Permit2Typed {
    types: Value,
    primary_type: String,
    domain: Permit2Domain,
    message: PermitWitnessTransferFrom,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Permit2Domain {
    name: String,
    chain_id: u64,
    verifying_contract: Address,
}

/// What `venice_typed` takes: a TransferWithAuthorization in USDC's domain
/// on Base, with these types.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Typed {
    types: Value,
    primary_type: String,
    domain: TypedDomain,
    message: TransferWithAuthorization,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TypedDomain {
    name: String,
    version: String,
    chain_id: u64,
    verifying_contract: Address,
}

/// One chat request to the model. The Mac builds its body, with every user
/// message reworded there, and the sender posts those bytes as they are.
#[derive(Deserialize)]
pub struct Send {
    key: B256,
    deposit: Option<Deposit>,
    /// The request body, JSON, as the Mac built it.
    body: String,
    /// The conversation's SOCKS user name.
    identity: String,
    /// Opt-in flag to include `User-Agent: Cloak` on this Boundless request.
    /// Off by default; never enabled under strict Allowed connections profiles.
    #[serde(default)]
    attribute_cloak: bool,
}

/// A token amount in its smallest units, as a decimal string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Amount(pub u128);

impl Serialize for Amount {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Amount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map(Amount)
            .map_err(serde::de::Error::custom)
    }
}

/// The toolkit's stored channel, as the host keeps it: the one deposit.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deposit {
    key: String,
    channel_id: B256,
    cumulative_amount: Amount,
    deposit: Amount,
    descriptor: ChannelDescriptor,
    #[serde(skip_serializing_if = "Option::is_none")]
    settlement_route: Option<SettlementRoute>,
    escrow: Address,
    chain_id: u64,
    opened: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_open: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
}

impl Deposit {
    fn new(key: &str, entry: &StoredChannelEntry) -> Self {
        Self {
            key: key.to_owned(),
            channel_id: entry.channel_id,
            cumulative_amount: Amount(entry.cumulative_amount),
            deposit: Amount(entry.deposit),
            descriptor: entry.descriptor.clone(),
            settlement_route: entry.settlement_route.clone(),
            escrow: entry.escrow,
            chain_id: entry.chain_id,
            opened: entry.opened,
            pending_open: entry.pending_open.clone(),
            origin: entry.origin.clone(),
        }
    }

    fn entry(&self) -> StoredChannelEntry {
        StoredChannelEntry {
            channel_id: self.channel_id,
            cumulative_amount: self.cumulative_amount.0,
            deposit: self.deposit.0,
            descriptor: self.descriptor.clone(),
            settlement_route: self.settlement_route.clone(),
            escrow: self.escrow,
            chain_id: self.chain_id,
            opened: self.opened,
            pending_open: self.pending_open.clone(),
            origin: self.origin.clone(),
        }
    }

    /// Something left to spend, as kept. Whether its opening landed, or it
    /// has closed since, is the network's to say: the toolkit asks it before
    /// paying from the deposit, as it does for one about to open.
    fn usable(&self) -> bool {
        self.deposit > self.cumulative_amount
    }
}

/// Why a request stopped, in one of the few ways the app words for people.
#[derive(Debug, Serialize)]
pub struct Stop {
    code: Code,
    detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    NoFunds,
    WalletRefused,
    ModelUnavailable,
    TorDown,
    TorExitBlocked,
    Failed,
}

impl Stop {
    fn new(code: Code, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    fn failed(detail: impl Into<String>) -> Self {
        Self::new(Code::Failed, detail)
    }

    pub fn code(&self) -> Code {
        self.code
    }
}

/// Whether a connection could not be made or timed out over Tor: a Tor port
/// that refuses, a circuit that cannot be built, or a stalled Tor exit.
fn unreachable(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|e| e.is_connect() || e.is_timeout())
        {
            return true;
        }
        next = error.source();
    }
    false
}

impl From<reqwest::Error> for Stop {
    fn from(error: reqwest::Error) -> Self {
        let code = if unreachable(&error) {
            Code::TorDown
        } else {
            Code::Failed
        };
        Self::new(code, error.to_string())
    }
}

/// Whether a connection could not be established at all (prior to transmitting any bytes).
fn connect_refused(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|e| e.is_connect())
        {
            return true;
        }
        next = error.source();
    }
    false
}

impl Stop {
    /// A reqwest error from a Venice request, in words without its address.
    ///
    /// Only a pre-send connection error (`is_connect`) maps to `Code::TorDown` (`sent: false`).
    /// Post-send read timeouts map to `Code::Failed` (`sent: true`) so `VeniceTopUpGuard`
    /// always arms when a signed EIP-3009 transfer may already have reached Venice.
    fn venice(error: reqwest::Error) -> Self {
        let stripped = error.without_url();
        let code = if connect_refused(&stripped) {
            Code::TorDown
        } else {
            Code::Failed
        };
        Self::new(code, stripped.to_string())
    }
}

impl From<MppError> for Stop {
    fn from(error: MppError) -> Self {
        let code = match &error {
            MppError::InsufficientBalance(_)
            | MppError::Tempo(TempoClientError::InsufficientBalance { .. }) => Code::NoFunds,
            MppError::PaymentRequired { .. }
            | MppError::VerificationFailed(_)
            | MppError::PaymentActionRequired(_) => Code::WalletRefused,
            _ if unreachable(&error) => Code::TorDown,
            _ => Code::Failed,
        };
        Self::new(code, error.to_string())
    }
}

impl From<HttpError> for Stop {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Payment(error) => error.into(),
            HttpError::Request(error) => error.into(),
            error => Self::failed(error.to_string()),
        }
    }
}

impl From<alloy::transports::TransportError> for Stop {
    fn from(error: alloy::transports::TransportError) -> Self {
        let code = if unreachable(&error) {
            Code::TorDown
        } else {
            Code::Failed
        };
        Self::new(code, error.to_string())
    }
}

impl From<alloy::contract::Error> for Stop {
    fn from(error: alloy::contract::Error) -> Self {
        let code = if unreachable(&error) {
            Code::TorDown
        } else {
            Code::Failed
        };
        Self::new(code, error.to_string())
    }
}

/// One connection's frames.
pub struct Frames<S> {
    stream: S,
}

impl<S: Read + Write> Frames<S> {
    pub fn new(stream: S) -> Self {
        Self { stream }
    }

    /// The next frame, or None once the other side has closed.
    pub fn read(&mut self) -> io::Result<Option<(u8, Vec<u8>)>> {
        let mut head = [0; 5];
        match self.stream.read_exact(&mut head) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            result => result?,
        }
        let length = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        if length > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame too large",
            ));
        }
        let mut payload = vec![0; length];
        self.stream.read_exact(&mut payload)?;
        Ok(Some((head[0], payload)))
    }

    pub fn write(&mut self, kind: u8, payload: &[u8]) -> io::Result<()> {
        let length = u32::try_from(payload.len())
            .ok()
            .filter(|&length| length as usize <= MAX_FRAME)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
        let mut frame = Vec::with_capacity(5 + payload.len());
        frame.push(kind);
        frame.extend(length.to_be_bytes());
        frame.extend(payload);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }
}

/// Serves one connection: gives it its turn, runs its request and answers.
/// Returns the request's name and how it ended, for the log.
pub fn serve<S: Read + Write + std::marker::Send + 'static>(
    runtime: &tokio::runtime::Runtime,
    network: &Network,
    stream: S,
) -> io::Result<(&'static str, &'static str)> {
    let frames = Arc::new(Mutex::new(Frames::new(stream)));
    frames.lock().unwrap().write(TURN, &[])?;
    let request = match frames.lock().unwrap().read()? {
        Some((REQUEST, payload)) => payload,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a request",
            ))
        }
    };
    let (name, result) = match serde_json::from_slice::<Request>(&request) {
        Ok(request) => (
            request.name(),
            runtime.block_on(run(network, request, frames.clone())),
        ),
        // Where it stopped reading, never what it read, which may be a key.
        Err(error) => (
            "unreadable",
            Err(Stop::failed(format!(
                "unreadable request at line {} column {}",
                error.line(),
                error.column()
            ))),
        ),
    };
    let (outcome, reply) = match result {
        Ok(value) => ("ok", json!({ "ok": value })),
        Err(stop) => (code_name(stop.code), json!({ "stop": stop })),
    };
    frames
        .lock()
        .unwrap()
        .write(ANSWER, &serde_json::to_vec(&reply)?)?;
    Ok((name, outcome))
}

fn code_name(code: Code) -> &'static str {
    match code {
        Code::NoFunds => "no_funds",
        Code::WalletRefused => "wallet_refused",
        Code::ModelUnavailable => "model_unavailable",
        Code::TorDown => "tor_down",
        Code::TorExitBlocked => "tor_exit_blocked",
        Code::Failed => "failed",
    }
}

async fn run<S: Read + Write + std::marker::Send + 'static>(
    network: &Network,
    request: Request,
    frames: Arc<Mutex<Frames<S>>>,
) -> Result<Value, Stop> {
    match request {
        Request::Create => {
            let signer = PrivateKeySigner::random();
            Ok(json!({ "key": signer.to_bytes(), "address": signer.address() }))
        }
        Request::Wallet { address, deposit } => wallet(network, address, deposit).await,
        Request::Models => {
            let models = listed(&network.client(&fresh())?, network).await?;
            Ok(json!({ "models": models }))
        }
        Request::Send(send) => {
            let keep = Keep::new(send.deposit.clone(), frames);
            send.run(network, keep).await
        }
        Request::Close {
            key,
            deposit,
            model,
        } => close(network, key, deposit, &model, frames).await,
        Request::Withdraw { key, deposit } => withdraw(network, key, deposit).await,
        Request::Venice(venice) => venice.run(network, frames).await,
        Request::Surplus(surplus) => surplus.run(network, frames).await,
        Request::SurplusPermit2Status { address } => surplus_permit2_status(network, address).await,
        Request::SurplusPaymentNonceStatus {
            address,
            scheme,
            nonce,
        } => surplus_payment_nonce_status(network, address, &scheme, &nonce).await,
        Request::SurplusPermit2Approve { key, amount } => {
            surplus_permit2_approve(network, key, amount).await
        }
        Request::SurplusPermit2Typed { key, typed } => {
            let typed = serde_json::from_str::<Permit2Typed>(&typed)
                .ok()
                .filter(Permit2Typed::is_surplus_permit2_upto_on_base)
                .ok_or_else(|| {
                    Stop::failed(
                        "the typed data is not a Surplus x402 upto Permit2 USDC authorization on Base",
                    )
                })?;
            let hash = typed.message.eip712_signing_hash(&permit2_on_base());
            let signature = signer(key)?
                .sign_hash_sync(&hash)
                .map_err(|e| Stop::failed(e.to_string()))?;
            Ok(json!({ "signature": format!("0x{}", hex(&signature.as_bytes())) }))
        }
        Request::VeniceSign { key, message } => {
            if !message.starts_with(VENICE_SIGN_IN) {
                return Err(Stop::failed("the message is not a Venice sign-in"));
            }
            let signature = signer(key)?
                .sign_message_sync(message.as_bytes())
                .map_err(|e| Stop::failed(e.to_string()))?;
            Ok(json!({ "signature": format!("0x{}", hex(&signature.as_bytes())) }))
        }
        Request::VeniceTyped { key, typed } => {
            let typed = serde_json::from_str::<Typed>(&typed)
                .ok()
                .filter(Typed::is_usdc_transfer_on_base)
                .ok_or_else(|| Stop::failed("the typed data is not a USDC transfer on Base"))?;
            let hash = typed.message.eip712_signing_hash(&usdc_on_base());
            let signature = signer(key)?
                .sign_hash_sync(&hash)
                .map_err(|e| Stop::failed(e.to_string()))?;
            Ok(json!({ "signature": format!("0x{}", hex(&signature.as_bytes())) }))
        }
        Request::VeniceFunds { address } => funds(network, address).await,
        Request::VeniceTokens { address } => venice_tokens(network, address).await,
        Request::ArcStatus { address } => arc::arc_status(network, address).await,
        Request::ArcTransfer { key, to, amount } => arc::arc_transfer(network, key, to, amount).await,
        Request::CircleCctpBurn {
            key,
            source_domain,
            destination_domain,
            recipient,
            amount,
            max_fee,
            min_finality_threshold,
        } => {
            arc::circle_cctp_burn(
                network,
                key,
                source_domain,
                destination_domain,
                recipient,
                amount,
                max_fee,
                min_finality_threshold,
            )
            .await
        }
        Request::CircleCctpAttestation {
            source_domain,
            tx_hash,
        } => arc::circle_cctp_attestation(network, source_domain, tx_hash).await,
        Request::CircleCctpMint {
            key,
            destination_domain,
            message,
            attestation,
        } => arc::circle_cctp_mint(network, key, destination_domain, message, attestation).await,
        Request::CircleGatewayDeposit {
            key,
            source_domain,
            amount,
        } => arc::circle_gateway_deposit(network, key, source_domain, amount).await,
        Request::CircleGatewayTransfer {
            key,
            source_domain,
            destination_domain,
            recipient,
            amount,
            max_fee,
            enable_forwarder,
            execute_mint,
        } => {
            arc::circle_gateway_transfer(
                network,
                key,
                source_domain,
                destination_domain,
                recipient,
                amount,
                max_fee,
                enable_forwarder,
                execute_mint,
            )
            .await
        }
        Request::CircleGatewayEstimate {
            source_domain,
            destination_domain,
            depositor,
            recipient,
            amount,
            max_fee,
            enable_forwarder,
        } => {
            arc::circle_gateway_estimate(
                network,
                source_domain,
                destination_domain,
                depositor,
                recipient,
                amount,
                max_fee,
                enable_forwarder,
            )
            .await
        }
        Request::CircleGatewayStatus { transfer_id } => {
            arc::circle_gateway_status(network, &transfer_id).await
        }
        Request::RelayQuote {
            origin_chain_id,
            destination_chain_id,
            user,
            recipient,
            amount_atomic,
        } => {
            relay::relay_quote(
                network,
                origin_chain_id,
                destination_chain_id,
                user,
                recipient,
                &amount_atomic,
            )
            .await
        }
        Request::RelayStatus { request_id } => relay::relay_status(network, &request_id).await,
        Request::RelayArcDeposit { key, to, amount } => {
            relay::relay_arc_deposit(network, key, to, amount).await
        }
        Request::RelayTempoDeposit { key, to, amount } => {
            relay::relay_tempo_deposit(network, key, to, amount).await
        }
        Request::RelayBasePermit {
            key,
            request_id,
            permit_api,
            to,
            amount,
            valid_after,
            valid_before,
            nonce,
        } => {
            relay::relay_base_permit(
                network,
                key,
                &request_id,
                &permit_api,
                to,
                amount,
                valid_after,
                valid_before,
                nonce,
            )
            .await
        }
    }
}

fn signer(key: B256) -> Result<PrivateKeySigner, Stop> {
    PrivateKeySigner::from_bytes(&key).map_err(|e| Stop::failed(e.to_string()))
}

/// USDC's EIP-712 domain on Base.
fn usdc_on_base() -> Eip712Domain {
    Eip712Domain::new(
        Some("USD Coin".into()),
        Some("2".into()),
        Some(U256::from(BASE_CHAIN)),
        Some(BASE_USDC),
        None,
    )
}

impl Typed {
    fn is_usdc_transfer_on_base(&self) -> bool {
        self.primary_type == "TransferWithAuthorization"
            && self.domain
                == TypedDomain {
                    name: "USD Coin".into(),
                    version: "2".into(),
                    chain_id: BASE_CHAIN,
                    verifying_contract: BASE_USDC,
                }
            && self.types
                == json!({
                    "EIP712Domain": [
                        { "name": "name", "type": "string" },
                        { "name": "version", "type": "string" },
                        { "name": "chainId", "type": "uint256" },
                        { "name": "verifyingContract", "type": "address" },
                    ],
                    "TransferWithAuthorization": [
                        { "name": "from", "type": "address" },
                        { "name": "to", "type": "address" },
                        { "name": "value", "type": "uint256" },
                        { "name": "validAfter", "type": "uint256" },
                        { "name": "validBefore", "type": "uint256" },
                        { "name": "nonce", "type": "bytes32" },
                    ],
                })
    }
}

/// Canonical Uniswap Permit2 EIP-712 domain on Base (chain 8453; intentionally has NO `version`).
fn permit2_on_base() -> Eip712Domain {
    Eip712Domain::new(
        Some("Permit2".into()),
        None,
        Some(U256::from(BASE_CHAIN)),
        Some(PERMIT2_ADDRESS),
        None,
    )
}

impl Permit2Typed {
    fn is_surplus_permit2_upto_on_base(&self) -> bool {
        self.primary_type == "PermitWitnessTransferFrom"
            && self.domain
                == Permit2Domain {
                    name: "Permit2".into(),
                    chain_id: BASE_CHAIN,
                    verifying_contract: PERMIT2_ADDRESS,
                }
            && self.types
                == json!({
                    "EIP712Domain": [
                        { "name": "name", "type": "string" },
                        { "name": "chainId", "type": "uint256" },
                        { "name": "verifyingContract", "type": "address" },
                    ],
                    "PermitWitnessTransferFrom": [
                        { "name": "permitted", "type": "TokenPermissions" },
                        { "name": "spender", "type": "address" },
                        { "name": "nonce", "type": "uint256" },
                        { "name": "deadline", "type": "uint256" },
                        { "name": "witness", "type": "Witness" },
                    ],
                    "TokenPermissions": [
                        { "name": "token", "type": "address" },
                        { "name": "amount", "type": "uint256" },
                    ],
                    "Witness": [
                        { "name": "to", "type": "address" },
                        { "name": "facilitator", "type": "address" },
                        { "name": "validAfter", "type": "uint256" },
                    ],
                })
            && self.message.permitted.token == BASE_USDC
            && !self.message.permitted.amount.is_zero()
            && self.message.spender == X402_UPTO_PERMIT2_PROXY
            && !self.message.witness.to.is_zero()
            && !self.message.witness.facilitator.is_zero()
            && self.message.deadline > self.message.witness.validAfter
    }
}

/// Clamps an arbitrary ERC-20 `uint256` allowance (including `uint256::MAX` infinite
/// third-party approvals) to `u64::MAX` so Swift (`UInt64`) and Windows (`u64`)
/// micro-USDC decoders never overflow or fail with `DecodingError.dataCorrupted`.
pub(crate) fn clamp_allowance_u64(allowance: U256) -> u128 {
    u128::from(u64::try_from(allowance).unwrap_or(u64::MAX))
}

/// Computes the Uniswap Permit2 unordered nonce bitmap `(wordPos, bitPos)` for `nonce`.
pub fn permit2_nonce_word_and_bit(nonce: U256) -> (U256, u8) {
    let word_pos = nonce >> 8;
    let bit_pos = (nonce & U256::from(0xffu8)).to::<u8>();
    (word_pos, bit_pos)
}

/// Adds 25% fee headroom above spot `eth_gasPrice` so Tempo transactions do not
/// stall or drop when the base fee rises between estimate and inclusion.
pub(crate) fn tempo_fee_with_headroom(price: u128) -> u128 {
    let bumped = price.saturating_mul(125) / 100;
    bumped.max(price)
}

/// Reads Base USDC balance, Base USDC Permit2 allowance, and Base native ETH gas balance
/// over Tor (with fallback Base RPCs).
async fn surplus_permit2_status(network: &Network, address: Address) -> Result<Value, Stop> {
    let urls: Vec<&str> = if network.base == BASE_RPC_URL {
        BASE_RPC_FALLBACKS.to_vec()
    } else {
        vec![network.base.as_str()]
    };
    let mut last_err = None;
    for raw_url in urls {
        let url = raw_url
            .parse()
            .map_err(|e| Stop::failed(format!("Base RPC address: {e}")))?;
        let base: RootProvider = ProviderBuilder::default().connect_client(
            ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url),
        );
        let usdc = IERC20::new(BASE_USDC, &base);
        let balance_res = usdc.balanceOf(address).call().await;
        let allowance_res = usdc.allowance(address, PERMIT2_ADDRESS).call().await;
        let eth_res = base.get_balance(address).await;
        match (balance_res, allowance_res, eth_res) {
            (Ok(balance), Ok(allowance), Ok(eth_wei)) => {
                let usdc_units = u128::try_from(balance)
                    .map_err(|_| Stop::failed("Base USDC balance exceeds u128"))?;
                // Clamp huge (e.g. uint256::MAX) third-party allowances safely to u64::MAX.
                let allowance_units = clamp_allowance_u64(allowance);
                let has_min_gas = eth_wei >= U256::from(BASE_PERMIT2_MIN_GAS_WEI);
                return Ok(json!({
                    "usdcBalance": Amount(usdc_units),
                    "permit2Allowance": Amount(allowance_units),
                    "ethBalanceWei": eth_wei.to_string(),
                    "hasMinimumGas": has_min_gas,
                }));
            }
            (Err(e), _, _) | (_, Err(e), _) => last_err = Some(Stop::from(e)),
            (_, _, Err(e)) => last_err = Some(Stop::failed(format!("Base ETH balance read: {e}"))),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

/// Checks on-chain whether an x402 authorization nonce has been consumed on Base:
/// - `"exact"`: `BASE_USDC.authorizationState(address, bytes32_nonce)`
/// - `"upto"`: `PERMIT2.nonceBitmap(address, nonce >> 8)` bit `(nonce & 0xff)`
async fn surplus_payment_nonce_status(
    network: &Network,
    address: Address,
    scheme: &str,
    nonce: &str,
) -> Result<Value, Stop> {
    let trimmed = nonce.trim();
    let urls: Vec<&str> = if network.base == BASE_RPC_URL {
        BASE_RPC_FALLBACKS.to_vec()
    } else {
        vec![network.base.as_str()]
    };
    let mut last_err = None;
    match scheme {
        "exact" => {
            let parsed_nonce: B256 = trimmed
                .parse()
                .map_err(|e| Stop::failed(format!("invalid EIP-3009 nonce: {e}")))?;
            for raw_url in urls {
                let url = raw_url
                    .parse()
                    .map_err(|e| Stop::failed(format!("Base RPC address: {e}")))?;
                let base: RootProvider = ProviderBuilder::default().connect_client(
                    ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url),
                );
                match IERC20::new(BASE_USDC, &base)
                    .authorizationState(address, parsed_nonce)
                    .call()
                    .await
                {
                    Ok(used) => return Ok(json!({ "settled": used, "scheme": "exact" })),
                    Err(e) => last_err = Some(Stop::from(e)),
                }
            }
        }
        "upto" => {
            let parsed_nonce = U256::from_str_radix(trimmed, 10)
                .map_err(|e| Stop::failed(format!("invalid Permit2 uint256 nonce: {e}")))?;
            let (word_pos, bit_pos) = permit2_nonce_word_and_bit(parsed_nonce);
            for raw_url in urls {
                let url = raw_url
                    .parse()
                    .map_err(|e| Stop::failed(format!("Base RPC address: {e}")))?;
                let base: RootProvider = ProviderBuilder::default().connect_client(
                    ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url),
                );
                match IPermit2::new(PERMIT2_ADDRESS, &base)
                    .nonceBitmap(address, word_pos)
                    .call()
                    .await
                {
                    Ok(bitmap) => {
                        let used = ((bitmap >> bit_pos) & U256::from(1u8)) != U256::ZERO;
                        return Ok(json!({ "settled": used, "scheme": "upto" }));
                    }
                    Err(e) => last_err = Some(Stop::from(e)),
                }
            }
        }
        other => {
            return Err(Stop::failed(format!("unsupported Surplus nonce scheme '{other}'")));
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

/// Broadcasts an explicit bounded `BASE_USDC.approve(PERMIT2_ADDRESS, amount)` on Base (8453).
/// Requires a small amount of native Base ETH for gas; fails closed if gas is insufficient.
async fn surplus_permit2_approve(
    network: &Network,
    key: B256,
    amount: Amount,
) -> Result<Value, Stop> {
    if amount.0 > SURPLUS_PERMIT2_MAX_APPROVAL_MICROS {
        return Err(Stop::failed(
            "Permit2 approval amount exceeds safety ceiling ($1,000,000 USDC)",
        ));
    }
    let urls: Vec<&str> = if network.base == BASE_RPC_URL {
        BASE_RPC_FALLBACKS.to_vec()
    } else {
        vec![network.base.as_str()]
    };
    let pk_signer = signer(key)?.with_chain_id(Some(BASE_CHAIN));
    let owner = pk_signer.address();
    let wallet = EthereumWallet::from(pk_signer);

    let mut last_err = None;
    for raw_url in urls {
        let url = raw_url
            .parse()
            .map_err(|e| Stop::failed(format!("Base RPC address: {e}")))?;
        let provider = ProviderBuilder::new()
            .wallet(wallet.clone())
            .connect_client(
                ClientBuilder::default().http_with_client(network.client(&fresh())?, url),
            );
        let chain_id = match provider.get_chain_id().await {
            Ok(id) => id,
            Err(e) => {
                last_err = Some(Stop::failed(format!("Base RPC chainId: {e}")));
                continue;
            }
        };
        if chain_id != BASE_CHAIN {
            return Err(Stop::failed(format!(
                "Base RPC reported wrong chainId {chain_id} (expected {BASE_CHAIN})"
            )));
        }
        let eth_wei = match provider.get_balance(owner).await {
            Ok(b) => b,
            Err(e) => {
                last_err = Some(Stop::failed(format!("Base ETH balance check: {e}")));
                continue;
            }
        };
        if eth_wei < U256::from(BASE_PERMIT2_MIN_GAS_WEI) {
            return Err(Stop::failed(
                "Add at least 0.00001 ETH on Base to this wallet to pay one-time Permit2 approval gas",
            ));
        }
        let usdc = IERC20::new(BASE_USDC, &provider);
        let pending = usdc
            .approve(PERMIT2_ADDRESS, U256::from(amount.0))
            .send()
            .await
            .map_err(|e| Stop::failed(format!("Base USDC Permit2 approve send: {e}")))?;
        let tx_hash = *pending.tx_hash();
        let receipt = pending
            .get_receipt()
            .await
            .map_err(|e| Stop::failed(format!("Base USDC Permit2 approve receipt: {e}")))?;
        if !receipt.status() {
            return Err(Stop::failed(format!(
                "Base USDC Permit2 approve reverted on-chain ({tx_hash:#x})"
            )));
        }
        return Ok(json!({
            "txHash": format!("{tx_hash:#x}"),
            "approvedAmount": amount,
        }));
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

/// The address's USDC on Base, read through Tor on an identity of its own.
/// When using the default live Base RPC, falls back across Tor-accessible Base
/// endpoints if an exit node or provider rejects the request.
async fn funds(network: &Network, address: Address) -> Result<Value, Stop> {
    let urls: Vec<&str> = if network.base == BASE_RPC_URL {
        BASE_RPC_FALLBACKS.to_vec()
    } else {
        vec![network.base.as_str()]
    };
    let mut last_err = None;
    for raw_url in urls {
        let url = raw_url
            .parse()
            .map_err(|e| Stop::failed(format!("Base RPC address: {e}")))?;
        let base: RootProvider = ProviderBuilder::default().connect_client(
            ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url),
        );
        match IERC20::new(BASE_USDC, &base).balanceOf(address).call().await {
            Ok(balance) => {
                let units = u128::try_from(balance)
                    .map_err(|_| Stop::failed("Base USDC balance exceeds u128"))?;
                return Ok(json!({ "balance": Amount(units) }));
            }
            Err(error) => last_err = Some(Stop::from(error)),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

async fn venice_tokens(network: &Network, address: Address) -> Result<Value, Stop> {
    let urls: Vec<&str> = if network.base == BASE_RPC_URL {
        BASE_RPC_FALLBACKS.to_vec()
    } else {
        vec![network.base.as_str()]
    };
    let mut last_err = None;
    for raw_url in urls {
        let url = raw_url
            .parse()
            .map_err(|e| Stop::failed(format!("Base RPC address: {e}")))?;
        let base: RootProvider = ProviderBuilder::default().connect_client(
            ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url),
        );
        let vvv_contract = IERC20::new(BASE_VVV, &base);
        let svvv_contract = IERC20::new(BASE_SVVV, &base);
        let diem_contract = IERC20::new(BASE_DIEM, &base);
        let vvv_call = vvv_contract.balanceOf(address);
        let svvv_call = svvv_contract.balanceOf(address);
        let diem_call = diem_contract.balanceOf(address);
        match tokio::try_join!(vvv_call.call(), svvv_call.call(), diem_call.call()) {
            Ok((vvv, svvv, diem)) => {
                return Ok(json!({
                    "vvvWei": vvv.to_string(),
                    "svvvWei": svvv.to_string(),
                    "diemWei": diem.to_string(),
                }));
            }
            Err(error) => last_err = Some(Stop::from(error)),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

impl Venice {
    /// The request, once it is one for Venice's API: the conversation's
    /// identity, the network's Venice origin exactly (https to
    /// api.venice.ai, its own port) with no user name, a path under
    /// /api/v1/, and Venice's header names alone. Nothing has left yet.
    fn request(&self, network: &Network) -> Result<reqwest::Request, Stop> {
        if !is_identity(&self.identity) {
            return Err(Stop::failed(
                "the conversation's identity is not 32 bytes of hex",
            ));
        }
        let venice = reqwest::Url::parse(&network.venice)
            .map_err(|e| Stop::failed(format!("Venice's origin: {e}")))?;
        let url = reqwest::Url::parse(&self.url)
            .ok()
            .filter(|url| {
                url.origin() == venice.origin()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.path().starts_with("/api/v1/")
            })
            .ok_or_else(|| Stop::failed("the address is not Venice's API"))?;
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = VENICE_HEADERS
                .into_iter()
                .find(|allowed| allowed == name)
                .ok_or_else(|| Stop::failed("a header name Venice's requests do not carry"))?;
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| Stop::failed(format!("the {name} header does not read")))?;
            value.set_sensitive(true);
            headers.insert(HeaderName::from_static(name), value);
        }
        let method = match self.method {
            VeniceMethod::Get => reqwest::Method::GET,
            VeniceMethod::Post => reqwest::Method::POST,
        };
        let mut request = reqwest::Request::new(method, url);
        *request.headers_mut() = headers;
        *request.body_mut() = self.body.clone().map(Into::into);
        Ok(request)
    }

    /// Sends the request and hands on Venice's answer as it comes: its
    /// status and headers, then its body. A frame the host does not take
    /// means it has gone: the answer is dropped, which closes its Tor stream.
    async fn run<S: Read + Write>(
        self,
        network: &Network,
        frames: Arc<Mutex<Frames<S>>>,
    ) -> Result<Value, Stop> {
        let request = self.request(network)?;
        let mut response = network
            .client(&self.identity)?
            .execute(request)
            .await
            .map_err(Stop::venice)?;
        let mut headers = BTreeMap::<String, String>::new();
        for (name, value) in response.headers() {
            let value = String::from_utf8_lossy(value.as_bytes());
            headers
                .entry(name.as_str().to_owned())
                .and_modify(|joined| *joined = format!("{joined}, {value}"))
                .or_insert_with(|| value.into_owned());
        }
        let head = json!({ "status": response.status().as_u16(), "headers": headers });
        hand_on(&frames, HEAD, head.to_string().as_bytes())?;
        while let Some(chunk) = response.chunk().await.map_err(Stop::venice)? {
            for piece in chunk.chunks(MAX_FRAME) {
                hand_on(&frames, PIECE, piece)?;
            }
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
        "/v1/models"
            | "/v1/prices"
            | "/v1/chat/completions"
            | "/v1/buyer/me"
            | "/v1/buyer/preferences"
            | "/api/providers"
            | "/api/markets"
            | "/zdr/v1/chat/completions"
    ) {
        return true;
    }
    if let Some(rest) = path.strip_prefix("/v1/requests/") {
        return !rest.is_empty()
            && !rest.contains('/')
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    }
    if let Some(rest) = path.strip_prefix("/api/markets/") {
        return !rest.is_empty()
            && !rest.contains('/')
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    }
    // Optional minimum-discount / ZDR prefixes on chat completions:
    // /min{1..99}/v1/chat/completions, /zdr/min{1..99}/v1/chat/completions,
    // /min{1..99}/zdr/v1/chat/completions.
    if let Some(prefix) = path.strip_suffix("/v1/chat/completions") {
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
                if saw_min || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return false;
                }
                let Ok(pct) = digits.parse::<u8>() else {
                    return false;
                };
                if !(1..=99).contains(&pct) {
                    return false;
                }
                saw_min = true;
            } else {
                return false;
            }
        }
        return saw_zdr || saw_min;
    }
    false
}

impl Surplus {
    /// Strict request validation for Surplus Intelligence's API: exact origin
    /// (`https://api.surplusintelligence.ai`), no userinfo, allowlisted path,
    /// and allowlisted headers only. Nothing leaves the guest on failure.
    fn request(&self, network: &Network) -> Result<reqwest::Request, Stop> {
        if !is_identity(&self.identity) {
            return Err(Stop::failed(
                "the conversation's identity is not 32 bytes of hex",
            ));
        }
        let surplus = reqwest::Url::parse(&network.surplus)
            .map_err(|e| Stop::failed(format!("Surplus's origin: {e}")))?;
        let url = reqwest::Url::parse(&self.url)
            .ok()
            .filter(|url| {
                url.origin() == surplus.origin()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && is_allowed_surplus_path(&self.url, url.path())
            })
            .ok_or_else(|| Stop::failed("the address is not Surplus Intelligence's API"))?;
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = SURPLUS_HEADERS
                .into_iter()
                .find(|allowed| allowed == name)
                .ok_or_else(|| Stop::failed("a header name Surplus requests do not carry"))?;
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| Stop::failed(format!("the {name} header does not read")))?;
            value.set_sensitive(true);
            headers.insert(HeaderName::from_static(name), value);
        }
        let method = match self.method {
            VeniceMethod::Get => reqwest::Method::GET,
            VeniceMethod::Post => reqwest::Method::POST,
        };
        let mut request = reqwest::Request::new(method, url);
        *request.headers_mut() = headers;
        *request.body_mut() = self.body.clone().map(Into::into);
        Ok(request)
    }

    async fn run<S: Read + Write>(
        self,
        network: &Network,
        frames: Arc<Mutex<Frames<S>>>,
    ) -> Result<Value, Stop> {
        let request = self.request(network)?;
        let mut response = network
            .client(&self.identity)?
            .execute(request)
            .await
            .map_err(Stop::venice)?;
        let mut headers = BTreeMap::<String, String>::new();
        for (name, value) in response.headers() {
            let value = String::from_utf8_lossy(value.as_bytes());
            headers
                .entry(name.as_str().to_owned())
                .and_modify(|joined| *joined = format!("{joined}, {value}"))
                .or_insert_with(|| value.into_owned());
        }
        let head = json!({ "status": response.status().as_u16(), "headers": headers });
        hand_on(&frames, HEAD, head.to_string().as_bytes())?;
        while let Some(chunk) = response.chunk().await.map_err(Stop::venice)? {
            for piece in chunk.chunks(MAX_FRAME) {
                hand_on(&frames, PIECE, piece)?;
            }
        }
        Ok(json!({}))
    }
}

/// One frame of an answer on its way.
fn hand_on<S: Read + Write>(
    frames: &Mutex<Frames<S>>,
    kind: u8,
    payload: &[u8],
) -> Result<(), Stop> {
    tokio::task::block_in_place(|| frames.lock().unwrap().write(kind, payload))
        .map_err(|_| Stop::failed("the host has gone"))
}

async fn balance(rpc: &RootProvider<TempoNetwork>, owner: Address) -> Result<u128, Stop> {
    let balance = ITIP20::new(usdc(), rpc).balanceOf(owner).call().await?;
    u128::try_from(balance).map_err(|_| Stop::failed("Tempo balance exceeds u128"))
}

/// Reads the Tempo USDC.e balance, retrying once on a fresh Tor circuit and
/// fallback hostname when using the default live Tempo RPC.
async fn balance_live(network: &Network, rpc: &RootProvider<TempoNetwork>, owner: Address) -> Result<u128, Stop> {
    match balance(rpc, owner).await {
        Ok(amount) => Ok(amount),
        Err(first_err) if network.rpc == TEMPO_RPC_URL => {
            let mut fallback = network.clone();
            fallback.rpc = TEMPO_RPC_FALLBACK.into();
            let retry_rpc = fallback.rpc(&fallback.rpc_client(&fresh())?)?;
            balance(&retry_rpc, owner).await.or(Err(first_err))
        }
        Err(err) => Err(err),
    }
}

/// Reads on-chain channel state, retrying once on a fresh Tor circuit and
/// fallback hostname when using the default live Tempo RPC.
async fn channel_state_live(
    network: &Network,
    rpc: &RootProvider<TempoNetwork>,
    channel_id: B256,
) -> Result<OnChainChannelState, Stop> {
    match read_on_chain_channel_state(rpc, channel_id).await {
        Ok(state) => Ok(state),
        Err(first_err) if network.rpc == TEMPO_RPC_URL => {
            let mut fallback = network.clone();
            fallback.rpc = TEMPO_RPC_FALLBACK.into();
            let retry_rpc = fallback.rpc(&fallback.rpc_client(&fresh())?)?;
            read_on_chain_channel_state(&retry_rpc, channel_id)
                .await
                .map_err(Stop::from)
                .or_else(|_| Err(Stop::from(first_err)))
        }
        Err(err) => Err(Stop::from(err)),
    }
}

#[derive(Deserialize)]
struct Models {
    data: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    pricing: Option<Pricing>,
}

/// US dollars per million tokens.
#[derive(Deserialize, Serialize)]
struct Pricing {
    input: f64,
    output: f64,
}

/// The provider's list of models, as JSON text. Retries once on a fresh Tor
/// circuit if the first exit fails or is blocked.
async fn listed(client: &reqwest::Client, network: &Network) -> Result<String, Stop> {
    let url = format!("{}/v1/models", network.provider);
    match client.get(&url).send().await.and_then(reqwest::Response::error_for_status) {
        Ok(resp) => Ok(resp.text().await?),
        Err(first_err) => {
            let retry = network.rpc_client(&fresh())?;
            match retry.get(&url).send().await.and_then(reqwest::Response::error_for_status) {
                Ok(resp) => Ok(resp.text().await?),
                Err(_) => Err(Stop::from(first_err)),
            }
        }
    }
}

async fn wallet(
    network: &Network,
    address: Address,
    deposit: Option<Deposit>,
) -> Result<Value, Stop> {
    let probe = network.probe_client(&fresh())?;
    let rpc = network.rpc(&network.rpc_client(&fresh())?)?;
    let setup = async {
        let text = probe
            .get(format!("{}/setup", network.provider))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        Ok::<_, Stop>(
            text.contains(&CHAIN_ID.to_string())
                && text.to_lowercase().contains(&USDC.to_lowercase()),
        )
    };
    let models = async {
        let text = probe
            .get(format!("{}/v1/models", network.provider))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let models: Models = serde_json::from_str(&text)
            .map_err(|e| Stop::failed(format!("the provider's models: {e}")))?;
        Ok::<_, Stop>(
            models
                .data
                .into_iter()
                .filter_map(|model| Some(json!({ "id": model.id, "pricing": model.pricing? })))
                .collect::<Vec<_>>(),
        )
    };
    // Run on-chain Tempo balance independently from Boundless HTTP endpoints so
    // unilateral on-chain Withdraw stays available even if Boundless is down.
    let (balance_res, setup_res, models_res) =
        tokio::join!(balance_live(network, &rpc, address), setup, models);
    let balance = balance_res?;
    let (setup, models, provider_unreachable) = match (setup_res, models_res) {
        (Ok(s), Ok(m)) => (s, m, false),
        _ => (false, Vec::new(), true),
    };
    // As the network shows its channel, whether or not its opening was known
    // to have landed when it was kept.
    let deposit = match deposit {
        Some(deposit) => {
            let state = channel_state_live(network, &rpc, deposit.channel_id).await?;
            json!({
                "deposit": Amount(state.deposit),
                "spent": deposit.cumulative_amount,
                "closeRequestedAt": state.close_requested_at,
                "withdrawAt": (state.close_requested_at > 0).then(|| state.close_requested_at + CLOSE_GRACE),
                // Closed on the network: the host forgets it. Never while
                // its opening may still land, which would leave funds in a
                // channel the Mac has no record of; that one is the
                // toolkit's to forget, when it next pays.
                "gone": state.deposit == 0 && deposit.pending_open.is_none(),
            })
        }
        None => Value::Null,
    };
    let mut out = json!({
        "balance": Amount(balance),
        "least": Amount(DEPOSIT),
        "setup": setup,
        "models": models,
        "deposit": deposit,
    });
    if provider_unreachable {
        out["providerUnreachable"] = json!(true);
    }
    Ok(out)
}

impl Send {
    async fn run<S: Read + Write + std::marker::Send + 'static>(
        self,
        network: &Network,
        keep: Keep<S>,
    ) -> Result<Value, Stop> {
        if !is_identity(&self.identity) {
            return Err(Stop::failed(
                "the conversation's identity is not 32 bytes of hex",
            ));
        }
        let signer = signer(self.key)?;
        let rpc = network.client(&fresh())?;
        // Without a kept deposit with something left, a new one needs the
        // balance: checked before anything reaches the provider.
        if !self.deposit.as_ref().is_some_and(Deposit::usable)
            && balance(&network.rpc(&rpc)?, signer.address()).await? < DEPOSIT
        {
            return Err(Stop::new(Code::NoFunds, "the balance is below one deposit"));
        }
        let client = network.boundless_client(&self.identity, self.attribute_cloak)?;
        let payer = network.session(signer, &client, &rpc, Arc::new(keep))?;
        let response = client
            .post(network.chat())
            .header("Accept-Payment", "tempo/session")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(self.body)
            .send_with_payment(&payer)
            .await?;
        answer(response).await
    }
}

#[derive(Deserialize)]
struct Problem {
    error: Option<ProblemDetail>,
}

#[derive(Deserialize)]
struct ProblemDetail {
    code: Option<Value>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// The provider's completion, as JSON text, or why there is none. The Mac
/// reads the answer from it.
async fn answer(response: reqwest::Response) -> Result<Value, Stop> {
    let status = response.status();
    if !status.is_success() {
        let has_cf_mitigated = response.headers().contains_key("cf-mitigated");
        let body = response.bytes().await.unwrap_or_default();
        let problem = serde_json::from_slice::<Problem>(&body)
            .ok()
            .and_then(|p| p.error);
        let code = problem
            .as_ref()
            .and_then(|p| p.code.as_ref())
            .map(Value::to_string)
            .unwrap_or_default();
        let kind = problem.and_then(|p| p.kind).unwrap_or_default();
        let detail = format!("the provider answered {status} {code} {kind}");
        let raw_prefix = String::from_utf8_lossy(&body[..body.len().min(512)]).to_lowercase();
        let looks_like_waf = has_cf_mitigated
            || (520..=526).contains(&status.as_u16())
            || (status.as_u16() == 403
                && code.is_empty()
                && (raw_prefix.trim_start().starts_with("<!doctype")
                    || raw_prefix.trim_start().starts_with("<html")
                    || raw_prefix.contains("cloudflare")
                    || raw_prefix.contains("just a moment")));
        if looks_like_waf {
            return Err(Stop::new(Code::TorExitBlocked, detail));
        }
        return Err(match status.as_u16() {
            403 if code.contains("model_access_required") => {
                Stop::new(Code::ModelUnavailable, detail)
            }
            404 => Stop::new(Code::ModelUnavailable, detail),
            401 | 402 | 403 => Stop::new(Code::WalletRefused, detail),
            _ => Stop::failed(detail),
        });
    }
    Ok(json!({ "completion": response.text().await? }))
}

/// Closes the deposit with the provider. A cooperative close needs one of
/// the provider's session challenges, which an unpaid request with made-up
/// text brings; the close then carries the toolkit's final voucher, for
/// what this wallet has authorized, and the provider refunds the rest. The
/// host forgets the deposit once the network shows it closed.
async fn close<S: Read + Write + std::marker::Send + 'static>(
    network: &Network,
    key: B256,
    deposit: Deposit,
    model: &str,
    frames: Arc<Mutex<Frames<S>>>,
) -> Result<Value, Stop> {
    let signer = signer(key)?;
    let client = network.client(&fresh())?;
    let rpc = network.client(&fresh())?;
    let (channel, spent) = (deposit.channel_id.to_string(), deposit.cumulative_amount.0);
    let payer = network.session(
        signer,
        &client,
        &rpc,
        Arc::new(Keep::new(Some(deposit), frames)),
    )?;
    let probe_model = |m: &str| {
        client
            .post(network.chat())
            .header("Accept-Payment", "tempo/session")
            .json(&json!({ "model": m, "messages": [{ "role": "user", "content": "Hello" }], "stream": false }))
            .send()
    };
    let extract_challenge = |resp: &reqwest::Response| {
        parse_www_authenticate_all_bytes(
            resp.headers()
                .get_all(reqwest::header::WWW_AUTHENTICATE)
                .iter()
                .map(|value| value.as_bytes()),
        )
        .into_iter()
        .filter_map(Result::ok)
        .find(|challenge| {
            challenge.method.as_str() == "tempo" && challenge.intent.as_str() == "session"
        })
    };
    let mut probe = probe_model(model).await?;
    let mut challenge = extract_challenge(&probe);
    // If the user's selected model was delisted/unavailable, fall back to the
    // first currently listed model so cooperative Close still succeeds.
    if challenge.is_none() {
        if let Ok(raw) = listed(&client, network).await {
            if let Ok(models) = serde_json::from_str::<Models>(&raw) {
                if let Some(alt) = models.data.iter().find(|m| m.id != model) {
                    if let Ok(retry_probe) = probe_model(&alt.id).await {
                        probe = retry_probe;
                        challenge = extract_challenge(&probe);
                    }
                }
            }
        }
    }
    let challenge = challenge.ok_or_else(|| {
        Stop::failed(format!(
            "the provider answered {} with no session challenge",
            probe.status()
        ))
    })?;
    if !payer.restore(&challenge).await? {
        return Err(Stop::failed("the deposit is not open on the network"));
    }
    let credential = payer
        .close_credential_at_for_challenge(&challenge, &channel, spent)
        .await?;
    let closed = client
        .post(network.chat())
        .header(
            reqwest::header::AUTHORIZATION,
            format_authorization(&credential)?,
        )
        .send()
        .await?;
    if !closed.status().is_success() {
        return Err(Stop::failed(format!(
            "the provider answered the close with {}",
            closed.status()
        )));
    }
    Ok(json!({}))
}

/// The network's own close: asks to close the deposit, or once that has
/// been asked, takes it back. Nothing here waits for the grace period; the
/// network refuses a withdrawal before it ends.
async fn withdraw(network: &Network, key: B256, deposit: Deposit) -> Result<Value, Stop> {
    let signer = signer(key)?;
    let rpc = network.rpc(&network.rpc_client(&fresh())?)?;
    let state = channel_state_live(network, &rpc, deposit.channel_id).await?;
    let (step, input) = if state.close_requested_at == 0 {
        (
            "requested",
            encode_precompile_request_close_call(&deposit.descriptor)?,
        )
    } else {
        (
            "withdrawn",
            encode_precompile_withdraw_call(&deposit.descriptor)?,
        )
    };
    let transaction = submit(&rpc, &signer, input).await?;
    Ok(json!({ "step": step, "transaction": transaction }))
}

/// Signs one call to the channel precompile with the toolkit and sends it to
/// the network; the fee is paid in USDC.e.
async fn submit(
    rpc: &RootProvider<TempoNetwork>,
    signer: &PrivateKeySigner,
    input: Bytes,
) -> Result<B256, Stop> {
    let from = signer.address();
    let calls = vec![Call {
        to: TxKind::Call(TIP20_CHANNEL_RESERVE_ADDRESS),
        value: U256::ZERO,
        input,
    }];
    let nonce = rpc.get_transaction_count(from).pending().await?;
    let price = rpc.get_gas_price().await?;
    let max_fee = tempo_fee_with_headroom(price);
    let mut options = TempoTxOptions {
        calls,
        chain_id: CHAIN_ID,
        fee_token: usdc(),
        nonce,
        nonce_key: U256::ZERO,
        gas_limit: 0,
        max_fee_per_gas: max_fee,
        max_priority_fee_per_gas: price,
        fee_payer: false,
        valid_before: None,
        key_authorization: None,
    };
    let mut estimate = TempoTransactionRequest {
        calls: options.calls.clone(),
        ..Default::default()
    }
    .with_fee_token(usdc());
    estimate.inner.from = Some(from);
    estimate.inner.chain_id = Some(CHAIN_ID);
    estimate.inner.nonce = Some(nonce);
    estimate.inner.max_fee_per_gas = Some(max_fee);
    estimate.inner.max_priority_fee_per_gas = Some(price);
    options.gas_limit = estimate_gas(rpc, estimate).await?;
    let signed = sign_and_encode(build_tempo_tx(options), signer, &TempoSigningMode::Direct)?;
    let pending = rpc.send_raw_transaction(&signed).await?;
    let tx_hash = *pending.tx_hash();
    let receipt = pending.get_receipt().await.map_err(|e| {
        Stop::failed(format!(
            "Tempo channel transaction broadcast (tx {tx_hash:#x}) but receipt confirmation failed: {e}"
        ))
    })?;
    if !receipt.status() {
        return Err(Stop::failed(format!(
            "Tempo channel transaction reverted on-chain (tx {tx_hash:#x})"
        )));
    }
    Ok(tx_hash)
}

/// The toolkit's channel store for one request: the one deposit, seeded
/// from what the host kept, and every change sent to the host and sealed on
/// the Mac before the toolkit goes on, so a deposit about to open is on the
/// Mac's disk before its transaction leaves.
struct Keep<S> {
    deposit: Mutex<Option<Deposit>>,
    frames: Arc<Mutex<Frames<S>>>,
}

impl<S: Read + Write> Keep<S> {
    fn new(deposit: Option<Deposit>, frames: Arc<Mutex<Frames<S>>>) -> Self {
        Self {
            deposit: Mutex::new(deposit),
            frames,
        }
    }

    fn tell(&self, deposit: Option<&Deposit>) -> ChannelStoreResult<()> {
        let payload =
            serde_json::to_vec(&deposit).map_err(|e| ChannelStoreError::Io(e.to_string()))?;
        tokio::task::block_in_place(|| {
            let mut frames = self.frames.lock().unwrap();
            frames.write(KEEP, &payload)?;
            match frames.read()? {
                Some((KEPT, _)) => Ok(()),
                _ => Err(io::Error::other("the host did not keep the deposit")),
            }
        })
        .map_err(|e| ChannelStoreError::Io(e.to_string()))
    }
}

fn mismatch(what: &str) -> ChannelStoreError {
    ChannelStoreError::InvalidEntry(what.into())
}

#[async_trait::async_trait]
impl<S: Read + Write + std::marker::Send + 'static> ChannelStore for Keep<S> {
    async fn get(&self, key: &str) -> ChannelStoreResult<Option<StoredChannelEntry>> {
        Ok(self
            .deposit
            .lock()
            .unwrap()
            .as_ref()
            .filter(|kept| kept.key == key)
            .map(Deposit::entry))
    }

    async fn set(&self, entry: &StoredChannelEntry) -> ChannelStoreResult<()> {
        self.set_at(&entry.key(), entry).await
    }

    /// As the toolkit's memory store: the same channel merges, keeping the
    /// highest amounts and its first origin; a channel replaces another under
    /// the same key. There is one deposit, so another key is refused.
    async fn set_at(&self, key: &str, entry: &StoredChannelEntry) -> ChannelStoreResult<()> {
        let mut kept = self.deposit.lock().unwrap();
        let mut next = Deposit::new(key, entry);
        match kept.as_ref() {
            Some(current) if current.key != key => return Err(mismatch("one deposit at a time")),
            Some(current) if current.channel_id == entry.channel_id => {
                next.cumulative_amount = next.cumulative_amount.max(current.cumulative_amount);
                next.deposit = next.deposit.max(current.deposit);
                next.origin = match (&current.origin, &entry.origin) {
                    (Some(current), Some(origin)) if current != origin => {
                        return Err(mismatch("stored channel origin mismatch"))
                    }
                    (Some(current), _) => Some(current.clone()),
                    (None, origin) => origin.clone(),
                };
            }
            _ => {}
        }
        self.tell(Some(&next))?;
        *kept = Some(next);
        Ok(())
    }

    async fn find_channel(&self, channel_id: B256) -> ChannelStoreResult<Option<String>> {
        Ok(self
            .deposit
            .lock()
            .unwrap()
            .as_ref()
            .filter(|kept| kept.channel_id == channel_id)
            .map(|kept| kept.key.clone()))
    }

    async fn delete(&self, key: &str) -> ChannelStoreResult<()> {
        let mut kept = self.deposit.lock().unwrap();
        if kept.as_ref().is_some_and(|current| current.key == key) {
            self.tell(None)?;
            *kept = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::net::UnixStream as TestStream;
    #[cfg(not(unix))]
    use std::net::TcpStream as TestStream;

    #[cfg(unix)]
    fn test_stream_pair() -> (TestStream, TestStream) {
        TestStream::pair().unwrap()
    }

    #[cfg(not(unix))]
    fn test_stream_pair() -> (TestStream, TestStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(addr).unwrap();
        let (server, _) = listener.accept().unwrap();
        (client, server)
    }

    fn entry(channel: u8, cumulative: u128) -> StoredChannelEntry {
        let address = "0x0000000000000000000000000000000000000001".to_owned();
        StoredChannelEntry {
            channel_id: B256::with_last_byte(channel),
            cumulative_amount: cumulative,
            deposit: 1_000_000,
            descriptor: ChannelDescriptor {
                payer: address.clone(),
                payee: address.clone(),
                operator: address.clone(),
                token: USDC.into(),
                salt: B256::ZERO.to_string(),
                authorized_signer: address,
                expiring_nonce_hash: B256::ZERO.to_string(),
            },
            settlement_route: None,
            escrow: TIP20_CHANNEL_RESERVE_ADDRESS,
            chain_id: CHAIN_ID,
            opened: true,
            pending_open: None,
            origin: None,
        }
    }

    /// The host's end: keeps each deposit reported, answering K, until the
    /// store is dropped.
    fn host(stream: TestStream) -> std::thread::JoinHandle<Vec<Value>> {
        std::thread::spawn(move || {
            let mut frames = Frames::new(stream);
            let mut kept = vec![];
            while let Ok(Some((KEEP, payload))) = frames.read() {
                kept.push(serde_json::from_slice(&payload).unwrap());
                frames.write(KEPT, &[]).unwrap();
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
        // The same channel merges, keeping the highest amount.
        keep.set_at("scope", &entry(1, 5)).await.unwrap();
        assert_eq!(
            keep.get("scope").await.unwrap().unwrap().cumulative_amount,
            10
        );
        assert_eq!(
            keep.find_channel(B256::with_last_byte(1))
                .await
                .unwrap()
                .as_deref(),
            Some("scope")
        );
        // One deposit at a time.
        assert!(keep.set_at("other", &entry(2, 1)).await.is_err());
        keep.delete("scope").await.unwrap();
        assert!(keep.get("scope").await.unwrap().is_none());
        drop(keep);
        let kept = kept.join().unwrap();
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0]["cumulativeAmount"], "10");
        assert_eq!(kept[1]["cumulativeAmount"], "10");
        assert!(kept[2].is_null());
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
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let raw = String::from_utf8_lossy(&buf[..n]).to_string();
            let reply = r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#;
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            );
            socket.write_all(http.as_bytes()).await.unwrap();
            raw
        });

        let signer = PrivateKeySigner::random();
        let dep = Deposit::new("scope", &entry(1, 0));
        let mut req_json = json!({
            "op": "send",
            "key": signer.to_bytes(),
            "deposit": dep,
            "body": r#"{"model":"test","messages":[{"role":"user","content":"hi"}]}"#,
            "identity": "a".repeat(64),
        });
        if let Some(flag) = attribute_cloak {
            req_json["attribute_cloak"] = json!(flag);
        }
        let Request::Send(send) = serde_json::from_value::<Request>(req_json).unwrap() else {
            panic!("expected Request::Send");
        };

        let network = Network {
            provider: format!("http://{addr}/mpp"),
            rpc: format!("http://{addr}/rpc"),
            venice: format!("http://{addr}/venice"),
            surplus: format!("http://{addr}/surplus"),
            base: format!("http://{addr}/base"),
            tor: None,
        };
        let (sender, _other) = test_stream_pair();
        let keep = Keep::new(send.deposit.clone(), Arc::new(Mutex::new(Frames::new(sender))));
        let out = send.run(&network, keep).await.unwrap();
        assert!(out["completion"].as_str().unwrap().contains("ok"));
        server.await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn boundless_user_agent_is_absent_by_default_and_sent_only_on_opt_in() {
        let omitted = run_mock_boundless_send(None).await.to_ascii_lowercase();
        assert!(
            !omitted.contains("\r\nuser-agent:"),
            "User-Agent must NOT be sent when attribute_cloak is omitted: {omitted}"
        );

        let disabled = run_mock_boundless_send(Some(false)).await.to_ascii_lowercase();
        assert!(
            !disabled.contains("\r\nuser-agent:"),
            "User-Agent must NOT be sent when attribute_cloak is false: {disabled}"
        );

        let enabled = run_mock_boundless_send(Some(true)).await;
        assert!(
            enabled
                .lines()
                .any(|line| line.eq_ignore_ascii_case("user-agent: Cloak")),
            "User-Agent: Cloak must be sent when attribute_cloak is true: {enabled}"
        );
    }

    #[test]
    fn permit2_domain_separator_and_witness_type_match_base_mainnet_and_x402_spec() {
        use alloy::primitives::b256;
        // Verified directly via eth_call Permit2.DOMAIN_SEPARATOR() on Base Mainnet (chain 8453)
        // at 0x000000000022D473030F116dDEE9F6B43aC78BA3.
        assert_eq!(
            permit2_on_base().separator(),
            b256!("3b6f35e4fce979ef8eac3bcdc8c3fc38fe7911bb0c69c8fe72bf1fd1a17e6f07")
        );
        assert_eq!(
            PermitWitnessTransferFrom::eip712_encode_type(),
            "PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,Witness witness)TokenPermissions(address token,uint256 amount)Witness(address to,address facilitator,uint256 validAfter)"
        );
    }

    #[test]
    fn permit2_typed_validation_enforces_strict_base_usdc_upto_proxy() {
        let valid_json = json!({
            "types": {
                "EIP712Domain": [
                    { "name": "name", "type": "string" },
                    { "name": "chainId", "type": "uint256" },
                    { "name": "verifyingContract", "type": "address" },
                ],
                "PermitWitnessTransferFrom": [
                    { "name": "permitted", "type": "TokenPermissions" },
                    { "name": "spender", "type": "address" },
                    { "name": "nonce", "type": "uint256" },
                    { "name": "deadline", "type": "uint256" },
                    { "name": "witness", "type": "Witness" },
                ],
                "TokenPermissions": [
                    { "name": "token", "type": "address" },
                    { "name": "amount", "type": "uint256" },
                ],
                "Witness": [
                    { "name": "to", "type": "address" },
                    { "name": "facilitator", "type": "address" },
                    { "name": "validAfter", "type": "uint256" },
                ],
            },
            "primaryType": "PermitWitnessTransferFrom",
            "domain": {
                "name": "Permit2",
                "chainId": 8453,
                "verifyingContract": "0x000000000022D473030F116dDEE9F6B43aC78BA3",
            },
            "message": {
                "permitted": {
                    "token": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                    "amount": "3301",
                },
                "spender": "0x4020A4f3b7b90ccA423B9fabCc0CE57C6C240002",
                "nonce": "123456789012345678901234567890",
                "deadline": "1800000120",
                "witness": {
                    "to": "0x0F99fc0CBD7A114b2DA171FDa5A0167858f7afC2",
                    "facilitator": "0x0F99fc0CBD7A114b2DA171FDa5A0167858f7afC2",
                    "validAfter": "0",
                },
            },
        });
        let parsed: Permit2Typed = serde_json::from_value(valid_json.clone()).unwrap();
        assert!(parsed.is_surplus_permit2_upto_on_base());

        // Sign and verify ecrecover matches signer address.
        let sk = PrivateKeySigner::random();
        let hash = parsed.message.eip712_signing_hash(&permit2_on_base());
        let sig = sk.sign_hash_sync(&hash).unwrap();
        assert_eq!(sig.recover_address_from_prehash(&hash).unwrap(), sk.address());

        // Wrong spender (e.g., exact proxy instead of upto proxy) must fail closed.
        let mut wrong_spender = valid_json.clone();
        wrong_spender["message"]["spender"] = json!("0x402085c248EeA27D92E8b30b2C58ed07f9E20001");
        assert!(!serde_json::from_value::<Permit2Typed>(wrong_spender).unwrap().is_surplus_permit2_upto_on_base());

        // Wrong chainId must fail closed.
        let mut wrong_chain = valid_json.clone();
        wrong_chain["domain"]["chainId"] = json!(1);
        assert!(!serde_json::from_value::<Permit2Typed>(wrong_chain).unwrap().is_surplus_permit2_upto_on_base());

        // Zero amount must fail closed.
        let mut zero_amount = valid_json.clone();
        zero_amount["message"]["permitted"]["amount"] = json!("0");
        assert!(!serde_json::from_value::<Permit2Typed>(zero_amount).unwrap().is_surplus_permit2_upto_on_base());

        // Unexpected version field in domain must fail deserialization (deny_unknown_fields).
        let mut with_version = valid_json.clone();
        with_version["domain"]["version"] = json!("1");
        assert!(serde_json::from_value::<Permit2Typed>(with_version).is_err());

        // Inverted deadline <= validAfter must fail closed.
        let mut bad_deadline = valid_json;
        bad_deadline["message"]["deadline"] = json!("100");
        bad_deadline["message"]["witness"]["validAfter"] = json!("100");
        assert!(!serde_json::from_value::<Permit2Typed>(bad_deadline).unwrap().is_surplus_permit2_upto_on_base());
    }

    #[test]
    fn allowance_clamp_handles_uint256_max_without_u64_overflow() {
        assert_eq!(clamp_allowance_u64(U256::ZERO), 0);
        assert_eq!(clamp_allowance_u64(U256::from(25_000_000u64)), 25_000_000);
        assert_eq!(clamp_allowance_u64(U256::from(u64::MAX)), u128::from(u64::MAX));
        assert_eq!(clamp_allowance_u64(U256::from(u128::MAX)), u128::from(u64::MAX));
        assert_eq!(clamp_allowance_u64(U256::MAX), u128::from(u64::MAX));
    }

    #[test]
    fn tempo_fee_headroom_adds_25_percent_and_saturates_cleanly() {
        assert_eq!(tempo_fee_with_headroom(0), 0);
        assert_eq!(tempo_fee_with_headroom(100), 125);
        assert_eq!(tempo_fee_with_headroom(1_000_000_000), 1_250_000_000);
        assert_eq!(tempo_fee_with_headroom(u128::MAX), u128::MAX);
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
}
