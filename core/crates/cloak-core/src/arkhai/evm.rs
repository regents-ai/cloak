//! Alkahest ERC-20 escrow over pinned HTTPS or Tor with remote DNS.
//!
//! Contract addresses and Solidity ABIs are verified directly against `arkhai-io/alkahest`:
//! - Base Sepolia (`84532`): `contracts/deployments/deployment_base_sepolia.json`
//! - Ethereum Mainnet (`1`): `contracts/deployments/deployment_ethereum.json`
//! - Base Mainnet (`8453`): read-only USDC pin only until upstream publishes a Base Mainnet Alkahest deployment.

use std::net::IpAddr;
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::agent_home::PolicySnapshot;
use crate::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage,
};
use crate::arkhai::{
    AlkahestDeal, ArbiterKind, ArkhaiContractPin, ArkhaiError, ArkhaiEvidenceState, ArkhaiJournal,
    format_usd_cents, u128_to_be32,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::taskmarket_tempo::{TorSocksResolver, is_non_public_ip};
use crate::taskmarket::{EvmSecp256k1Signer, PaymentSigner, encode_signed_eip1559_tx};

// Verified live deployments from arkhai-io/alkahest (checked on-chain via eth_getCode)
pub const ETH_MAINNET_CHAIN_ID: u64 = 1;
pub const BASE_MAINNET_CHAIN_ID: u64 = 8453;
pub const BASE_SEPOLIA_CHAIN_ID: u64 = 84532;

pub const ETH_MAINNET_USDC: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
pub const ETH_MAINNET_ERC20_ESCROW: &str = "0xB2c808911E84E80156101983897Da7c80e13cB47";
pub const ETH_MAINNET_EAS: &str = "0xA1207F3BBa224E2c9c3c6D5aF63D0eb1582Ce587";
pub const ETH_MAINNET_ORACLE_ARBITER: &str = "0x3B2a812E3eb3B729D40d866Da16c2BB2b6cDd2f2";
pub const ETH_MAINNET_CONFIRM_ARBITER: &str = "0x16aeE626D398B547eDD5fa4BdAA638524C92921d";
pub const ETH_MAINNET_TRIVIAL_ARBITER: &str = "0x594E79466b6ac01C6416C929e428264a4bdF0C92";
pub const ETH_MAINNET_DEFAULT_RPC: &str = "https://ethereum-rpc.publicnode.com";

pub const BASE_SEPOLIA_USDC: &str = "0x036CbD53842c5426634e7929541eC2318f3dCF7e";
pub const BASE_SEPOLIA_ERC20_ESCROW: &str = "0x235E4D9d329460fEE53A45cC6b14109bC74818AA";
pub const BASE_SEPOLIA_EAS: &str = "0x4200000000000000000000000000000000000021";
pub const BASE_SEPOLIA_ORACLE_ARBITER: &str = "0xCA13C55a1863fF8F6CEF9166C30bb4563EB7Dca3";
pub const BASE_SEPOLIA_CONFIRM_ARBITER: &str = "0x6955B6BCaD7D9d1d73b0930bBACBA003a17715cA";
pub const BASE_SEPOLIA_TRIVIAL_ARBITER: &str = "0x23846807203E7127864FFF04ad63e3e93bfC6110";
pub const BASE_SEPOLIA_DEFAULT_RPC: &str = "https://sepolia.base.org";

pub const BASE_MAINNET_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
pub const BASE_MAINNET_DEFAULT_RPC: &str = "https://mainnet.base.org";

const MAX_RPC_RESPONSE_BYTES: usize = 256 * 1024;
const APPROVE_GAS_LIMIT: u64 = 90_000;
const ESCROW_GAS_LIMIT: u64 = 320_000;
const RECLAIM_GAS_LIMIT: u64 = 220_000;
const ARBITER_GAS_LIMIT: u64 = 180_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArkhaiNetwork {
    #[default]
    EthereumMainnet,
    BaseSepolia,
    BaseMainnet,
}

impl ArkhaiNetwork {
    pub const fn chain_id(self) -> u64 {
        match self {
            Self::EthereumMainnet => ETH_MAINNET_CHAIN_ID,
            Self::BaseSepolia => BASE_SEPOLIA_CHAIN_ID,
            Self::BaseMainnet => BASE_MAINNET_CHAIN_ID,
        }
    }

    pub fn from_chain_id(chain_id: u64) -> Option<Self> {
        match chain_id {
            ETH_MAINNET_CHAIN_ID => Some(Self::EthereumMainnet),
            BASE_SEPOLIA_CHAIN_ID => Some(Self::BaseSepolia),
            BASE_MAINNET_CHAIN_ID => Some(Self::BaseMainnet),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ethereummainnet" | "ethereum_mainnet" | "ethereum" | "mainnet" | "1" => Some(Self::EthereumMainnet),
            "basesepolia" | "base_sepolia" | "testnet" | "84532" => Some(Self::BaseSepolia),
            "basemainnet" | "base_mainnet" | "base" | "8453" => Some(Self::BaseMainnet),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::EthereumMainnet => "Ethereum Mainnet (1)",
            Self::BaseSepolia => "Base Sepolia Testnet (84532)",
            Self::BaseMainnet => "Base Mainnet (8453 · Read-Only)",
        }
    }

    pub const fn is_testnet(self) -> bool {
        matches!(self, Self::BaseSepolia)
    }

    pub const fn live_escrow_supported(self) -> bool {
        matches!(self, Self::EthereumMainnet | Self::BaseSepolia)
    }

    pub const fn default_rpc_url(self) -> &'static str {
        match self {
            Self::EthereumMainnet => ETH_MAINNET_DEFAULT_RPC,
            Self::BaseSepolia => BASE_SEPOLIA_DEFAULT_RPC,
            Self::BaseMainnet => BASE_MAINNET_DEFAULT_RPC,
        }
    }

    pub const fn usdc_address(self) -> &'static str {
        match self {
            Self::EthereumMainnet => ETH_MAINNET_USDC,
            Self::BaseSepolia => BASE_SEPOLIA_USDC,
            Self::BaseMainnet => BASE_MAINNET_USDC,
        }
    }

    pub const fn escrow_contract(self) -> Option<&'static str> {
        match self {
            Self::EthereumMainnet => Some(ETH_MAINNET_ERC20_ESCROW),
            Self::BaseSepolia => Some(BASE_SEPOLIA_ERC20_ESCROW),
            Self::BaseMainnet => None,
        }
    }

    pub const fn arbiter_address(self, kind: ArbiterKind) -> Option<&'static str> {
        match (self, kind.contract()) {
            (Self::EthereumMainnet, ArbiterKind::TrustedOracle) => Some(ETH_MAINNET_ORACLE_ARBITER),
            (Self::EthereumMainnet, ArbiterKind::Confirmation) => Some(ETH_MAINNET_CONFIRM_ARBITER),
            (Self::EthereumMainnet, ArbiterKind::Trivial) => Some(ETH_MAINNET_TRIVIAL_ARBITER),
            (Self::BaseSepolia, ArbiterKind::TrustedOracle) => Some(BASE_SEPOLIA_ORACLE_ARBITER),
            (Self::BaseSepolia, ArbiterKind::Confirmation) => Some(BASE_SEPOLIA_CONFIRM_ARBITER),
            (Self::BaseSepolia, ArbiterKind::Trivial) => Some(BASE_SEPOLIA_TRIVIAL_ARBITER),
            _ => None,
        }
    }

    pub const fn min_gas_wei(self) -> u128 {
        match self {
            Self::EthereumMainnet => 1_000_000_000_000_000, // 0.001 ETH
            Self::BaseSepolia | Self::BaseMainnet => 100_000_000_000_000, // 0.0001 ETH
        }
    }
}

