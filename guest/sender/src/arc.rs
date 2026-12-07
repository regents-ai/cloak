//! Live Arc Mainnet (chain ID 5042, Circle domain 26) and Circle CCTP V2 /
//! Circle Gateway execution over audited `alloy` primitives.
//!
//! Security boundaries:
//! - Arc is explicitly a public ledger (`supportsOnChainPrivacy == false` until
//!   Arc's confidential/privacy sector launches).
//! - Every signed broadcast verifies `eth_chainId` against the expected chain
//!   before submitting a transaction.
//! - Private keys exist in memory only for the duration of one signed request
//!   and never appear in logs or error strings.

use alloy::network::EthereumWallet;
use alloy::primitives::{address, Address, Bytes, FixedBytes, B256, U256};
use alloy::providers::{Provider, ProviderBuilder, RootProvider};
use alloy::rpc::client::ClientBuilder;
use alloy::rpc::types::TransactionReceipt;
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::{Signer, SignerSync};
use alloy::sol_types::{Eip712Domain, SolStruct};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{fresh, hex, signer, Amount, Code, Network, Stop, BASE_CHAIN, BASE_RPC_FALLBACKS, BASE_RPC_URL, BASE_USDC};

/// Arc Mainnet EVM chain ID (`0x13b2`).
pub const ARC_CHAIN_ID: u64 = 5042;
/// Circle CCTP / Gateway domain IDs verified against `https://gateway-api.circle.com/v1/info`.
pub const ETH_DOMAIN: u32 = 0;
pub const BASE_DOMAIN: u32 = 6;
pub const ARC_DOMAIN: u32 = 26;

pub const ETH_CHAIN_ID: u64 = 1;
pub const ARC_RPC_URL: &str = "https://rpc.mainnet.arc.io";
pub const ETH_RPC_URL: &str = "https://ethereum-rpc.publicnode.com";
pub const CIRCLE_GATEWAY_API: &str = "https://gateway-api.circle.com";
pub const CIRCLE_IRIS_API: &str = "https://iris-api.circle.com";

/// Minimum Arc USDC reserve (0.01 USDC = 10,000 micro-units) kept for native Arc USDC gas
/// (including two-tx `approve` + `depositForBurn` / `deposit` sequences) so a user attempting
/// to spend 100% of their Arc balance gets a clear preflight error instead of an out-of-gas revert.
pub const ARC_MIN_GAS_RESERVE_MICROS: u128 = 10_000;

/// Hard upper bound ($50 USDC) on Circle Gateway `maxFee` so a spoofed/corrupted fee quote
/// can never trick the wallet into signing an unbounded EIP-712 `BurnIntent`.
pub const GATEWAY_MAX_FEE_CEILING_MICROS: u128 = 50_000_000;

fn check_balance_with_arc_gas(balance: U256, value: U256, is_arc: bool, action: &str) -> Result<(), Stop> {
    if balance < value {
        return Err(Stop::new(Code::NoFunds, format!("insufficient USDC balance for {action}")));
    }
    if is_arc {
        let remaining = balance - value;
        if remaining < U256::from(ARC_MIN_GAS_RESERVE_MICROS) {
            return Err(Stop::new(
                Code::NoFunds,
                format!("leave at least $0.01 Arc USDC for native gas before {action}"),
            ));
        }
    }
    Ok(())
}

/// Validates a Circle Gateway `transferId` before interpolating it into a URL path.
pub fn is_valid_transfer_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// ~1-day block-height buffer added above Circle Gateway's minimum
/// `burnIntentExpirationHeight` so fast source chains (e.g. Arc's ~0.5s block time)
/// never reject a freshly signed `BurnIntent` as expired while in transit.
pub fn gateway_expiration_buffer_blocks(domain: u32) -> u64 {
    match domain {
        ARC_DOMAIN => 172_800,  // ~24h at ~0.5s/block (matches Circle /v1/estimate)
        BASE_DOMAIN => 43_200,  // ~24h at ~2s/block
        ETH_DOMAIN => 7_200,    // ~24h at ~12s/block
        _ => 10_000,
    }
}

/// Verified mainnet contract addresses (checked live via `eth_getCode`).
/// Arc's ERC-20 USDC interface uses 6 decimals while native `eth_getBalance` uses 18 decimals.
pub const ARC_USDC: Address = address!("3600000000000000000000000000000000000000");
pub const ETH_USDC: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
pub const TOKEN_MESSENGER_V2: Address = address!("28b5a0e9C621a5BadaA536219b3a228C8168cf5d");
pub const MESSAGE_TRANSMITTER_V2: Address = address!("81D40F21F12A8F0E3252Bccb954D722d4c464B64");
pub const GATEWAY_WALLET: Address = address!("77777777Dcc4d5A8B6E418Fd04D8997ef11000eE");
pub const GATEWAY_MINTER: Address = address!("2222222d7164433c4C09B0b0D809a9b52C04C205");

alloy::sol! {
    #[sol(rpc)]
    interface IArcERC20 {
        function balanceOf(address owner) external view returns (uint256);
        function allowance(address owner, address spender) external view returns (uint256);
        function approve(address spender, uint256 value) external returns (bool);
        function transfer(address to, uint256 value) external returns (bool);
    }

    #[sol(rpc)]
    interface ITokenMessengerV2 {
        function depositForBurn(
            uint256 amount,
            uint32 destinationDomain,
            bytes32 mintRecipient,
            address burnToken,
            bytes32 destinationCaller,
            uint256 maxFee,
            uint32 minFinalityThreshold
        ) external;
    }

    #[sol(rpc)]
    interface IMessageTransmitterV2 {
        function usedNonces(bytes32 nonce) external view returns (uint256);
        function receiveMessage(bytes calldata message, bytes calldata attestation) external returns (bool);
    }

    #[sol(rpc)]
    interface IGatewayWallet {
        function deposit(address token, uint256 value) external;
    }

    #[sol(rpc)]
    interface IGatewayMinter {
        function gatewayMint(bytes calldata attestationPayload, bytes calldata signature) external;
    }

    /// Circle Gateway EIP-712 `TransferSpec` struct (v1).
    #[derive(Debug, PartialEq, Eq)]
    struct TransferSpec {
        uint32 version;
        uint32 sourceDomain;
        uint32 destinationDomain;
        bytes32 sourceContract;
        bytes32 destinationContract;
        bytes32 sourceToken;
        bytes32 destinationToken;
        bytes32 sourceDepositor;
        bytes32 destinationRecipient;
        bytes32 sourceSigner;
        bytes32 destinationCaller;
        uint256 value;
        bytes32 salt;
        bytes hookData;
    }

    /// Circle Gateway EIP-712 `BurnIntent` struct (v1).
    #[derive(Debug, PartialEq, Eq)]
    struct BurnIntent {
        uint256 maxBlockHeight;
        uint256 maxFee;
        TransferSpec spec;
    }
}

/// Circle Gateway cross-chain EIP-712 domain (`GatewayWallet`, version `1`,
/// intentionally omitting `chainId` and `verifyingContract` per Circle spec).
pub fn gateway_eip712_domain() -> Eip712Domain {
    Eip712Domain::new(Some("GatewayWallet".into()), Some("1".into()), None, None, None)
}