pub fn pinned_network_contracts() -> Vec<ArkhaiContractPin> {
    let pin = |name: &str, chain_id: u64, address: &str, write_supported: bool| ArkhaiContractPin {
        name: name.into(),
        chain_id,
        address: address.into(),
        evidence_state: ArkhaiEvidenceState::LiveVerified,
        write_supported,
    };
    vec![
        // Base Mainnet: USDC read-only until arkhai-io/alkahest publishes a Base Mainnet deployment.
        pin("Base USDC", BASE_MAINNET_CHAIN_ID, BASE_MAINNET_USDC, false),
        // Base Sepolia (84532): live verified arkhai-io/alkahest deployment.
        pin("Base Sepolia USDC", BASE_SEPOLIA_CHAIN_ID, BASE_SEPOLIA_USDC, true),
        pin("Alkahest ERC20EscrowObligation (Base Sepolia)", BASE_SEPOLIA_CHAIN_ID, BASE_SEPOLIA_ERC20_ESCROW, true),
        pin("Alkahest EAS (Base Sepolia)", BASE_SEPOLIA_CHAIN_ID, BASE_SEPOLIA_EAS, false),
        pin("Alkahest TrustedOracleArbiter (Base Sepolia)", BASE_SEPOLIA_CHAIN_ID, BASE_SEPOLIA_ORACLE_ARBITER, true),
        pin("Alkahest ExclusiveUnrevocableConfirmationArbiter (Base Sepolia)", BASE_SEPOLIA_CHAIN_ID, BASE_SEPOLIA_CONFIRM_ARBITER, true),
        pin("Alkahest TrivialArbiter (Base Sepolia)", BASE_SEPOLIA_CHAIN_ID, BASE_SEPOLIA_TRIVIAL_ARBITER, false),
        // Ethereum Mainnet (1): live verified arkhai-io/alkahest deployment.
        pin("Ethereum USDC", ETH_MAINNET_CHAIN_ID, ETH_MAINNET_USDC, true),
        pin("Alkahest ERC20EscrowObligation (Ethereum)", ETH_MAINNET_CHAIN_ID, ETH_MAINNET_ERC20_ESCROW, true),
        pin("Alkahest EAS (Ethereum)", ETH_MAINNET_CHAIN_ID, ETH_MAINNET_EAS, false),
        pin("Alkahest TrustedOracleArbiter (Ethereum)", ETH_MAINNET_CHAIN_ID, ETH_MAINNET_ORACLE_ARBITER, true),
        pin("Alkahest ExclusiveUnrevocableConfirmationArbiter (Ethereum)", ETH_MAINNET_CHAIN_ID, ETH_MAINNET_CONFIRM_ARBITER, true),
        pin("Alkahest TrivialArbiter (Ethereum)", ETH_MAINNET_CHAIN_ID, ETH_MAINNET_TRIVIAL_ARBITER, false),
    ]
}

/// Direct HTTPS network gate: works on regular internet (`PrivateCloud`) today; blocks `LocalOnly`,
/// `Offline Session`, and `AnonCloud` (so Tor-only profiles never silently leak clearnet traffic).
pub fn require_direct_https_posture(
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<(), ArkhaiError> {
    if offline_session_enforced {
        return Err(ArkhaiError::coded(
            "network_gate_blocked",
            "Offline Session blocks outbound Arkhai requests.",
        ));
    }
    match security_profile {
        SecurityProfile::LocalOnly => Err(ArkhaiError::coded(
            "network_gate_blocked",
            "Local only blocks outbound Arkhai requests.",
        )),
        SecurityProfile::AnonCloud => Err(ArkhaiError::coded(
            "network_gate_blocked",
            "Anon only requires Tor. Arkhai live RPC and orderbook currently use regular internet (Tor routing is planned next). Switch to Private Cloud for live mode, or stay in Local Simulation.",
        )),
        SecurityProfile::PrivateCloud => Ok(()),
    }
}

#[derive(Clone, Copy)]
pub struct ArkhaiTransport<'a> {
    pub security_profile: SecurityProfile,
    pub offline: bool,
    pub tor_socks_proxy: Option<&'a str>,
    pub allow_loopback_http: bool,
}

pub fn require_arkhai_transport_posture(t: ArkhaiTransport<'_>) -> Result<Option<String>, ArkhaiError> {
    if t.offline || t.security_profile != SecurityProfile::AnonCloud {
        return require_direct_https_posture(t.security_profile, t.offline).map(|_| None);
    }
    let raw = t.tor_socks_proxy.map(str::trim).filter(|s| !s.is_empty());
    let blocked = || ArkhaiError::coded("network_gate_blocked", "Start Tor and check the local SOCKS5 address.");
    crate::regents_work::validate_tor_socks_proxy(true, raw, "tor_not_running").map_err(|_| blocked())?;
    let raw = raw.ok_or_else(blocked)?;
    #[cfg(unix)]
    if let Some(path) = raw.strip_prefix("unix:").or_else(|| raw.starts_with('/').then_some(raw)) {
        // A temporary MCP runtime must not tear down the cached Unix bridge on exit.
        use std::sync::{LazyLock, Mutex};
        static RUNTIME: LazyLock<std::io::Result<tokio::runtime::Runtime>> = LazyLock::new(|| {
            tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_io().build()
        });
        static BRIDGE: LazyLock<Mutex<TorSocksResolver>> = LazyLock::new(|| Mutex::new(TorSocksResolver::new(None)));
        if !path.starts_with('/') { return Err(blocked()); }
        let _entered = RUNTIME.as_ref().map_err(|_| blocked())?.enter();
        let resolver = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        resolver.set(Some(path.into()));
        return resolver.resolve_proxy_url("tor_not_running").map(Some).map_err(|_| blocked());
    }
    let resolver = TorSocksResolver::new(Some(raw.to_owned()));
    let socks = resolver.resolve_proxy_url("tor_not_running").map_err(|_| blocked())?;
    let mut url = Url::parse(&socks).map_err(|_| blocked())?;
    if !matches!(url.scheme(), "socks5h" | "socks5") { return Err(blocked()); }
    url.set_scheme("socks5h").map_err(|_| blocked())?;
    Ok(Some(url.into()))
}

pub(crate) async fn build_arkhai_http_client(
    url: &Url, tor_proxy_url: Option<&str>, allow_loopback_http: bool, timeout_secs: u64,
) -> Result<reqwest::Client, ArkhaiError> {
    let Some(socks) = tor_proxy_url else {
        return build_pinned_https_client(url, allow_loopback_http, timeout_secs).await;
    };
    validate_https_endpoint(url.as_str(), allow_loopback_http)?;
    let proxy = reqwest::Proxy::all(socks).map_err(|_| ArkhaiError::coded("transport_error", "Invalid Tor proxy."))?;
    reqwest::Client::builder().proxy(proxy).redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout_secs)).user_agent("RegentsCloak-Arkhai/0.12").build()
        .map_err(|_| ArkhaiError::coded("transport_error", "Could not start Tor client."))
}

/// Validates an external HTTPS URL and blocks loopback, link-local, and private network hosts.
pub fn validate_https_endpoint(raw: &str, allow_loopback_http: bool) -> Result<Url, ArkhaiError> {
    let url = Url::parse(raw.trim()).map_err(|_| ArkhaiError::coded("invalid_input", "Invalid HTTPS URL."))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ArkhaiError::coded("invalid_input", "URL credentials are not allowed"));
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| ArkhaiError::coded("invalid_input", "URL must include a host"))?;
    let clean_host = host.trim_matches(['[', ']']);
    let is_loopback_host = clean_host.eq_ignore_ascii_case("localhost")
        || clean_host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if allow_loopback_http && url.scheme() == "http" && is_loopback_host {
        return Ok(url);
    }
    if url.scheme() != "https" {
        return Err(ArkhaiError::coded("invalid_input", "Only HTTPS URLs are permitted"));
    }
    let low = host.to_ascii_lowercase();
    if low == "localhost"
        || low.ends_with(".localhost")
        || low.ends_with(".local")
        || low.ends_with(".internal")
    {
        return Err(ArkhaiError::coded("invalid_input", "Private/local hosts are blocked"));
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() && is_non_public_ip(ip) {
        return Err(ArkhaiError::coded("invalid_input", "Private/loopback IP endpoints are blocked"));
    }
    Ok(url)
}

pub fn keccak256_bytes(data: &[u8]) -> [u8; 32] {
    crate::credentials::keccak256(data)
}

pub fn abi_selector(signature: &str) -> [u8; 4] {
    let hash = keccak256_bytes(signature.as_bytes());
    [hash[0], hash[1], hash[2], hash[3]]
}

fn decode_hex<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], ArkhaiError> {
    let s = raw.trim();
    let mut out = [0; N];
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or_default();
    hex::decode_to_slice(hex, &mut out).map_err(|_| ArkhaiError::coded("invalid_input", format!("Invalid {label}.")))?;
    Ok(out)
}

fn address_word(addr: &str, reject_zero: bool) -> Result<[u8; 32], ArkhaiError> {
    let bytes = decode_hex::<20>(addr, "EVM address")?;
    super::ensure(!reject_zero || bytes != [0; 20], "invalid_input", "zero EVM address is forbidden")?;
    let mut word = [0; 32];
    word[12..].copy_from_slice(&bytes);
    Ok(word)
}

fn push_u64_word(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&u128_to_be32(v.into()));
}

fn push_dynamic_bytes(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&u128_to_be32(bytes.len() as u128));
    let end = buf.len() + bytes.len().div_ceil(32) * 32;
    buf.extend_from_slice(bytes);
    buf.resize(end, 0);
}

/// Encodes bounded ERC-20 `approve(address spender, uint256 value)` calldata.
/// Refuses unbounded `uint256::MAX` and zero spender addresses.
pub fn encode_erc20_approve(spender: &str, amount_be32: &[u8; 32]) -> Result<Vec<u8>, ArkhaiError> {
    if amount_be32 == &[0xff; 32] {
        return Err(ArkhaiError::coded("invalid_input", "unbounded uint256::MAX ERC-20 approval is forbidden"));
    }
    let selector = abi_selector("approve(address,uint256)");
    Ok([selector.as_slice(), &address_word(spender, true)?, amount_be32].concat())
}

pub fn encode_erc20_balance_of(owner: &str) -> Result<Vec<u8>, ArkhaiError> {
    Ok([abi_selector("balanceOf(address)").as_slice(), &address_word(owner, false)?].concat())
}

pub fn encode_erc20_allowance(owner: &str, spender: &str) -> Result<Vec<u8>, ArkhaiError> {
    let selector = abi_selector("allowance(address,address)");
    Ok([selector.as_slice(), &address_word(owner, false)?, &address_word(spender, true)?].concat())
}

/// Encodes Alkahest `ERC20EscrowObligation.doObligation((address,bytes,address,uint256),uint64)`.
/// Requires non-zero `expiration_time` so the buyer can always call `reclaim(uid)` after expiry.
pub fn encode_do_obligation(
    arbiter: &str,
    demand: &[u8],
    token: &str,
    amount_be32: &[u8; 32],
    expiration_time: u64,
) -> Result<Vec<u8>, ArkhaiError> {
    if amount_be32 == &[0u8; 32] || amount_be32 == &[0xff; 32] {
        return Err(ArkhaiError::coded("invalid_input", "escrow amount must be positive and bounded"));
    }
    super::ensure(expiration_time > 0, "invalid_input", "expirationTime must be non-zero so expired escrows remain reclaimable")?;
    super::ensure(demand.len() <= 4096, "invalid_input", "demand payload exceeds 4 KiB")?;
    let padded_demand_len = demand.len().div_ceil(32) * 32;
    let mut out = Vec::with_capacity(4 + 64 + 128 + 32 + padded_demand_len);
    out.extend_from_slice(&abi_selector("doObligation((address,bytes,address,uint256),uint64)"));
    // Head: offset to ObligationData tuple (0x40), followed by uint64 expirationTime
    push_u64_word(&mut out, 0x40);
    push_u64_word(&mut out, expiration_time);
    // Tuple ObligationData: (address arbiter, bytes demand, address token, uint256 amount)
    out.extend_from_slice(&address_word(arbiter, true)?);
    push_u64_word(&mut out, 0x80); // offset to dynamic `bytes demand` relative to tuple start
    out.extend_from_slice(&address_word(token, true)?);
    out.extend_from_slice(amount_be32);
    push_dynamic_bytes(&mut out, demand);
    Ok(out)
}

/// Encodes Alkahest reclaim calldata per network:
/// - Ethereum Mainnet (`0xB2c8...cB47`): `reclaimExpired(bytes32)` (`0x7d2c2931`)
/// - Base Sepolia (`0x235E...18AA`): `reclaim(bytes32)` (`0x96afb365`)
pub fn encode_reclaim(network: ArkhaiNetwork, escrow_uid_hex: &str) -> Result<Vec<u8>, ArkhaiError> {
    let selector = match network {
        ArkhaiNetwork::EthereumMainnet => abi_selector("reclaimExpired(bytes32)"),
        ArkhaiNetwork::BaseSepolia => abi_selector("reclaim(bytes32)"),
        ArkhaiNetwork::BaseMainnet => {
            return Err(ArkhaiError::coded(
                "unpinned_contract",
                "Alkahest escrow is not deployed on Base Mainnet yet.",
            ));
        }
    };
    Ok([selector.as_slice(), &decode_uid(escrow_uid_hex)?].concat())
}

fn decode_uid(raw: &str) -> Result<[u8; 32], ArkhaiError> {
    let uid = decode_hex(raw, "32-byte UID")?;
    super::ensure(uid != [0; 32], "invalid_input", "Expected a nonzero UID.")?;
    Ok(uid)
}

pub fn encode_trusted_oracle_arbitrate(
    fulfillment_uid_hex: &str, demand_bytes: &[u8], decision: bool,
) -> Result<Vec<u8>, ArkhaiError> {
    let mut out = abi_selector("arbitrate(bytes32,bytes,bool)").to_vec();
    out.extend_from_slice(&decode_uid(fulfillment_uid_hex)?);
    out.extend_from_slice(&u128_to_be32(96));
    out.extend_from_slice(&u128_to_be32(u128::from(decision)));
    push_dynamic_bytes(&mut out, demand_bytes);
    Ok(out)
}

pub fn encode_confirmation_confirm(fulfillment_uid_hex: &str, escrow_uid_hex: &str) -> Result<Vec<u8>, ArkhaiError> {
    let selector = abi_selector("confirm(bytes32,bytes32)");
    Ok([selector.as_slice(), &decode_uid(fulfillment_uid_hex)?, &decode_uid(escrow_uid_hex)?].concat())
}

/// Encodes Alkahest `TrustedOracleArbiter.DemandData(address oracle, bytes data)` via Solidity ABI
/// so `abi.decode(demand, (DemandData))` succeeds on-chain.
pub fn encode_trusted_oracle_demand(oracle_address: &str, data: &[u8]) -> Result<Vec<u8>, ArkhaiError> {
    let padded_len = data.len().div_ceil(32) * 32;
    let mut out = Vec::with_capacity(128 + padded_len);
    push_u64_word(&mut out, 0x20); // dynamic struct DemandData offset
    out.extend_from_slice(&address_word(oracle_address, true)?); // DemandData.oracle
    push_u64_word(&mut out, 0x40); // DemandData.data offset relative to struct start
    push_dynamic_bytes(&mut out, data);
    Ok(out)
}

/// Extracts `escrowUid` (`bytes32`) from an `EscrowMade(bytes32,address)` log emitted by `expected_contract`.
pub fn extract_escrow_made_uid(receipt: &Value, expected_contract: &str) -> Option<String> {
    let topic0 = format!("0x{}", hex::encode(keccak256_bytes(b"EscrowMade(bytes32,address)")));
    let logs = receipt.get("logs")?.as_array()?;
    for log in logs {
        let addr = log.get("address").and_then(Value::as_str)?;
        if !addr.eq_ignore_ascii_case(expected_contract) {
            continue;
        }
        let topics = log.get("topics").and_then(Value::as_array)?;
        if topics.len() >= 2
            && topics[0].as_str().is_some_and(|t| t.eq_ignore_ascii_case(&topic0))
            && let Some(uid) = topics[1].as_str()
            && uid.len() == 66
            && uid.starts_with("0x")
            && uid[2..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(uid.to_ascii_lowercase());
        }
    }
    None
}

/// Returns the inner `demand_.data` bytes for `TrustedOracleArbiter.arbitrate`.
pub fn build_raw_demand_commitment_bytes(deal_id: &str, digest_a: &str, digest_b: &str) -> Vec<u8> {
    json!({
        "v": "arkhai.cloak.demand.v1",
        "dealId": deal_id,
        "digestA": digest_a,
        "digestB": digest_b,
    })
    .to_string()
    .into_bytes()
}