/// Left-pads a 20-byte EVM address into Circle's canonical 32-byte `bytes32` format.
pub fn address_to_bytes32(addr: Address) -> FixedBytes<32> {
    let mut out = [0u8; 32];
    out[12..].copy_from_slice(addr.as_slice());
    FixedBytes::from(out)
}

/// Returns `(chain_id, usdc_token, rpc_urls)` for a supported Circle domain.
pub fn domain_config(network: &Network, domain: u32) -> Result<(u64, Address, Vec<&str>), Stop> {
    match domain {
        ARC_DOMAIN => Ok((ARC_CHAIN_ID, ARC_USDC, vec![ARC_RPC_URL])),
        BASE_DOMAIN => {
            let urls = if network.base == BASE_RPC_URL {
                BASE_RPC_FALLBACKS.to_vec()
            } else {
                vec![network.base.as_str()]
            };
            Ok((BASE_CHAIN, BASE_USDC, urls))
        }
        ETH_DOMAIN => Ok((ETH_CHAIN_ID, ETH_USDC, vec![ETH_RPC_URL])),
        other => Err(Stop::failed(format!("unsupported Circle domain {other}"))),
    }
}

fn read_provider(network: &Network, rpc_url: &str) -> Result<RootProvider, Stop> {
    let url = rpc_url
        .parse()
        .map_err(|e| Stop::failed(format!("RPC URL {rpc_url}: {e}")))?;
    Ok(ProviderBuilder::default()
        .connect_client(ClientBuilder::default().http_with_client(network.rpc_client(&fresh())?, url)))
}

async fn verify_chain<P: Provider>(provider: &P, expected_chain_id: u64) -> Result<(), Stop> {
    let actual = provider.get_chain_id().await?;
    if actual != expected_chain_id {
        return Err(Stop::failed(format!(
            "RPC chain ID mismatch: expected {expected_chain_id}, got {actual}"
        )));
    }
    Ok(())
}

/// Connects a signing provider by trying every candidate RPC URL in `urls` until one
/// answers `eth_chainId` matching `expected_chain_id`.
async fn select_verified_rpc_url(
    network: &Network,
    expected_chain_id: u64,
    urls: &[&str],
) -> Result<reqwest::Url, Stop> {
    let mut last_err = None;
    for raw_url in urls {
        let provider = match read_provider(network, raw_url) {
            Ok(p) => p,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        match verify_chain(&provider, expected_chain_id).await {
            Ok(()) => {
                let parsed = raw_url
                    .parse()
                    .map_err(|e| Stop::failed(format!("RPC URL {raw_url}: {e}")))?;
                return Ok(parsed);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed(format!("no healthy RPC for chain {expected_chain_id}"))))
}

/// Verifies that a mined transaction receipt succeeded (`status == true`).
/// Prevents silently reporting reverted approvals, transfers, burns, or mints as success.
fn require_success_receipt(receipt: TransactionReceipt, label: &str) -> Result<TransactionReceipt, Stop> {
    if !receipt.status() {
        return Err(Stop::failed(format!(
            "{label} reverted on-chain (tx {:#x})",
            receipt.transaction_hash
        )));
    }
    Ok(receipt)
}

/// Reads live Arc (`5042`) native 18-decimal + ERC-20 6-decimal USDC balances,
/// Base (`8453`) USDC balance, Circle Gateway unified balances (`26`, `6`, `0`),
/// and CCTP V2 Arc→Base fast fee quote.
pub async fn arc_status(network: &Network, address: Address) -> Result<Value, Stop> {
    let arc_rpc = read_provider(network, ARC_RPC_URL)?;
    verify_chain(&arc_rpc, ARC_CHAIN_ID).await?;

    let arc_usdc = IArcERC20::new(ARC_USDC, &arc_rpc);
    let native_fut = arc_rpc.get_balance(address);
    let erc20_call = arc_usdc.balanceOf(address);
    let block_fut = arc_rpc.get_block_number();
    let base_fut = read_base_usdc(network, address);
    let gateway_fut = fetch_gateway_balances(network, address);
    let iris_fut = fetch_iris_fast_fee_bps(network, ARC_DOMAIN, BASE_DOMAIN);

    let (native_res, erc20_res, block_res, base_res, gateway_res, iris_res) = tokio::join!(
        native_fut,
        erc20_call.call(),
        block_fut,
        base_fut,
        gateway_fut,
        iris_fut
    );
    let native_wei = native_res?;
    let erc20_units = u128::try_from(erc20_res?)
        .map_err(|_| Stop::failed("Arc ERC-20 USDC balance exceeds u128"))?;
    let block_number = block_res?;

    // Optional companion reads (Base USDC, Circle Gateway balances, IRIS v2 fee quote):
    // best-effort so Arc status stays responsive even if a secondary endpoint is slow.
    let base_usdc = base_res.ok();
    let gateway_balances = gateway_res.unwrap_or_default();
    let fast_fee_bps = iris_res.ok();

    Ok(json!({
        "chainId": ARC_CHAIN_ID,
        "blockNumber": block_number,
        "nativeWei": native_wei.to_string(),
        "erc20Units": Amount(erc20_units),
        "baseUsdcUnits": base_usdc.map(Amount),
        "gatewayArcUnits": Amount(gateway_balances.arc),
        "gatewayBaseUnits": Amount(gateway_balances.base),
        "gatewayEthUnits": Amount(gateway_balances.ethereum),
        "cctpArcToBaseFastFeeBps": fast_fee_bps,
    }))
}

async fn read_base_usdc(network: &Network, address: Address) -> Result<u128, Stop> {
    let (_, _, urls) = domain_config(network, BASE_DOMAIN)?;
    let mut last_err = None;
    for raw_url in urls {
        let provider = read_provider(network, raw_url)?;
        match IArcERC20::new(BASE_USDC, &provider).balanceOf(address).call().await {
            Ok(bal) => {
                return u128::try_from(bal)
                    .map_err(|_| Stop::failed("Base USDC balance exceeds u128"));
            }
            Err(err) => last_err = Some(Stop::from(err)),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
}

#[derive(Default)]
struct GatewayBalanceSummary {
    arc: u128,
    base: u128,
    ethereum: u128,
}

#[derive(Deserialize)]
struct GatewayBalancesResponse {
    balances: Vec<GatewayBalanceEntry>,
}

#[derive(Deserialize)]
struct GatewayBalanceEntry {
    domain: u32,
    balance: String,
}

/// Strictly parses Circle Gateway decimal USDC strings (e.g. `"12.50"`, `"0"`, `"5.123456"`)
/// into exact 6-decimal micro-units without floating-point rounding. Rejects scientific notation,
/// negative numbers, suffixes, or overflow; when `round_up` is true, any non-zero digits past the
/// 6th decimal place round UP by 1 micro-unit so fee quotes never under-estimate.
pub fn parse_decimal_usdc_micros_checked(raw: &str, round_up: bool) -> Result<u128, Stop> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('-') || s.starts_with('+') {
        return Err(Stop::failed(format!("invalid decimal USDC amount '{raw}'")));
    }
    let mut parts = s.split('.');
    let whole_str = parts.next().unwrap_or("");
    let frac_str = parts.next();
    if parts.next().is_some() {
        return Err(Stop::failed(format!("invalid decimal USDC amount '{raw}'")));
    }
    if whole_str.is_empty() && frac_str.is_none_or(|f| f.is_empty()) {
        return Err(Stop::failed(format!("invalid decimal USDC amount '{raw}'")));
    }
    if !whole_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Stop::failed(format!("invalid decimal USDC amount '{raw}'")));
    }
    let whole: u128 = if whole_str.is_empty() {
        0
    } else {
        whole_str
            .parse()
            .map_err(|_| Stop::failed(format!("USDC whole part overflow in '{raw}'")))?
    };
    let (frac, bump) = if let Some(frac_raw) = frac_str {
        if !frac_raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Stop::failed(format!("invalid decimal USDC fraction in '{raw}'")));
        }
        let prefix: String = frac_raw.chars().take(6).collect();
        let padded = format!("{prefix:0<6}");
        let frac_val: u128 = padded
            .parse()
            .map_err(|_| Stop::failed(format!("USDC fraction overflow in '{raw}'")))?;
        let has_tail = round_up && frac_raw.chars().skip(6).any(|c| c != '0');
        (frac_val, u128::from(has_tail))
    } else {
        (0u128, 0u128)
    };
    whole
        .checked_mul(1_000_000)
        .and_then(|v| v.checked_add(frac))
        .and_then(|v| v.checked_add(bump))
        .ok_or_else(|| Stop::failed(format!("USDC micro-unit overflow in '{raw}'")))
}

/// Parses Circle Gateway decimal USDC balance strings into exact 6-decimal micro-units
/// (returning 0 on unparseable balance display entries).
pub fn parse_decimal_usdc_micros(raw: &str) -> u128 {
    parse_decimal_usdc_micros_checked(raw, false).unwrap_or(0)
}

async fn fetch_gateway_balances(network: &Network, address: Address) -> Result<GatewayBalanceSummary, Stop> {
    let client = network.rpc_client(&fresh())?;
    let depositor = format!("{address:#x}");
    let body = json!({
        "token": "USDC",
        "sources": [
            { "domain": ARC_DOMAIN, "depositor": depositor },
            { "domain": BASE_DOMAIN, "depositor": depositor },
            { "domain": ETH_DOMAIN, "depositor": depositor },
        ]
    });
    let resp = client
        .post(format!("{CIRCLE_GATEWAY_API}/v1/balances"))
        .json(&body)
        .send()
        .await?
        .error_for_status()?;
    let parsed: GatewayBalancesResponse = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle Gateway balances JSON: {e}")))?;
    let mut summary = GatewayBalanceSummary::default();
    for item in parsed.balances {
        let micros = parse_decimal_usdc_micros(&item.balance);
        match item.domain {
            ARC_DOMAIN => summary.arc = micros,
            BASE_DOMAIN => summary.base = micros,
            ETH_DOMAIN => summary.ethereum = micros,
            _ => {}
        }
    }
    Ok(summary)
}

#[derive(Deserialize)]
struct IrisFeeEntry {
    #[serde(rename = "finalityThreshold")]
    finality_threshold: u32,
    #[serde(rename = "minimumFee")]
    minimum_fee: u64,
}

async fn fetch_iris_fast_fee_bps(network: &Network, source_domain: u32, dest_domain: u32) -> Result<u64, Stop> {
    let client = network.rpc_client(&fresh())?;
    let resp = client
        .get(format!("{CIRCLE_IRIS_API}/v2/burn/USDC/fees/{source_domain}/{dest_domain}"))
        .send()
        .await?
        .error_for_status()?;
    let entries: Vec<IrisFeeEntry> = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle IRIS fee JSON: {e}")))?;
    let fast = entries
        .iter()
        .find(|e| e.finality_threshold == 1000)
        .or_else(|| entries.first())
        .map(|e| e.minimum_fee)
        .unwrap_or(0);
    Ok(fast)
}

/// Executes a live 6-decimal ERC-20 USDC transfer on Arc Mainnet (`chainID: 5042`),
/// paying gas natively in Arc USDC.
pub async fn arc_transfer(network: &Network, key: B256, to: Address, amount: Amount) -> Result<Value, Stop> {
    if amount.0 == 0 {
        return Err(Stop::failed("transfer amount must be greater than zero"));
    }
    if to.is_zero() {
        return Err(Stop::failed("recipient address cannot be zero"));
    }
    let pk_signer = signer(key)?.with_chain_id(Some(ARC_CHAIN_ID));
    let from = pk_signer.address();
    let wallet = EthereumWallet::from(pk_signer);
    let url = ARC_RPC_URL
        .parse()
        .map_err(|e| Stop::failed(format!("Arc RPC URL: {e}")))?;
    let provider = ProviderBuilder::new()
        .wallet(wallet)
        .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, url));
    verify_chain(&provider, ARC_CHAIN_ID).await?;

    let usdc = IArcERC20::new(ARC_USDC, &provider);
    let balance = usdc.balanceOf(from).call().await?;
    let value = U256::from(amount.0);
    check_balance_with_arc_gas(balance, value, true, "Arc USDC transfer")?;

    let pending = usdc.transfer(to, value).send().await?;
    let receipt = require_success_receipt(
        pending
            .get_receipt()
            .await
            .map_err(|e| Stop::failed(format!("Arc transfer receipt: {e}")))?,
        "Arc USDC transfer",
    )?;
    Ok(json!({
        "txHash": format!("{:#x}", receipt.transaction_hash),
        "blockNumber": receipt.block_number,
        "from": format!("{from:#x}"),
        "to": format!("{to:#x}"),
        "amount": amount,
    }))
}

/// Ensures ERC-20 `allowance(owner, spender) >= required`, sending an exact `approve` tx if needed.
async fn ensure_allowance<P: Provider>(
    token: Address,
    owner: Address,
    spender: Address,
    required: U256,
    provider: &P,
) -> Result<(), Stop> {
    let erc20 = IArcERC20::new(token, provider);
    let current = erc20.allowance(owner, spender).call().await?;
    if current >= required {
        return Ok(());
    }
    let pending = erc20.approve(spender, required).send().await?;
    let receipt = pending
        .get_receipt()
        .await
        .map_err(|e| Stop::failed(format!("USDC approve receipt: {e}")))?;
    require_success_receipt(receipt, "USDC approve")?;
    Ok(())
}