pub fn build_demand_commitment_bytes(
    deal_id: &str,
    digest_a: &str,
    digest_b: &str,
    arbiter_kind: ArbiterKind,
    buyer_oracle_address: &str,
) -> Result<Vec<u8>, ArkhaiError> {
    let commitment = build_raw_demand_commitment_bytes(deal_id, digest_a, digest_b);
    match arbiter_kind.contract() {
        ArbiterKind::TrustedOracle => encode_trusted_oracle_demand(buyer_oracle_address, &commitment),
        _ => Ok(commitment),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiWalletStatus {
    pub network: ArkhaiNetwork,
    pub chain_id: u64,
    pub rpc_url: String,
    pub wallet_address: String,
    pub eth_balance_wei: String,
    pub eth_balance_display: String,
    pub usdc_balance_micro: u64,
    pub usdc_balance_display: String,
    pub usdc_allowance_micro: u64,
    pub usdc_allowance_display: String,
    pub has_minimum_gas: bool,
    pub escrow_contract: Option<String>,
    pub usdc_contract: String,
    pub live_escrow_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastEscrowOutcome {
    pub network: ArkhaiNetwork,
    pub chain_id: u64,
    pub escrow_contract: String,
    pub token_address: String,
    pub arbiter_address: String,
    pub approve_tx_hash: Option<String>,
    pub escrow_tx_hash: Option<String>,
    pub escrow_uid: Option<String>,
    pub confirmed: bool,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastReclaimOutcome {
    pub network: ArkhaiNetwork,
    pub chain_id: u64,
    pub reclaim_tx_hash: String,
    pub confirmed: bool,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnchainReceiptStatus {
    pub tx_hash: String,
    pub status: String, // "pending" | "confirmed" | "reverted"
    pub escrow_uid: Option<String>,
}

/// Builds a `.no_proxy()`, redirect-free direct HTTPS client pinned to DNS-verified public IPs
/// (preventing ambient proxy hijacking, `nip.io`/split-horizon DNS SSRF, and DNS rebinding).
pub(crate) async fn build_pinned_https_client(
    url: &Url,
    allow_loopback_http: bool,
    timeout_secs: u64,
) -> Result<reqwest::Client, ArkhaiError> {
    let checked = validate_https_endpoint(url.as_str(), allow_loopback_http)?;
    let host = checked
        .host_str()
        .ok_or_else(|| ArkhaiError::coded("invalid_input", "URL must include a host"))?;
    let clean_host = host.trim_matches(['[', ']']);
    let port = checked.port_or_known_default().unwrap_or(443);
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| ArkhaiError::coded("transport_error", format!("DNS lookup failed for {clean_host}: {e}")))?
        .collect();
    super::ensure(!addrs.is_empty(), "transport_error", format!("DNS returned no addresses for {clean_host}"))?;
    super::ensure(allow_loopback_http || addrs.iter().all(|sa| !is_non_public_ip(sa.ip())),
        "invalid_input", "Endpoint resolved to a private or loopback IP address and was blocked")?;
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("RegentsCloak-Arkhai/0.11")
        .resolve_to_addrs(clean_host, &addrs)
        .build()
        .map_err(|e| ArkhaiError::coded("transport_error", format!("HTTP client init failed: {e}")))
}

async fn post_rpc_json(client: &reqwest::Client, url: &str, payload: &Value, label: &str) -> Result<Value, ArkhaiError> {
    let mut resp = client.post(url).json(payload).send().await
        .map_err(|_| ArkhaiError::coded("transport_error", format!("{label} failed.")))?;
    super::ensure(resp.status().is_success(), "transport_error", format!("{label} HTTP {}", resp.status()))?;
    let body = crate::work_http::read_bounded_bytes(&mut resp, MAX_RPC_RESPONSE_BYTES).await
        .map_err(|_| ArkhaiError::coded("transport_error", format!("{label} response failed or exceeded 256 KiB.")))?;
    serde_json::from_slice(&body).map_err(|_| ArkhaiError::coded("transport_error", format!("{label} invalid JSON.")))
}

async fn rpc_batch(
    network: ArkhaiNetwork, custom_rpc: Option<&str>, loopback: bool, proxy: Option<&str>, batch: Value, label: &str,
) -> Result<(String, reqwest::Client, Vec<Value>), ArkhaiError> {
    let url = resolve_rpc_url(network, custom_rpc, loopback)?;
    let client = build_arkhai_http_client(&validate_https_endpoint(&url, loopback)?, proxy, loopback, 15).await?;
    let Value::Array(items) = post_rpc_json(&client, &url, &batch, label).await? else {
        return Err(ArkhaiError::coded("transport_error", "RPC did not return batch array"));
    };
    let chain = rpc_number(&items, 1, "eth_chainId")?;
    super::ensure(chain == u128::from(network.chain_id()), "chain_mismatch",
        format!("RPC reported chain {chain}, expected {} ({})", network.chain_id(), network.label()))?;
    Ok((url, client, items))
}

fn rpc_number(arr: &[Value], id: u64, label: &str) -> Result<u128, ArkhaiError> {
    let item = arr
        .iter()
        .find(|v| v.get("id").and_then(Value::as_u64) == Some(id))
        .ok_or_else(|| ArkhaiError::coded("transport_error", format!("{label} missing batch id={id}")))?;
    if let Some(err) = item.get("error") && !err.is_null() {
        return Err(ArkhaiError::coded("rpc_error", format!("{label} RPC error (id={id}): {err}")));
    }
    let raw = item["result"].as_str().ok_or_else(|| ArkhaiError::coded("transport_error", format!("{label} missing hex result")))?;
    let clean = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X")).unwrap_or(raw.trim());
    let trimmed = clean.trim_start_matches('0');
    if trimmed.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(trimmed, 16)
        .map_err(|e| ArkhaiError::coded("transport_error", format!("{label} hex decode failed: {e}")))
}

pub fn format_wei_eth(wei: u128) -> String {
    let whole = wei / 1_000_000_000_000_000_000;
    let frac = (wei % 1_000_000_000_000_000_000) / 100_000_000_000_000; // 4 decimals
    format!("{whole}.{frac:04} ETH")
}

pub fn format_micro_usdc(micro: u64) -> String {
    let whole = micro / 1_000_000;
    let cents = (micro % 1_000_000) / 10_000;
    format!("${whole}.{cents:02} USDC")
}

pub fn resolve_rpc_url(network: ArkhaiNetwork, custom_rpc: Option<&str>, allow_loopback_http: bool) -> Result<String, ArkhaiError> {
    let raw = custom_rpc.map(str::trim).filter(|s| !s.is_empty()).unwrap_or_else(|| network.default_rpc_url());
    validate_https_endpoint(raw, allow_loopback_http)?;
    Ok(raw.to_string())
}

/// Fetches live wallet ETH gas, USDC balance, and Alkahest escrow allowance over direct HTTPS.
pub async fn fetch_wallet_status(
    network: ArkhaiNetwork,
    custom_rpc: Option<&str>,
    wallet_address: &str,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    allow_loopback_http: bool,
) -> Result<ArkhaiWalletStatus, ArkhaiError> {
    fetch_wallet_status_with_tor(network, custom_rpc, wallet_address, ArkhaiTransport {
        security_profile, offline: offline_session_enforced, tor_socks_proxy: None, allow_loopback_http,
    }).await
}

pub async fn fetch_wallet_status_with_tor(
    network: ArkhaiNetwork, custom_rpc: Option<&str>, wallet_address: &str, transport: ArkhaiTransport<'_>,
) -> Result<ArkhaiWalletStatus, ArkhaiError> {
    let proxy = require_arkhai_transport_posture(transport)?;
    address_word(wallet_address, true)?;
    let bal_hex = format!("0x{}", hex::encode(encode_erc20_balance_of(wallet_address)?));
    let mut batch = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]}),
        json!({"jsonrpc":"2.0","id":2,"method":"eth_getBalance","params":[wallet_address,"latest"]}),
        json!({"jsonrpc":"2.0","id":3,"method":"eth_call","params":[{"to":network.usdc_address(),"data":bal_hex},"latest"]}),
    ];
    if let Some(escrow) = network.escrow_contract() {
        let allow_hex = format!("0x{}", hex::encode(encode_erc20_allowance(wallet_address, escrow)?));
        batch.push(json!({"jsonrpc":"2.0","id":4,"method":"eth_call","params":[{"to":network.usdc_address(),"data":allow_hex},"latest"]}));
    }
    let (rpc_url, _, items) = rpc_batch(
        network, custom_rpc, transport.allow_loopback_http, proxy.as_deref(), Value::Array(batch), "Arkhai wallet RPC",
    ).await?;
    let eth_wei = rpc_number(&items, 2, "eth_getBalance")?;
    let micro = |id, label| rpc_number(&items, id, label).map(|v| v.min(u128::from(u64::MAX)) as u64);
    let usdc_micro = micro(3, "USDC.balanceOf")?;
    let allow_micro = if network.escrow_contract().is_some() { micro(4, "USDC.allowance")? } else { 0 };
    Ok(ArkhaiWalletStatus {
        network,
        chain_id: network.chain_id(),
        rpc_url,
        wallet_address: wallet_address.trim().to_string(),
        eth_balance_wei: eth_wei.to_string(),
        eth_balance_display: format_wei_eth(eth_wei),
        usdc_balance_micro: usdc_micro,
        usdc_balance_display: format_micro_usdc(usdc_micro),
        usdc_allowance_micro: allow_micro,
        usdc_allowance_display: format_micro_usdc(allow_micro),
        has_minimum_gas: eth_wei >= network.min_gas_wei(),
        escrow_contract: network.escrow_contract().map(str::to_string),
        usdc_contract: network.usdc_address().into(),
        live_escrow_supported: network.live_escrow_supported(),
    })
}

enum TxPollOutcome {
    Confirmed(Value),
    Reverted,
    Pending,
}

struct RpcTxContext {
    network: ArkhaiNetwork,
    poll_ms: u64,
    rpc_url: String,
    client: reqwest::Client,
    signer: EvmSecp256k1Signer,
    nonce: u64,
    gas_price: u128,
    priority_fee: u128,
    eth_wei: u128,
    batch_items: Vec<Value>,
}

enum LiveStep<'a> {
    Approve,
    Lock,
    Reclaim,
    Arbitrate(&'a str),
}

struct Submission<'a> {
    journal: &'a ArkhaiJournal,
    deal: AlkahestDeal,
}

impl ArkhaiJournal {
    fn submission(&self, deal: &AlkahestDeal) -> Submission<'_> {
        Submission { journal: self, deal: deal.clone() }
    }

    pub async fn submit_escrow(
        &self, deal: &AlkahestDeal, req: LiveEscrowBroadcastRequest<'_>,
    ) -> Result<BroadcastEscrowOutcome, ArkhaiError> {
        create_escrow(req, Some(self.submission(deal))).await
    }

    pub async fn submit_reclaim(
        &self, deal: &AlkahestDeal, req: LiveReclaimBroadcastRequest<'_>,
    ) -> Result<BroadcastReclaimOutcome, ArkhaiError> {
        reclaim_escrow(req, Some(self.submission(deal))).await
    }

    pub async fn submit_arbiter_release(
        &self, deal: &AlkahestDeal, req: LiveArbiterReleaseRequest<'_>,
    ) -> Result<BroadcastArbiterOutcome, ArkhaiError> {
        release_escrow(req, Some(self.submission(deal))).await
    }
}