/// Approves and executes `TokenMessengerV2.depositForBurn(...)` for CCTP V2 cross-chain transfer
/// (e.g. Arc domain `26` → Base domain `6` to fund Venice AI, or Base → Arc).
#[allow(clippy::too_many_arguments)]
pub async fn circle_cctp_burn(
    network: &Network,
    key: B256,
    source_domain: u32,
    destination_domain: u32,
    recipient: Address,
    amount: Amount,
    max_fee: Amount,
    min_finality_threshold: u32,
) -> Result<Value, Stop> {
    if amount.0 == 0 {
        return Err(Stop::failed("burn amount must be greater than zero"));
    }
    if recipient.is_zero() {
        return Err(Stop::failed("recipient address cannot be zero"));
    }
    if max_fee.0 >= amount.0 {
        return Err(Stop::failed("CCTP maxFee must be strictly less than burn amount"));
    }
    if source_domain == destination_domain {
        return Err(Stop::failed("source and destination domains must differ"));
    }
    let (chain_id, token, urls) = domain_config(network, source_domain)?;
    let url = select_verified_rpc_url(network, chain_id, &urls).await?;
    let pk_signer = signer(key)?.with_chain_id(Some(chain_id));
    let owner = pk_signer.address();
    let wallet = EthereumWallet::from(pk_signer);
    let provider = ProviderBuilder::new()
        .wallet(wallet)
        .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, url));
    verify_chain(&provider, chain_id).await?;

    let value = U256::from(amount.0);
    let balance = IArcERC20::new(token, &provider).balanceOf(owner).call().await?;
    check_balance_with_arc_gas(balance, value, source_domain == ARC_DOMAIN, "CCTP burn")?;

    ensure_allowance(token, owner, TOKEN_MESSENGER_V2, value, &provider).await?;

    let messenger = ITokenMessengerV2::new(TOKEN_MESSENGER_V2, &provider);
    let pending = messenger
        .depositForBurn(
            value,
            destination_domain,
            address_to_bytes32(recipient),
            token,
            FixedBytes::ZERO,
            U256::from(max_fee.0),
            min_finality_threshold,
        )
        .send()
        .await?;
    let burn_tx_hash = *pending.tx_hash();
    let confirmed = match pending.get_receipt().await {
        Ok(receipt) => {
            require_success_receipt(receipt, "CCTP V2 depositForBurn")?;
            true
        }
        Err(_) => {
            // Preserve the broadcast burn tx hash on receipt timeout/RPC drop so
            // callers immediately journal it and resume via IRIS v2 attestation.
            false
        }
    };

    Ok(json!({
        "burnTxHash": format!("{burn_tx_hash:#x}"),
        "sourceDomain": source_domain,
        "destinationDomain": destination_domain,
        "recipient": format!("{recipient:#x}"),
        "amount": amount,
        "confirmed": confirmed,
    }))
}

/// Extracts `(destination_domain, nonce)` from a raw CCTP V2 `MessageV2` payload
/// (`version[0..4] == 1`, `destinationDomain[8..12]`, `nonce[12..44]`).
pub fn cctp_v2_message_nonce(message: &[u8]) -> Option<(u32, B256)> {
    if message.len() < 44 {
        return None;
    }
    let version = u32::from_be_bytes([message[0], message[1], message[2], message[3]]);
    if version != 1 {
        return None;
    }
    let dest_domain = u32::from_be_bytes([message[8], message[9], message[10], message[11]]);
    let nonce = B256::from_slice(&message[12..44]);
    Some((dest_domain, nonce))
}

async fn check_cctp_v2_nonce_used(network: &Network, dest_domain: u32, nonce: B256) -> Option<bool> {
    let (chain_id, _, urls) = domain_config(network, dest_domain).ok()?;
    let url = select_verified_rpc_url(network, chain_id, &urls).await.ok()?;
    let provider: RootProvider = ProviderBuilder::default().connect_client(
        ClientBuilder::default().http_with_client(network.rpc_client(&fresh()).ok()?, url),
    );
    let used = IMessageTransmitterV2::new(MESSAGE_TRANSMITTER_V2, &provider)
        .usedNonces(nonce)
        .call()
        .await
        .ok()?;
    Some(!used.is_zero())
}

#[derive(Deserialize)]
struct IrisMessagesResponse {
    messages: Vec<IrisMessageEntry>,
}

#[derive(Deserialize)]
struct IrisMessageEntry {
    status: String,
    message: Option<String>,
    attestation: Option<String>,
}

/// Polls Circle IRIS v2 (`GET /v2/messages/{source_domain}?transactionHash=...`) for a CCTP V2 attestation.
pub async fn circle_cctp_attestation(
    network: &Network,
    source_domain: u32,
    tx_hash: B256,
) -> Result<Value, Stop> {
    let client = network.rpc_client(&fresh())?;
    let resp = client
        .get(format!(
            "{CIRCLE_IRIS_API}/v2/messages/{source_domain}?transactionHash={tx_hash:#x}"
        ))
        .send()
        .await?;
    if resp.status().as_u16() == 404 {
        return Ok(json!({
            "status": "pending",
            "message": Value::Null,
            "attestation": Value::Null,
            "alreadyMinted": false,
        }));
    }
    let resp = resp.error_for_status()?;
    let parsed: IrisMessagesResponse = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle IRIS attestation JSON: {e}")))?;
    if let Some(first) = parsed.messages.into_iter().next() {
        let mut already_minted = false;
        if first.status == "complete" {
            if let Some(msg_hex) = first.message.as_deref() {
                if let Ok(msg_bytes) = msg_hex.parse::<Bytes>() {
                    if let Some((dest_domain, nonce)) = cctp_v2_message_nonce(&msg_bytes) {
                        if let Some(true) = check_cctp_v2_nonce_used(network, dest_domain, nonce).await {
                            already_minted = true;
                        }
                    }
                }
            }
        }
        Ok(json!({
            "status": first.status,
            "message": first.message,
            "attestation": first.attestation,
            "alreadyMinted": already_minted,
        }))
    } else {
        Ok(json!({
            "status": "pending",
            "message": Value::Null,
            "attestation": Value::Null,
            "alreadyMinted": false,
        }))
    }
}

/// Submits `MessageTransmitterV2.receiveMessage(message, attestation)` on the destination chain.
pub async fn circle_cctp_mint(
    network: &Network,
    key: B256,
    destination_domain: u32,
    message: Bytes,
    attestation: Bytes,
) -> Result<Value, Stop> {
    if message.is_empty() || attestation.is_empty() {
        return Err(Stop::failed("CCTP message and attestation cannot be empty"));
    }
    let (chain_id, _, urls) = domain_config(network, destination_domain)?;
    let url = select_verified_rpc_url(network, chain_id, &urls).await?;
    let pk_signer = signer(key)?.with_chain_id(Some(chain_id));
    let from = pk_signer.address();
    let wallet = EthereumWallet::from(pk_signer);
    let provider = ProviderBuilder::new()
        .wallet(wallet)
        .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, url));
    verify_chain(&provider, chain_id).await?;

    let transmitter = IMessageTransmitterV2::new(MESSAGE_TRANSMITTER_V2, &provider);
    if let Some((msg_dest, nonce)) = cctp_v2_message_nonce(&message) {
        if msg_dest == destination_domain {
            if let Ok(used) = transmitter.usedNonces(nonce).call().await {
                if !used.is_zero() {
                    return Ok(json!({
                        "mintTxHash": "",
                        "alreadyMinted": true,
                        "destinationDomain": destination_domain,
                    }));
                }
            }
        }
    }
    if destination_domain != ARC_DOMAIN {
        let native_balance = provider.get_balance(from).await?;
        if native_balance.is_zero() {
            return Err(Stop::new(
                Code::NoFunds,
                format!(
                    "Signer {from:#x} has 0 native ETH on chain {chain_id} for CCTP mint gas. Fund Base ETH or choose a funded Base wallet."
                ),
            ));
        }
    }
    let pending = transmitter.receiveMessage(message, attestation).send().await?;
    let receipt = require_success_receipt(
        pending
            .get_receipt()
            .await
            .map_err(|e| Stop::failed(format!("CCTP receiveMessage receipt: {e}")))?,
        "CCTP V2 receiveMessage",
    )?;
    Ok(json!({
        "mintTxHash": format!("{:#x}", receipt.transaction_hash),
        "alreadyMinted": false,
        "destinationDomain": destination_domain,
    }))
}