impl Submission<'_> {
    fn record_pending(&mut self, step: LiveStep<'_>, hash: &str) -> Result<(), ArkhaiError> {
        self.deal = self.journal.mutate(|s| {
            let deal = ArkhaiJournal::deal_mut(s, &self.deal.deal_id)?;
            super::ensure(
                *deal == self.deal && !deal.in_flight() && !deal.is_ended(),
                "deal_changed",
                "The deal changed. Check status before reviewing it again.",
            )?;
            let status = match step {
                LiveStep::Approve => {
                    deal.step_b_approved_at_utc = Some(Utc::now().to_rfc3339());
                    deal.approve_tx_hash = Some(hash.into());
                    deal.escrow_tx_hash = None;
                    "approvePending"
                }
                LiveStep::Lock => {
                    deal.step_b_approved_at_utc = Some(Utc::now().to_rfc3339());
                    deal.escrow_tx_hash = Some(hash.into());
                    "pendingReceipt"
                }
                LiveStep::Reclaim => {
                    deal.reclaim_tx_hash = Some(hash.into());
                    "reclaimPending"
                }
                LiveStep::Arbitrate(uid) => {
                    deal.fulfillment_uid = Some(uid.into());
                    deal.arbiter_tx_hash = Some(hash.into());
                    "arbiterPending"
                }
            };
            deal.broadcast_status = Some(status.into());
            Ok(deal.clone())
        })?;
        Ok(())
    }
}

fn matching_receipt_status(receipt: &Value, hash: &str) -> Option<bool> {
    if !receipt["transactionHash"].as_str()?.eq_ignore_ascii_case(hash) {
        return None;
    }
    match receipt["status"].as_str()?.trim() {
        "0x1" | "1" => Some(true),
        "0x0" | "0" => Some(false),
        _ => None,
    }
}

impl RpcTxContext {
    async fn send_raw_and_poll(
        &self, to: &str, data: &[u8], gas: u64, label: &str,
        mut submission: Option<&mut Submission<'_>>, step: LiveStep<'_>,
    ) -> Result<(String, TxPollOutcome), ArkhaiError> {
        let signed = encode_signed_eip1559_tx(
            &self.signer, self.network.chain_id(), self.nonce, self.priority_fee, self.gas_price, gas, to, 0, data,
        ).map_err(|e| ArkhaiError::coded("signing_error", e.to_string()))?;
        let expected = format!("0x{}", hex::encode(keccak256_bytes(&signed)));
        if let Some(record) = submission.as_deref_mut() {
            record.record_pending(step, &expected)?;
        }
        let tx = format!("0x{}", hex::encode(signed));
        let send = json!({"jsonrpc":"2.0","id":10,"method":"eth_sendRawTransaction","params":[tx]});
        let reply = post_rpc_json(&self.client, &self.rpc_url, &send, label).await?;
        if !reply["error"].is_null() {
            return Err(ArkhaiError::coded("rpc_error", format!("{label} rejected: {}", reply["error"])));
        }
        let hash = reply["result"].as_str().filter(|s| s.starts_with("0x") && s.len() == 66)
            .ok_or_else(|| ArkhaiError::coded("transport_error", format!("{label} returned invalid tx hash")))?;
        if submission.is_some() && !hash.eq_ignore_ascii_case(&expected) {
            return Err(ArkhaiError::coded("rpc_error", "Transaction ID differs. Check the saved transaction status."));
        }
        let hash = if submission.is_some() { expected.as_str() } else { hash };
        let receipt = json!({"jsonrpc":"2.0","id":11,"method":"eth_getTransactionReceipt","params":[hash]});
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(self.poll_ms)).await;
            if let Ok(mut v) = post_rpc_json(&self.client, &self.rpc_url, &receipt, label).await
                && let Some(ok) = matching_receipt_status(&v["result"], hash) {
                if let Some(record) = submission.as_deref_mut() {
                    let escrow_uid = if ok {
                        self.network.escrow_contract().and_then(|c| extract_escrow_made_uid(&v["result"], c))
                    } else {
                        None
                    };
                    let receipt = OnchainReceiptStatus {
                        tx_hash: hash.into(),
                        status: if ok { "confirmed" } else { "reverted" }.into(),
                        escrow_uid,
                    };
                    record.deal = record.journal.apply_onchain_reconcile(&record.deal.deal_id, &receipt)?;
                }
                let outcome = if ok { TxPollOutcome::Confirmed(v["result"].take()) } else { TxPollOutcome::Reverted };
                return Ok((hash.into(), outcome));
            }
        }
        Ok((hash.into(), TxPollOutcome::Pending))
    }

    fn check_gas(&self, gas: u64, purpose: &str) -> Result<(), ArkhaiError> {
        let needed = self.gas_price.saturating_mul(u128::from(gas)).max(self.network.min_gas_wei());
        super::ensure(self.eth_wei >= needed, "insufficient_gas", format!(
            "Insufficient ETH gas on {}{purpose}: need ~{}, have {}.",
            self.network.label(), format_wei_eth(needed), format_wei_eth(self.eth_wei),
        ))
    }
}

struct RpcTxPrep<'a> {
    network: ArkhaiNetwork,
    custom_rpc: Option<&'a str>,
    private_key_hex: Zeroizing<String>,
    expected_address: &'a str,
    allow_loopback_http: bool,
    tor_proxy_url: Option<&'a str>,
    extra_calls: &'a [Value],
    rpc_label: &'a str,
}

async fn prepare_arkhai_rpc_tx(prep: RpcTxPrep<'_>) -> Result<RpcTxContext, ArkhaiError> {
    let RpcTxPrep {
        network, custom_rpc, mut private_key_hex, expected_address, allow_loopback_http, tor_proxy_url, extra_calls, rpc_label,
    } = prep;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *private_key_hex))
        .map_err(|_| ArkhaiError::coded("invalid_input", "invalid secp256k1 wallet key"))?;
    if !signer.payer_address().eq_ignore_ascii_case(expected_address.trim()) {
        return Err(ArkhaiError::coded(
            "wallet_mismatch",
            "Wallet private key does not match the authorized signing address.",
        ));
    }
    let mut batch = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]}),
        json!({"jsonrpc":"2.0","id":2,"method":"eth_getTransactionCount","params":[expected_address,"pending"]}),
        json!({"jsonrpc":"2.0","id":3,"method":"eth_gasPrice","params":[]}),
        json!({"jsonrpc":"2.0","id":4,"method":"eth_getBalance","params":[expected_address,"latest"]}),
    ];
    batch.extend_from_slice(extra_calls);
    let (rpc_url, client, batch_items) = rpc_batch(
        network, custom_rpc, allow_loopback_http, tor_proxy_url, Value::Array(batch), rpc_label,
    ).await?;
    let nonce = u64::try_from(rpc_number(&batch_items, 2, "eth_getTransactionCount")?)
        .map_err(|_| ArkhaiError::coded("rpc_error", "Invalid wallet nonce."))?;
    let gas_price = rpc_number(&batch_items, 3, "eth_gasPrice")?.saturating_mul(12).saturating_div(10).max(1_000_000);
    let priority_fee = (gas_price / 10).max(100_000);
    let eth_wei = rpc_number(&batch_items, 4, "eth_getBalance")?;
    let poll_ms = if allow_loopback_http { 25 } else { 1500 };
    Ok(RpcTxContext { network, poll_ms, rpc_url, client, signer, nonce, gas_price, priority_fee, eth_wei, batch_items })
}

/// Signs and broadcasts bounded `USDC.approve` (only if needed) + `ERC20EscrowObligation.doObligation`
/// over direct HTTPS (`PrivateCloud` only). Caller must verify Step A, Step B digest, and OS biometric auth first.
#[allow(clippy::too_many_arguments)]
pub async fn broadcast_create_escrow(
    network: ArkhaiNetwork,
    custom_rpc: Option<&str>,
    private_key_hex: Zeroizing<String>,
    expected_address: &str,
    arbiter_kind: ArbiterKind,
    demand_bytes: &[u8],
    amount_micro_usd: u64,
    expiration_unix: u64,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    allow_loopback_http: bool,
) -> Result<BroadcastEscrowOutcome, ArkhaiError> {
    broadcast_create_escrow_with_tor(LiveEscrowBroadcastRequest {
        network, custom_rpc, private_key_hex, expected_address, arbiter_kind, demand_bytes, amount_micro_usd, expiration_unix,
        transport: ArkhaiTransport {
            security_profile, offline: offline_session_enforced, tor_socks_proxy: None, allow_loopback_http,
        },
    }).await
}

pub struct LiveEscrowBroadcastRequest<'a> {
    pub network: ArkhaiNetwork,
    pub custom_rpc: Option<&'a str>,
    pub private_key_hex: Zeroizing<String>,
    pub expected_address: &'a str,
    pub arbiter_kind: ArbiterKind,
    pub demand_bytes: &'a [u8],
    pub amount_micro_usd: u64,
    pub expiration_unix: u64,
    pub transport: ArkhaiTransport<'a>,
}

pub async fn broadcast_create_escrow_with_tor(
    req: LiveEscrowBroadcastRequest<'_>,
) -> Result<BroadcastEscrowOutcome, ArkhaiError> {
    create_escrow(req, None).await
}

async fn create_escrow(
    req: LiveEscrowBroadcastRequest<'_>, mut submission: Option<Submission<'_>>,
) -> Result<BroadcastEscrowOutcome, ArkhaiError> {
    let LiveEscrowBroadcastRequest {
        network, custom_rpc, private_key_hex, expected_address, arbiter_kind, demand_bytes, amount_micro_usd, expiration_unix, transport,
    } = req;
    let proxy = require_arkhai_transport_posture(transport)?;
    let allow_loopback_http = transport.allow_loopback_http;
    super::ensure(amount_micro_usd > 0, "invalid_input", "escrow amount must be positive")?;
    super::ensure(expiration_unix > 0, "invalid_input", "expirationTime must be non-zero so expired escrows remain reclaimable")?;
    let escrow_contract = network.escrow_contract()
        .ok_or_else(|| ArkhaiError::coded("unpinned_contract", "Choose Ethereum Mainnet or Base Sepolia for escrow."))?;
    let arbiter_addr = network.arbiter_address(arbiter_kind)
        .ok_or_else(|| ArkhaiError::coded("unpinned_contract", "Arbiter contract is not pinned for this network"))?;
    let usdc = network.usdc_address();
    let bal_hex = format!("0x{}", hex::encode(encode_erc20_balance_of(expected_address)?));
    let allow_hex = format!("0x{}", hex::encode(encode_erc20_allowance(expected_address, escrow_contract)?));
    let mut tx = prepare_arkhai_rpc_tx(RpcTxPrep {
        network, custom_rpc, private_key_hex, expected_address, allow_loopback_http, tor_proxy_url: proxy.as_deref(),
        extra_calls: &[
            json!({"jsonrpc":"2.0","id":5,"method":"eth_call","params":[{"to":usdc,"data":bal_hex},"latest"]}),
            json!({"jsonrpc":"2.0","id":6,"method":"eth_call","params":[{"to":usdc,"data":allow_hex},"latest"]}),
        ], rpc_label: "Arkhai pre-flight RPC",
    }).await?;
    let usdc_bal = rpc_number(&tx.batch_items, 5, "USDC.balanceOf")?;
    let needs_approve = rpc_number(&tx.batch_items, 6, "USDC.allowance")? < u128::from(amount_micro_usd);
    tx.check_gas(ESCROW_GAS_LIMIT + if needs_approve { APPROVE_GAS_LIMIT } else { 0 }, "")?;
    super::ensure(usdc_bal >= u128::from(amount_micro_usd), "insufficient_balance", format!(
        "Insufficient USDC on {}: need {}, have {}.", network.label(),
        format_micro_usdc(amount_micro_usd), format_micro_usdc(usdc_bal.min(u128::from(u64::MAX)) as u64),
    ))?;

    let make_outcome = |approve_tx_hash, escrow_tx_hash, escrow_uid, confirmed, status: &str| {
        BroadcastEscrowOutcome {
            network, chain_id: network.chain_id(), escrow_contract: escrow_contract.into(), token_address: usdc.into(),
            arbiter_address: arbiter_addr.into(), approve_tx_hash, escrow_tx_hash, escrow_uid, confirmed, status: status.into(),
        }
    };
    let amount_be32 = u128_to_be32(amount_micro_usd.into());
    let mut approve_tx_hash = None;
    if needs_approve {
        let approve_cd = encode_erc20_approve(escrow_contract, &amount_be32)?;
        let (txh, poll) = tx.send_raw_and_poll(
            usdc, &approve_cd, APPROVE_GAS_LIMIT, "USDC approve", submission.as_mut(), LiveStep::Approve,
        ).await?;
        approve_tx_hash = Some(txh);
        match poll {
            TxPollOutcome::Confirmed(_) => tx.nonce = tx.nonce.saturating_add(1),
            TxPollOutcome::Pending => return Ok(make_outcome(approve_tx_hash, None, None, false, "approvePending")),
            TxPollOutcome::Reverted => return Ok(make_outcome(approve_tx_hash, None, None, false, "approveReverted")),
        }
    }

    let escrow_cd = encode_do_obligation(arbiter_addr, demand_bytes, usdc, &amount_be32, expiration_unix)?;
    let (escrow_tx, poll) = tx.send_raw_and_poll(
        escrow_contract, &escrow_cd, ESCROW_GAS_LIMIT, "Alkahest doObligation", submission.as_mut(), LiveStep::Lock,
    ).await?;
    let (escrow_uid, confirmed, status) = match poll {
        TxPollOutcome::Confirmed(r) => (extract_escrow_made_uid(&r, escrow_contract), true, "confirmed"),
        TxPollOutcome::Reverted => (None, false, "reverted"),
        TxPollOutcome::Pending => (None, false, "pendingReceipt"),
    };
    Ok(make_outcome(approve_tx_hash, Some(escrow_tx), escrow_uid, confirmed, status))
}

/// Signs and broadcasts network-specific Alkahest reclaim (`reclaimExpired` on Ethereum Mainnet,
/// `reclaim` on Base Sepolia) after deadline expiry.
#[allow(clippy::too_many_arguments)]
pub async fn broadcast_reclaim_escrow(
    network: ArkhaiNetwork,
    custom_rpc: Option<&str>,
    private_key_hex: Zeroizing<String>,
    expected_address: &str,
    escrow_uid: &str,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    allow_loopback_http: bool,
) -> Result<BroadcastReclaimOutcome, ArkhaiError> {
    broadcast_reclaim_escrow_with_tor(LiveReclaimBroadcastRequest {
        network, custom_rpc, private_key_hex, expected_address, escrow_uid,
        transport: ArkhaiTransport {
            security_profile, offline: offline_session_enforced, tor_socks_proxy: None, allow_loopback_http,
        },
    }).await
}

pub struct LiveReclaimBroadcastRequest<'a> {
    pub network: ArkhaiNetwork,
    pub custom_rpc: Option<&'a str>,
    pub private_key_hex: Zeroizing<String>,
    pub expected_address: &'a str,
    pub escrow_uid: &'a str,
    pub transport: ArkhaiTransport<'a>,
}

pub async fn broadcast_reclaim_escrow_with_tor(
    req: LiveReclaimBroadcastRequest<'_>,
) -> Result<BroadcastReclaimOutcome, ArkhaiError> {
    reclaim_escrow(req, None).await
}