/// Deposits USDC into Circle's non-custodial `GatewayWallet` (`0x77777777...0eE`) on Arc or Base
/// to fund the unified cross-chain Gateway balance (~0.5s finality on Arc).
pub async fn circle_gateway_deposit(
    network: &Network,
    key: B256,
    source_domain: u32,
    amount: Amount,
) -> Result<Value, Stop> {
    if amount.0 == 0 {
        return Err(Stop::failed("deposit amount must be greater than zero"));
    }
    let (chain_id, token, urls) = domain_config(network, source_domain)?;
    let url = select_verified_rpc_url(network, chain_id, &urls).await?;
    let pk_signer = signer(key)?.with_chain_id(Some(chain_id));
    let owner = pk_signer.address();
    let wallet = EthereumWallet::from(pk_signer);
    let provider = ProviderBuilder::new()
        .wallet(wallet)
        .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, url));
    verify_chain(&provider, chain_id).await?;

    let value = U256::from(amount.0);
    let balance = IArcERC20::new(token, &provider).balanceOf(owner).call().await?;
    check_balance_with_arc_gas(balance, value, source_domain == ARC_DOMAIN, "Gateway deposit")?;

    ensure_allowance(token, owner, GATEWAY_WALLET, value, &provider).await?;

    let gw = IGatewayWallet::new(GATEWAY_WALLET, &provider);
    let pending = gw.deposit(token, value).send().await?;
    let receipt = require_success_receipt(
        pending
            .get_receipt()
            .await
            .map_err(|e| Stop::failed(format!("GatewayWallet deposit receipt: {e}")))?,
        "GatewayWallet deposit",
    )?;

    Ok(json!({
        "depositTxHash": format!("{:#x}", receipt.transaction_hash),
        "sourceDomain": source_domain,
        "amount": amount,
    }))
}

#[derive(Deserialize)]
struct GatewayInfoResponse {
    domains: Vec<GatewayInfoDomain>,
}