async fn reclaim_escrow(
    req: LiveReclaimBroadcastRequest<'_>, mut submission: Option<Submission<'_>>,
) -> Result<BroadcastReclaimOutcome, ArkhaiError> {
    let LiveReclaimBroadcastRequest {
        network, custom_rpc, private_key_hex, expected_address, escrow_uid, transport,
    } = req;
    let proxy = require_arkhai_transport_posture(transport)?;
    let allow_loopback_http = transport.allow_loopback_http;
    let escrow_contract = network.escrow_contract().ok_or_else(|| {
        ArkhaiError::coded("unpinned_contract", "No live Alkahest escrow contract pinned for this network")
    })?;
    let calldata = encode_reclaim(network, escrow_uid)?;
    let tx = prepare_arkhai_rpc_tx(RpcTxPrep {
        network, custom_rpc, private_key_hex, expected_address, allow_loopback_http, tor_proxy_url: proxy.as_deref(),
        extra_calls: &[], rpc_label: "Arkhai reclaim RPC",
    }).await?;
    tx.check_gas(RECLAIM_GAS_LIMIT, " to reclaim")?;
    let (tx_hash, poll) = tx.send_raw_and_poll(
        escrow_contract, &calldata, RECLAIM_GAS_LIMIT, "Alkahest reclaim", submission.as_mut(), LiveStep::Reclaim,
    ).await?;
    let (confirmed, status) = match poll {
        TxPollOutcome::Confirmed(_) => (true, "reclaimed"),
        TxPollOutcome::Reverted => (false, "reclaimReverted"),
        TxPollOutcome::Pending => (false, "reclaimPending"),
    };
    Ok(BroadcastReclaimOutcome {
        network,
        chain_id: network.chain_id(),
        reclaim_tx_hash: tx_hash,
        confirmed,
        status: status.into(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastArbiterOutcome {
    pub network: ArkhaiNetwork,
    pub chain_id: u64,
    pub arbiter_address: String,
    pub arbiter_tx_hash: String,
    pub confirmed: bool,
    pub status: String,
}

pub struct LiveArbiterReleaseRequest<'a> {
    pub network: ArkhaiNetwork,
    pub custom_rpc: Option<&'a str>,
    pub private_key_hex: Zeroizing<String>,
    pub expected_address: &'a str,
    pub arbiter_kind: ArbiterKind,
    pub escrow_uid: &'a str,
    pub fulfillment_uid: &'a str,
    /// For trusted oracle releases, use [`build_raw_demand_commitment_bytes`].
    pub demand_bytes: &'a [u8],
    pub decision: bool,
    pub transport: ArkhaiTransport<'a>,
}

pub async fn broadcast_arbiter_release_with_tor(
    req: LiveArbiterReleaseRequest<'_>,
) -> Result<BroadcastArbiterOutcome, ArkhaiError> {
    release_escrow(req, None).await
}

async fn release_escrow(
    req: LiveArbiterReleaseRequest<'_>, mut submission: Option<Submission<'_>>,
) -> Result<BroadcastArbiterOutcome, ArkhaiError> {
    let proxy = require_arkhai_transport_posture(req.transport)?;
    let network = req.network;
    let data = match req.arbiter_kind.contract() {
        ArbiterKind::Trivial => return Err(ArkhaiError::coded(
            "invalid_input", "Trivial arbiter releases automatically without an on-chain arbitration transaction.",
        )),
        ArbiterKind::TrustedOracle => encode_trusted_oracle_arbitrate(req.fulfillment_uid, req.demand_bytes, req.decision)?,
        _ => {
            super::ensure(req.decision, "invalid_input", "Confirmation can only approve a fulfillment.")?;
            encode_confirmation_confirm(req.fulfillment_uid, req.escrow_uid)?
        }
    };
    let arbiter = network.arbiter_address(req.arbiter_kind)
        .ok_or_else(|| ArkhaiError::coded("unpinned_contract", "No arbiter pinned for this network."))?;
    super::verify_arkhai_contract(network.chain_id(), arbiter, true)?;
    let tx = prepare_arkhai_rpc_tx(RpcTxPrep {
        network, custom_rpc: req.custom_rpc, private_key_hex: req.private_key_hex, expected_address: req.expected_address,
        allow_loopback_http: req.transport.allow_loopback_http, tor_proxy_url: proxy.as_deref(),
        extra_calls: &[], rpc_label: "Arkhai arbiter",
    }).await?;
    tx.check_gas(ARBITER_GAS_LIMIT, " for arbitration")?;
    let (arbiter_tx_hash, poll) = tx.send_raw_and_poll(
        arbiter, &data, ARBITER_GAS_LIMIT, "Alkahest arbitration", submission.as_mut(), LiveStep::Arbitrate(req.fulfillment_uid),
    ).await?;
    let (confirmed, status) = match poll {
        TxPollOutcome::Confirmed(_) => (true, "confirmed"),
        TxPollOutcome::Reverted => (false, "arbiterReverted"),
        TxPollOutcome::Pending => (false, "arbiterPending"),
    };
    Ok(BroadcastArbiterOutcome {
        network, chain_id: network.chain_id(), arbiter_address: arbiter.into(), arbiter_tx_hash, confirmed, status: status.into(),
    })
}

/// Checks an on-chain transaction receipt and extracts `EscrowMade` `escrowUid` if mined.
pub async fn reconcile_onchain_tx(
    network: ArkhaiNetwork,
    custom_rpc: Option<&str>,
    tx_hash: &str,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    allow_loopback_http: bool,
) -> Result<OnchainReceiptStatus, ArkhaiError> {
    reconcile_onchain_tx_with_tor(network, custom_rpc, tx_hash, ArkhaiTransport {
        security_profile, offline: offline_session_enforced, tor_socks_proxy: None, allow_loopback_http,
    }).await
}

pub async fn reconcile_onchain_tx_with_tor(
    network: ArkhaiNetwork, custom_rpc: Option<&str>, tx_hash: &str, transport: ArkhaiTransport<'_>,
) -> Result<OnchainReceiptStatus, ArkhaiError> {
    let proxy = require_arkhai_transport_posture(transport)?;
    let trimmed = tx_hash.trim();
    if trimmed.len() != 66 || !trimmed.starts_with("0x") || !trimmed[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ArkhaiError::coded("invalid_input", "txHash must be 32-byte 0x hex"));
    }
    let batch = json!([
        {"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]},
        {"jsonrpc":"2.0","id":2,"method":"eth_getTransactionReceipt","params":[trimmed]}
    ]);
    let (_, _, items) = rpc_batch(
        network, custom_rpc, transport.allow_loopback_http, proxy.as_deref(), batch, "Arkhai receipt reconcile",
    ).await?;
    let res = items.iter().find(|v| v["id"] == 2).map(|v| &v["result"]);
    let status = match res.and_then(|receipt| matching_receipt_status(receipt, trimmed)) {
        Some(true) => "confirmed",
        Some(false) => "reverted",
        None => "pending",
    };
    let escrow_uid = if status == "confirmed" {
        network.escrow_contract().and_then(|c| extract_escrow_made_uid(res?, c))
    } else {
        None
    };
    Ok(OnchainReceiptStatus { tx_hash: trimmed.into(), status: status.into(), escrow_uid })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiClearSignField {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiClearSignStep {
    pub step_label: String,
    pub contract_name: String,
    pub contract_address: String,
    pub method_signature: String,
    pub selector_hex: String,
    pub calldata_sha256: String,
    pub estimated_gas_limit: u64,
    pub fields: Vec<ArkhaiClearSignField>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArkhaiClearSignPreview {
    pub deal_id: String,
    pub action_kind: String,
    pub live_broadcast: bool,
    pub wallet_bound: bool,
    pub network: ArkhaiNetwork,
    pub chain_id: u64,
    pub escrow_contract: Option<String>,
    pub token_contract: Option<String>,
    pub arbiter_contract: Option<String>,
    pub exact_usdc_display: String,
    pub max_cost_micro_usd: u64,
    pub reclaim_deadline_utc: String,
    pub steps: Vec<ArkhaiClearSignStep>,
    pub clear_signing_digest_hex: String,
    pub approval_binding_v3: ApprovalBindingV3,
    pub approval_binding_sha256: String,
    pub warnings: Vec<String>,
}

const PREVIEW_PLACEHOLDER_ORACLE: &str = "0x0000000000000000000000000000000000000001";

fn sha256_prefixed_bytes(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn cs_field(label: &str, value: impl Into<String>) -> ArkhaiClearSignField {
    ArkhaiClearSignField { label: label.into(), value: value.into() }
}

fn selector_hex_of(sig: &str) -> String {
    format!("0x{}", hex::encode(abi_selector(sig)))
}

/// Builds a deterministic ERC-7730 clear-sign calldata preview and exact-effect
/// `ApprovalBindingV3` for locking or reclaiming an Alkahest escrow deal.
pub fn build_arkhai_clear_sign_preview(
    deal: &AlkahestDeal,
    action_kind: &str,
    wallet_address: Option<&str>,
    live_policy: &PolicySnapshot,
    now: DateTime<Utc>,
) -> Result<ArkhaiClearSignPreview, ArkhaiError> {
    let kind = match action_kind.trim().to_ascii_lowercase().as_str() {
        "" | "lock" | "live_lock_escrow" | "approve_step_b" => "lock",
        "reclaim" | "live_reclaim_escrow" => "reclaim",
        other => {
            return Err(ArkhaiError::coded("invalid_input", format!("unknown actionKind '{other}'")));
        }
    };
    let dl = DateTime::parse_from_rfc3339(&deal.terms.reclaim_deadline_utc)
        .map_err(|_| ArkhaiError::coded("invalid_input", "invalid reclaimDeadlineUtc"))?
        .with_timezone(&Utc);
    let exp_unix = u64::try_from(dl.timestamp())
        .map_err(|_| ArkhaiError::coded("invalid_input", "invalid expiration timestamp"))?;
    let amount_micro = deal
        .terms
        .total_cents
        .checked_mul(10_000)
        .ok_or_else(|| ArkhaiError::coded("arithmetic_overflow", "USDC amount overflow"))?;
    let exact_usdc_display = format!("{} USDC", format_usd_cents(deal.terms.total_cents));
    let clean_wallet = wallet_address.map(str::trim).filter(|s| !s.is_empty());
    let wallet_bound = !deal.live_broadcast || clean_wallet.is_some();
    let mut warnings = Vec::new();
    let mut steps = Vec::new();
    let (escrow_opt, token_opt, arbiter_opt, op_kind, stage, destination, max_cost) =
        if !deal.live_broadcast {
            if kind == "reclaim" {
                return Err(ArkhaiError::coded(
                    "invalid_transition",
                    "Local simulation reclaim does not sign on-chain calldata.",
                ));
            }
            let sim_sig = "simulateDoObligation(bytes32,uint256,uint64)";
            let sim_payload = format!(
                "{}:{}:{}:{amount_micro}:{exp_unix}",
                deal.deal_id, deal.terms.approval_digest_a, deal.terms.approval_digest_b
            );
            steps.push(ArkhaiClearSignStep {
                step_label: "Simulated Alkahest Lock".into(),
                contract_name: "Local Simulation".into(),
                contract_address: "local-simulation".into(),
                method_signature: sim_sig.into(),
                selector_hex: selector_hex_of(sim_sig),
                calldata_sha256: sha256_prefixed_bytes(sim_payload.as_bytes()),
                estimated_gas_limit: 0,
                fields: vec![
                    cs_field("Maximum Cost", format!("{exact_usdc_display} (simulated)")),
                    cs_field("Hardware", format!("{} × {} ({} h)", deal.terms.gpu_count, deal.terms.gpu.as_str(), deal.terms.hours)),
                    cs_field("Reclaim Deadline", deal.terms.reclaim_deadline_utc.clone()),
                    cs_field("Step B Digest", deal.terms.approval_digest_b.clone()),
                ],
            });
            warnings.push("Simulation mode — zero funds leave your wallet.".into());
            (
                None,
                None,
                None,
                "arkhai.simulate_lock",
                ApprovalStage::ClaimOrFund,
                "simulation:alkahest".to_string(),
                0u64,
            )
        } else {
            let escrow = deal.network.escrow_contract().ok_or_else(|| {
                ArkhaiError::coded(
                    "unpinned_contract",
                    format!("Alkahest escrow is not deployed on {} yet.", deal.network.label()),
                )
            })?;
            let token = deal.network.usdc_address();
            let arbiter = deal.network.arbiter_address(deal.arbiter_kind).ok_or_else(|| {
                ArkhaiError::coded("unpinned_contract", "No pinned Alkahest arbiter for network")
            })?;
            let oracle = clean_wallet.unwrap_or(PREVIEW_PLACEHOLDER_ORACLE);
            if clean_wallet.is_none() {
                warnings.push("Create your Arkhai Wallet to bind your oracle address before signing.".into());
            }
            if kind == "lock" {
                let amount_be32 = u128_to_be32(u128::from(amount_micro));
                if deal.broadcast_status.as_deref() != Some("approveConfirmed") {
                    let approve_sig = "approve(address,uint256)";
                    let approve_data = encode_erc20_approve(escrow, &amount_be32)?;
                    steps.push(ArkhaiClearSignStep {
                        step_label: "1. Bounded USDC Allowance".into(),
                        contract_name: "USDC (ERC-20)".into(),
                        contract_address: token.into(),
                        method_signature: approve_sig.into(),
                        selector_hex: selector_hex_of(approve_sig),
                        calldata_sha256: sha256_prefixed_bytes(&approve_data),
                        estimated_gas_limit: APPROVE_GAS_LIMIT,
                        fields: vec![
                            cs_field("Spender", escrow),
                            cs_field("Exact Cap", format!("{exact_usdc_display} (never unlimited)")),
                        ],
                    });
                }
                let demand = build_demand_commitment_bytes(
                    &deal.deal_id,
                    &deal.terms.approval_digest_a,
                    &deal.terms.approval_digest_b,
                    deal.arbiter_kind,
                    oracle,
                )?;
                let lock_sig = "doObligation((address,bytes,address,uint256),uint64)";
                let lock_data = encode_do_obligation(arbiter, &demand, token, &amount_be32, exp_unix)?;
                let step_lbl = if steps.is_empty() {
                    "1. Lock Alkahest Escrow (Allowance Confirmed)"
                } else {
                    "2. Lock Alkahest Escrow"
                };
                steps.push(ArkhaiClearSignStep {
                    step_label: step_lbl.into(),
                    contract_name: "Alkahest ERC20EscrowObligation".into(),
                    contract_address: escrow.into(),
                    method_signature: lock_sig.into(),
                    selector_hex: selector_hex_of(lock_sig),
                    calldata_sha256: sha256_prefixed_bytes(&lock_data),
                    estimated_gas_limit: ESCROW_GAS_LIMIT,
                    fields: vec![
                        cs_field("Escrow Amount", exact_usdc_display.clone()),
                        cs_field("Arbiter", arbiter),
                        cs_field("Buyer Oracle", oracle),
                        cs_field("Reclaim After", deal.terms.reclaim_deadline_utc.clone()),
                        cs_field("Demand Hash", sha256_prefixed_bytes(&demand)),
                    ],
                });
                (
                    Some(escrow.to_string()),
                    Some(token.to_string()),
                    Some(arbiter.to_string()),
                    "arkhai.live_lock_escrow",
                    ApprovalStage::ClaimOrFund,
                    format!("eip155:{}:{escrow}", deal.network.chain_id()),
                    amount_micro,
                )
            } else {
                let uid = deal.escrow_uid.as_deref().ok_or_else(|| {
                    ArkhaiError::coded(
                        "invalid_transition",
                        "Missing on-chain escrowUid. Select Check Status first.",
                    )
                })?;
                let reclaim_sig = match deal.network {
                    ArkhaiNetwork::EthereumMainnet => "reclaimExpired(bytes32)",
                    ArkhaiNetwork::BaseSepolia => "reclaim(bytes32)",
                    ArkhaiNetwork::BaseMainnet => {
                        return Err(ArkhaiError::coded(
                            "unpinned_contract",
                            "Alkahest escrow is not deployed on Base Mainnet yet.",
                        ));
                    }
                };
                let reclaim_data = encode_reclaim(deal.network, uid)?;
                if now < dl {
                    warnings.push(format!(
                        "On-chain reclaim unlocks after {} UTC.",
                        deal.terms.reclaim_deadline_utc
                    ));
                }
                steps.push(ArkhaiClearSignStep {
                    step_label: "1. Reclaim Expired Escrow".into(),
                    contract_name: "Alkahest ERC20EscrowObligation".into(),
                    contract_address: escrow.into(),
                    method_signature: reclaim_sig.into(),
                    selector_hex: selector_hex_of(reclaim_sig),
                    calldata_sha256: sha256_prefixed_bytes(&reclaim_data),
                    estimated_gas_limit: RECLAIM_GAS_LIMIT,
                    fields: vec![
                        cs_field("Escrow UID", uid),
                        cs_field("Refund Cap", exact_usdc_display.clone()),
                        cs_field("Recipient", oracle),
                    ],
                });
                (
                    Some(escrow.to_string()),
                    Some(token.to_string()),
                    Some(arbiter.to_string()),
                    "arkhai.live_reclaim_escrow",
                    ApprovalStage::Execute,
                    format!("eip155:{}:{escrow}", deal.network.chain_id()),
                    0u64,
                )
            }
        };
    let step_digests: Vec<Value> = steps
        .iter()
        .map(|s| {
            json!({
                "contract": s.contract_address,
                "selector": s.selector_hex,
                "calldataSha256": s.calldata_sha256,
            })
        })
        .collect();
    let clear_signing_digest_hex = sha256_prefixed_jcs(&json!({
        "kind": "arkhai.erc7730.v1",
        "dealId": deal.deal_id,
        "actionKind": kind,
        "liveBroadcast": deal.live_broadcast,
        "chainId": deal.network.chain_id(),
        "maxCostMicroUsd": max_cost,
        "reclaimDeadlineUtc": deal.terms.reclaim_deadline_utc,
        "steps": step_digests,
    }))
    .map_err(|e| ArkhaiError::coded("serialization_error", e.to_string()))?;
    let ten_min = now + ChronoDuration::minutes(10);
    let approval_exp = if kind == "lock" && dl < ten_min && dl > now { dl } else { ten_min };
    let approval_binding_v3 = ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: Uuid::new_v4(),
        operation_kind: op_kind.into(),
        stage,
        destination,
        artifact_or_args_sha256: clear_signing_digest_hex.clone(),
        max_cost_micro_usd: max_cost,
        currency: "USDC".into(),
        expires_at_rfc3339: approval_exp.to_rfc3339(),
        policy_epoch: live_policy.policy_epoch,
        posture_hash: live_policy.posture_hash.clone(),
        challenge_nonce: format!("ark-{}-{}", deal.deal_id, &Uuid::new_v4().simple().to_string()[..10]),
        approving_principal_id: Uuid::nil(),
        approving_device_id: "local-owner-verified".into(),
    };
    let approval_binding_sha256 = approval_binding_v3
        .canonical_sha256()
        .map_err(|e| ArkhaiError::coded("serialization_error", e.to_string()))?;
    Ok(ArkhaiClearSignPreview {
        deal_id: deal.deal_id.clone(),
        action_kind: kind.into(),
        live_broadcast: deal.live_broadcast,
        wallet_bound,
        network: deal.network,
        chain_id: deal.network.chain_id(),
        escrow_contract: escrow_opt,
        token_contract: token_opt,
        arbiter_contract: arbiter_opt,
        exact_usdc_display,
        max_cost_micro_usd: max_cost,
        reclaim_deadline_utc: deal.terms.reclaim_deadline_utc.clone(),
        steps,
        clear_signing_digest_hex,
        approval_binding_v3,
        approval_binding_sha256,
        warnings,
    })
}