#[derive(Deserialize)]
struct GatewayInfoDomain {
    domain: u32,
    #[serde(rename = "burnIntentExpirationHeight")]
    burn_intent_expiration_height: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GatewayTransferSpecJSON {
    version: u32,
    source_domain: u32,
    destination_domain: u32,
    source_contract: String,
    destination_contract: String,
    source_token: String,
    destination_token: String,
    source_depositor: String,
    destination_recipient: String,
    source_signer: String,
    destination_caller: String,
    value: String,
    salt: String,
    hook_data: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GatewayBurnIntentJSON {
    max_block_height: String,
    max_fee: String,
    spec: GatewayTransferSpecJSON,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GatewayTransferItemJSON {
    burn_intent: GatewayBurnIntentJSON,
    signature: String,
}

#[derive(Deserialize)]
struct GatewayFeesJSON {
    total: Option<String>,
}

#[derive(Deserialize)]
struct GatewayTransferAPIResponse {
    #[serde(rename = "transferId")]
    transfer_id: Option<String>,
    /// Omitted by Circle when `enableForwarder=true` (Circle submits the mint automatically).
    #[serde(default)]
    attestation: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    fees: Option<GatewayFeesJSON>,
}

async fn fetch_gateway_max_block_height(client: &reqwest::Client, source_domain: u32) -> Result<U256, Stop> {
    let info: GatewayInfoResponse = client
        .get(format!("{CIRCLE_GATEWAY_API}/v1/info"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle Gateway info JSON: {e}")))?;

    let exp_height_str = info
        .domains
        .into_iter()
        .find(|d| d.domain == source_domain)
        .map(|d| d.burn_intent_expiration_height)
        .ok_or_else(|| Stop::failed(format!("Circle Gateway domain {source_domain} not listed")))?;
    let min_exp_height = U256::from_str_radix(&exp_height_str, 10)
        .map_err(|e| Stop::failed(format!("invalid expiration height: {e}")))?;
    // Circle requires `maxBlockHeight >= burnIntentExpirationHeight`. Add ~24h
    // of source-chain blocks so fast chains like Arc (~0.5s/block) never reject
    // a freshly signed intent while in transit.
    Ok(min_exp_height.saturating_add(U256::from(gateway_expiration_buffer_blocks(source_domain))))
}

impl GatewayBurnIntentJSON {
    fn from_intent(intent: &BurnIntent) -> Self {
        Self {
            max_block_height: intent.maxBlockHeight.to_string(),
            max_fee: intent.maxFee.to_string(),
            spec: GatewayTransferSpecJSON {
                version: intent.spec.version,
                source_domain: intent.spec.sourceDomain,
                destination_domain: intent.spec.destinationDomain,
                source_contract: format!("{:#x}", intent.spec.sourceContract),
                destination_contract: format!("{:#x}", intent.spec.destinationContract),
                source_token: format!("{:#x}", intent.spec.sourceToken),
                destination_token: format!("{:#x}", intent.spec.destinationToken),
                source_depositor: format!("{:#x}", intent.spec.sourceDepositor),
                destination_recipient: format!("{:#x}", intent.spec.destinationRecipient),
                source_signer: format!("{:#x}", intent.spec.sourceSigner),
                destination_caller: format!("{:#x}", intent.spec.destinationCaller),
                value: intent.spec.value.to_string(),
                salt: format!("{:#x}", intent.spec.salt),
                hook_data: "0x".into(),
            },
        }
    }
}

/// Builds and signs a Circle Gateway EIP-712 `BurnIntent`, submits it to
/// `POST https://gateway-api.circle.com/v1/transfer`, and optionally executes
/// `GatewayMinter.gatewayMint(attestation, signature)` on the destination chain.
#[allow(clippy::too_many_arguments)]
pub async fn circle_gateway_transfer(
    network: &Network,
    key: B256,
    source_domain: u32,
    destination_domain: u32,
    recipient: Address,
    amount: Amount,
    max_fee: Amount,
    enable_forwarder: bool,
    execute_mint: bool,
) -> Result<Value, Stop> {
    if amount.0 == 0 {
        return Err(Stop::failed("transfer amount must be greater than zero"));
    }
    if recipient.is_zero() {
        return Err(Stop::failed("recipient address cannot be zero"));
    }
    if max_fee.0 > GATEWAY_MAX_FEE_CEILING_MICROS {
        return Err(Stop::failed("Gateway maxFee exceeds safety ceiling ($50 USDC)"));
    }
    if source_domain == destination_domain {
        return Err(Stop::failed("source and destination domains must differ"));
    }
    let (_, source_token, _) = domain_config(network, source_domain)?;
    let (dest_chain_id, dest_token, dest_urls) = domain_config(network, destination_domain)?;
    let pk_signer = signer(key)?;
    let depositor = pk_signer.address();

    let client = network.client(&fresh())?;
    let max_block_height = fetch_gateway_max_block_height(&client, source_domain).await?;

    let salt = B256::random();
    let intent = build_burn_intent(
        source_domain,
        destination_domain,
        source_token,
        dest_token,
        depositor,
        recipient,
        U256::from(amount.0),
        max_block_height,
        U256::from(max_fee.0),
        salt,
    );
    let sig_hex = sign_burn_intent(&pk_signer, &intent)?;

    let payload = vec![GatewayTransferItemJSON {
        burn_intent: GatewayBurnIntentJSON::from_intent(&intent),
        signature: sig_hex,
    }];

    let endpoint = if enable_forwarder {
        format!("{CIRCLE_GATEWAY_API}/v1/transfer?enableForwarder=true")
    } else {
        format!("{CIRCLE_GATEWAY_API}/v1/transfer")
    };
    let resp = client
        .post(endpoint)
        .json(&payload)
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if text.to_ascii_lowercase().contains("insufficient balance") {
            return Err(Stop::new(
                Code::NoFunds,
                format!("Circle Gateway balance too low: {text}"),
            ));
        }
        return Err(Stop::failed(format!("Circle Gateway transfer HTTP {status}: {text}")));
    }
    let attested: GatewayTransferAPIResponse = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle Gateway transfer response JSON: {e}")))?;

    let mut mint_tx_hash: Option<String> = None;
    if execute_mint && !enable_forwarder {
        let attestation_hex = attested
            .attestation
            .as_deref()
            .ok_or_else(|| Stop::failed("Circle Gateway response omitted attestation for manual mint"))?;
        let operator_sig_hex = attested
            .signature
            .as_deref()
            .ok_or_else(|| Stop::failed("Circle Gateway response omitted operator signature for manual mint"))?;
        let attestation_bytes: Bytes = attestation_hex
            .parse()
            .map_err(|e| Stop::failed(format!("invalid attestation hex: {e}")))?;
        let operator_sig_bytes: Bytes = operator_sig_hex
            .parse()
            .map_err(|e| Stop::failed(format!("invalid operator signature hex: {e}")))?;
        let url = select_verified_rpc_url(network, dest_chain_id, &dest_urls).await?;
        let wallet = EthereumWallet::from(pk_signer.with_chain_id(Some(dest_chain_id)));
        let provider = ProviderBuilder::new()
            .wallet(wallet)
            .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, url));
        verify_chain(&provider, dest_chain_id).await?;
        let minter = IGatewayMinter::new(GATEWAY_MINTER, &provider);
        let pending = minter
            .gatewayMint(attestation_bytes, operator_sig_bytes)
            .send()
            .await?;
        let receipt = require_success_receipt(
            pending
                .get_receipt()
                .await
                .map_err(|e| Stop::failed(format!("GatewayMinter gatewayMint receipt: {e}")))?,
            "GatewayMinter gatewayMint",
        )?;
        mint_tx_hash = Some(format!("{:#x}", receipt.transaction_hash));
    }

    Ok(json!({
        "transferId": attested.transfer_id,
        "attestation": attested.attestation,
        "operatorSignature": attested.signature,
        "totalFeeUSDC": attested.fees.and_then(|f| f.total),
        "mintTxHash": mint_tx_hash,
        "sourceDomain": source_domain,
        "destinationDomain": destination_domain,
        "amount": amount,
    }))
}

#[derive(Deserialize)]
struct GatewayEstimatePerIntentJSON {
    #[serde(rename = "baseFee", default)]
    base_fee: Option<String>,
}

#[derive(Deserialize)]
struct GatewayEstimateFeesJSON {
    #[serde(default)]
    total: Option<String>,
    #[serde(rename = "forwardingFee", default)]
    forwarding_fee: Option<String>,
    #[serde(rename = "perIntent", default)]
    per_intent: Vec<GatewayEstimatePerIntentJSON>,
}

#[derive(Deserialize)]
struct GatewayEstimateBodyItemJSON {
    #[serde(rename = "burnIntent")]
    burn_intent: Option<GatewayEstimateBurnIntentOutJSON>,
}

#[derive(Deserialize)]
struct GatewayEstimateBurnIntentOutJSON {
    #[serde(rename = "maxBlockHeight")]
    max_block_height: Option<String>,
}

#[derive(Deserialize)]
struct GatewayEstimateWrapperJSON {
    #[serde(default)]
    body: Vec<GatewayEstimateBodyItemJSON>,
    #[serde(default)]
    fees: Option<GatewayEstimateFeesJSON>,
}

/// Parses either Circle's forwarder estimate wrapper `{body, fees}` or plain array `[...]`.
fn parse_gateway_estimate_value(raw: Value, fallback_max_height: String) -> Result<Value, Stop> {
    if raw.is_array() {
        let items: Vec<GatewayEstimateBodyItemJSON> = serde_json::from_value(raw)
            .map_err(|e| Stop::failed(format!("Circle Gateway estimate array JSON: {e}")))?;
        let max_height = items
            .first()
            .and_then(|i| i.burn_intent.as_ref())
            .and_then(|b| b.max_block_height.clone())
            .unwrap_or(fallback_max_height);
        return Ok(json!({
            "baseFeeUSDC": "0",
            "forwardingFeeUSDC": Value::Null,
            "totalFeeUSDC": "0",
            "totalFeeMicros": Amount(0),
            "maxBlockHeight": max_height,
        }));
    }
    let wrapped: GatewayEstimateWrapperJSON = serde_json::from_value(raw)
        .map_err(|e| Stop::failed(format!("Circle Gateway estimate JSON: {e}")))?;
    let max_height = wrapped
        .body
        .first()
        .and_then(|i| i.burn_intent.as_ref())
        .and_then(|b| b.max_block_height.clone())
        .unwrap_or(fallback_max_height);
    let fees = wrapped.fees;
    let total_str = fees
        .as_ref()
        .and_then(|f| f.total.clone())
        .unwrap_or_else(|| "0".into());
    let base_str = fees
        .as_ref()
        .and_then(|f| f.per_intent.first())
        .and_then(|p| p.base_fee.clone())
        .unwrap_or_else(|| "0".into());
    let fwd_str = fees.as_ref().and_then(|f| f.forwarding_fee.clone());
    let total_micros = parse_decimal_usdc_micros_checked(&total_str, true)?;
    Ok(json!({
        "baseFeeUSDC": base_str,
        "forwardingFeeUSDC": fwd_str,
        "totalFeeUSDC": total_str,
        "totalFeeMicros": Amount(total_micros),
        "maxBlockHeight": max_height,
    }))
}

/// Quotes live Circle Gateway base + forwarding fees via `POST /v1/estimate` without signing.
#[allow(clippy::too_many_arguments)]
pub async fn circle_gateway_estimate(
    network: &Network,
    source_domain: u32,
    destination_domain: u32,
    depositor: Address,
    recipient: Address,
    amount: Amount,
    max_fee: Amount,
    enable_forwarder: bool,
) -> Result<Value, Stop> {
    if amount.0 == 0 {
        return Err(Stop::failed("estimate amount must be greater than zero"));
    }
    if depositor.is_zero() || recipient.is_zero() {
        return Err(Stop::failed("depositor and recipient addresses cannot be zero"));
    }
    if source_domain == destination_domain {
        return Err(Stop::failed("source and destination domains must differ"));
    }
    let (_, source_token, _) = domain_config(network, source_domain)?;
    let (_, dest_token, _) = domain_config(network, destination_domain)?;
    let client = network.rpc_client(&fresh())?;

    let max_block_height = fetch_gateway_max_block_height(&client, source_domain).await?;
    let intent = build_burn_intent(
        source_domain,
        destination_domain,
        source_token,
        dest_token,
        depositor,
        recipient,
        U256::from(amount.0),
        max_block_height,
        U256::from(max_fee.0),
        B256::random(),
    );
    let payload = vec![GatewayBurnIntentJSON::from_intent(&intent)];

    let endpoint = if enable_forwarder {
        format!("{CIRCLE_GATEWAY_API}/v1/estimate?enableForwarder=true")
    } else {
        format!("{CIRCLE_GATEWAY_API}/v1/estimate")
    };
    let resp = client
        .post(endpoint)
        .json(&payload)
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(Stop::failed(format!("Circle Gateway estimate HTTP {status}: {text}")));
    }
    let raw: Value = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle Gateway estimate response JSON: {e}")))?;
    parse_gateway_estimate_value(raw, intent.maxBlockHeight.to_string())
}

/// Queries live forwarding/mint status for a Circle Gateway `transferId` via `GET /v1/transfer/{id}`.
pub async fn circle_gateway_status(network: &Network, transfer_id: &str) -> Result<Value, Stop> {
    let trimmed = transfer_id.trim();
    if !is_valid_transfer_id(trimmed) {
        return Err(Stop::failed("invalid Circle Gateway transferId"));
    }
    let client = network.rpc_client(&fresh())?;
    let resp = client
        .get(format!("{CIRCLE_GATEWAY_API}/v1/transfer/{trimmed}"))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(Stop::failed(format!("Circle Gateway status HTTP {status}: {text}")));
    }
    let raw: Value = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Circle Gateway status JSON: {e}")))?;
    let state = raw
        .get("status")
        .and_then(|v| v.as_str())
        .or_else(|| raw.pointer("/forwarding/status").and_then(|v| v.as_str()))
        .unwrap_or("unknown")
        .to_string();
    let mint_tx = raw
        .get("mintTxHash")
        .and_then(|v| v.as_str())
        .or_else(|| raw.pointer("/forwarding/txHash").and_then(|v| v.as_str()))
        .or_else(|| raw.pointer("/forwarding/transactionHash").and_then(|v| v.as_str()))
        .map(String::from);
    let attestation = raw.get("attestation").and_then(|v| v.as_str()).map(String::from);
    Ok(json!({
        "transferId": trimmed,
        "status": state,
        "mintTxHash": mint_tx,
        "hasAttestation": attestation.is_some(),
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn build_burn_intent(
    source_domain: u32,
    destination_domain: u32,
    source_token: Address,
    destination_token: Address,
    depositor: Address,
    recipient: Address,
    value: U256,
    max_block_height: U256,
    max_fee: U256,
    salt: B256,
) -> BurnIntent {
    BurnIntent {
        maxBlockHeight: max_block_height,
        maxFee: max_fee,
        spec: TransferSpec {
            version: 1,
            sourceDomain: source_domain,
            destinationDomain: destination_domain,
            sourceContract: address_to_bytes32(GATEWAY_WALLET),
            destinationContract: address_to_bytes32(GATEWAY_MINTER),
            sourceToken: address_to_bytes32(source_token),
            destinationToken: address_to_bytes32(destination_token),
            sourceDepositor: address_to_bytes32(depositor),
            destinationRecipient: address_to_bytes32(recipient),
            sourceSigner: address_to_bytes32(depositor),
            destinationCaller: FixedBytes::ZERO,
            value,
            salt,
            hookData: Bytes::new(),
        },
    }
}

pub fn sign_burn_intent(pk_signer: &PrivateKeySigner, intent: &BurnIntent) -> Result<String, Stop> {
    let hash = intent.eip712_signing_hash(&gateway_eip712_domain());
    let sig = pk_signer
        .sign_hash_sync(&hash)
        .map_err(|e| Stop::failed(format!("EIP-712 BurnIntent sign: {e}")))?;
    Ok(format!("0x{}", hex(&sig.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_padding_is_canonical_32_bytes() {
        let padded = address_to_bytes32(ARC_USDC);
        assert_eq!(&padded.as_slice()[..12], &[0u8; 12]);
        assert_eq!(&padded.as_slice()[12..], ARC_USDC.as_slice());
    }

    #[test]
    fn decimal_usdc_parser_is_exact() {
        assert_eq!(parse_decimal_usdc_micros("0"), 0);
        assert_eq!(parse_decimal_usdc_micros("5"), 5_000_000);
        assert_eq!(parse_decimal_usdc_micros("12.34"), 12_340_000);
        assert_eq!(parse_decimal_usdc_micros("0.000001"), 1);
        assert_eq!(parse_decimal_usdc_micros("1.123456789"), 1_123_456);
    }

    #[test]
    fn burn_intent_eip712_signs_and_recovers_signer() {
        let key = B256::from([0x11u8; 32]);
        let pk = PrivateKeySigner::from_bytes(&key).unwrap();
        let recipient = address!("000000000000000000000000000000000000bEEF");
        let intent = build_burn_intent(
            ARC_DOMAIN,
            BASE_DOMAIN,
            ARC_USDC,
            BASE_USDC,
            pk.address(),
            recipient,
            U256::from(2_500_000u64),
            U256::from(35_000_000u64),
            U256::from(100_000u64),
            B256::from([0x22u8; 32]),
        );
        let sig_hex = sign_burn_intent(&pk, &intent).unwrap();
        assert_eq!(sig_hex.len(), 132); // 0x + 65 bytes hex
        let hash = intent.eip712_signing_hash(&gateway_eip712_domain());
        let parsed_sig: alloy::primitives::Signature = sig_hex.parse().unwrap();
        let recovered = parsed_sig.recover_address_from_prehash(&hash).unwrap();
        assert_eq!(recovered, pk.address());
    }

    #[test]
    fn gateway_domain_separator_matches_live_onchain_contract() {
        // Verified live via `cast call 0x77777777Dcc4d5A8B6E418Fd04D8997ef11000eE "domainSeparator()(bytes32)"` on Arc 5042.
        let sep = gateway_eip712_domain().separator();
        assert_eq!(
            format!("{sep:#x}"),
            "0x23a37920eca61226c76d13c4462857a362147e4b18da665dba894fa297ae4f34"
        );
    }

    #[test]
    fn forwarder_gateway_response_deserializes_without_top_level_attestation() {
        let raw = r#"{"transferId":"3c90c3cc-0d44-4b50-8888-8dd25736052a","fees":{"total":"0.056028","token":"USDC"}}"#;
        let parsed: GatewayTransferAPIResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.transfer_id.as_deref(), Some("3c90c3cc-0d44-4b50-8888-8dd25736052a"));
        assert!(parsed.attestation.is_none());
        assert!(parsed.signature.is_none());
        assert_eq!(parsed.fees.and_then(|f| f.total).as_deref(), Some("0.056028"));
    }

    #[test]
    fn gateway_expiration_buffer_provides_headroom_for_fast_chains() {
        assert!(gateway_expiration_buffer_blocks(ARC_DOMAIN) >= 100_000);
        assert!(gateway_expiration_buffer_blocks(BASE_DOMAIN) >= 10_000);
        assert!(gateway_expiration_buffer_blocks(ETH_DOMAIN) >= 1_000);
    }

    #[test]
    fn transfer_id_and_estimate_parser_validate_strictly() {
        assert!(is_valid_transfer_id("3c90c3cc-0d44-4b50-8888-8dd25736052a"));
        assert!(!is_valid_transfer_id(""));
        assert!(!is_valid_transfer_id("../info"));
        assert!(!is_valid_transfer_id("abc?foo=1"));

        let raw = json!({
            "body": [{"burnIntent": {"maxBlockHeight": "34981655"}}],
            "fees": {
                "token": "USDC",
                "total": "0.056028",
                "perIntent": [{"domain": 26, "baseFee": "0.0035"}],
                "forwardingFee": "0.052528"
            }
        });
        let parsed = parse_gateway_estimate_value(raw, "0".into()).unwrap();
        assert_eq!(parsed["baseFeeUSDC"], "0.0035");
        assert_eq!(parsed["forwardingFeeUSDC"], "0.052528");
        assert_eq!(parsed["totalFeeUSDC"], "0.056028");
        assert_eq!(parsed["totalFeeMicros"], "56028");
        assert_eq!(parsed["maxBlockHeight"], "34981655");

        // Arc gas reserve guard prevents draining 100% of Arc USDC leaving <$0.01 for gas.
        assert!(check_balance_with_arc_gas(U256::from(1_000_000u64), U256::from(1_000_000u64), true, "transfer").is_err());
        assert!(check_balance_with_arc_gas(U256::from(1_009_999u64), U256::from(1_000_000u64), true, "transfer").is_err());
        assert!(check_balance_with_arc_gas(U256::from(1_010_000u64), U256::from(1_000_000u64), true, "transfer").is_ok());
        assert!(check_balance_with_arc_gas(U256::from(1_000_000u64), U256::from(1_000_000u64), false, "burn").is_ok());
    }

    #[test]
    fn property_decimal_usdc_parser_and_transfer_id_invariants() {
        // Seeded deterministic PRNG (splitmix64) exercising 2,000 randomized decimal & ID cases.
        let mut state: u64 = 0x5EED_C10A_4004_2026;
        let mut next_u64 = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };

        for _ in 0..2_000 {
            let whole = u128::from(next_u64() % 1_000_000_000);
            let frac = u128::from(next_u64() % 1_000_000);
            let formatted = format!("{whole}.{frac:06}");
            let expected = whole * 1_000_000 + frac;
            assert_eq!(parse_decimal_usdc_micros_checked(&formatted, false).unwrap(), expected);
            assert_eq!(parse_decimal_usdc_micros_checked(&formatted, true).unwrap(), expected);

            // Non-zero tail past 6 decimals must round UP when round_up=true (fees never underestimate).
            let tail = (next_u64() % 9) + 1;
            let extended = format!("{whole}.{frac:06}{tail}");
            assert_eq!(parse_decimal_usdc_micros_checked(&extended, false).unwrap(), expected);
            assert_eq!(parse_decimal_usdc_micros_checked(&extended, true).unwrap(), expected + 1);
        }

        // Malformed inputs MUST fail strictly in checked mode.
        for bad in ["", " ", "-1.0", "+1.0", "1e-6", "12.34 USD", "1.2.3", ".", "NaN", "999999999999999999999999999999999999999"] {
            assert!(parse_decimal_usdc_micros_checked(bad, true).is_err(), "accepted malformed '{bad}'");
        }

        // Path-traversal / query / header-injection strings MUST fail transferId validation.
        for bad_id in ["", "../info", "a/b", "a?b=1", "a#frag", "a%2fb", "id\r\nX-Foo: bar", &"a".repeat(129)] {
            assert!(!is_valid_transfer_id(bad_id), "accepted bad transferId '{bad_id}'");
        }
    }

    #[test]
    fn property_eip712_burn_intent_signs_and_recovers_100_random_keys() {
        let mut state: u64 = 0xA1C0_5042_CAFE_BABE;
        let mut next_u64 = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let domain = gateway_eip712_domain();
        for _ in 0..100 {
            let mut key_bytes = [0u8; 32];
            for chunk in key_bytes.chunks_exact_mut(8) {
                chunk.copy_from_slice(&next_u64().to_le_bytes());
            }
            key_bytes[0] |= 1; // guaranteed non-zero scalar
            let pk = PrivateKeySigner::from_bytes(&B256::from(key_bytes)).unwrap();
            let mut recip_bytes = [0u8; 20];
            for chunk in recip_bytes.chunks_exact_mut(4) {
                chunk.copy_from_slice(&(next_u64() as u32).to_le_bytes());
            }
            recip_bytes[19] |= 1;
            let recipient = Address::from(recip_bytes);
            let amount = U256::from((next_u64() % 100_000_000) + 1);
            let max_fee = U256::from((next_u64() % 500_000) + 1);
            let intent = build_burn_intent(
                ARC_DOMAIN,
                BASE_DOMAIN,
                ARC_USDC,
                BASE_USDC,
                pk.address(),
                recipient,
                amount,
                U256::from(35_000_000u64 + (next_u64() % 1_000_000)),
                max_fee,
                B256::from(key_bytes),
            );
            let sig_hex = sign_burn_intent(&pk, &intent).unwrap();
            let parsed_sig: alloy::primitives::Signature = sig_hex.parse().unwrap();
            let recovered = parsed_sig
                .recover_address_from_prehash(&intent.eip712_signing_hash(&domain))
                .unwrap();
            assert_eq!(recovered, pk.address());
        }
    }

    #[test]
    fn cctp_v2_message_nonce_extracts_destination_domain_and_nonce() {
        let mut msg = vec![0u8; 64];
        msg[0..4].copy_from_slice(&1u32.to_be_bytes()); // V2 version
        msg[4..8].copy_from_slice(&ARC_DOMAIN.to_be_bytes());
        msg[8..12].copy_from_slice(&BASE_DOMAIN.to_be_bytes());
        let expected_nonce = B256::repeat_byte(0xab);
        msg[12..44].copy_from_slice(expected_nonce.as_slice());

        assert_eq!(cctp_v2_message_nonce(&msg), Some((BASE_DOMAIN, expected_nonce)));

        // Wrong version (V1 = 0) and truncated messages return None.
        let mut v1 = msg.clone();
        v1[0..4].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(cctp_v2_message_nonce(&v1), None);
        assert_eq!(cctp_v2_message_nonce(&msg[..43]), None);
    }
}
