//! Live Arc Mainnet (chain ID 5042, Circle domain 26) and Circle CCTP V2 / Gateway execution.
#![allow(clippy::too_many_arguments)]

use alloy::network::EthereumWallet;
use alloy::primitives::{address, Address, Bytes, FixedBytes, B256, U256};
use alloy::providers::{Provider, ProviderBuilder, RootProvider};
use alloy::rpc::client::ClientBuilder;
use alloy::rpc::types::TransactionReceipt;
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::Signer;
use alloy::sol_types::{Eip712Domain, SolStruct};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    base_rpc_urls, fresh, read_http_provider, sign_hash_hex, signer, with_base_rpc, Amount, Code,
    Network, Stop, BASE_CHAIN, BASE_USDC, IERC20,
};

pub const ARC_CHAIN_ID: u64 = 5042;
pub const ETH_DOMAIN: u32 = 0;
pub const BASE_DOMAIN: u32 = 6;
pub const ARC_DOMAIN: u32 = 26;

pub const ETH_CHAIN_ID: u64 = 1;
pub const ARC_RPC_URL: &str = "https://rpc.mainnet.arc.io";
pub const ETH_RPC_URL: &str = "https://ethereum-rpc.publicnode.com";
pub const CIRCLE_GATEWAY_API: &str = "https://gateway-api.circle.com";
pub const CIRCLE_IRIS_API: &str = "https://iris-api.circle.com";
pub const ARC_MIN_GAS_RESERVE_MICROS: u128 = 10_000;
pub const GATEWAY_MAX_FEE_CEILING_MICROS: u128 = 50_000_000;

pub const ARC_USDC: Address = address!("3600000000000000000000000000000000000000");
pub const ETH_USDC: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
pub const TOKEN_MESSENGER_V2: Address = address!("28b5a0e9C621a5BadaA536219b3a228C8168cf5d");
pub const MESSAGE_TRANSMITTER_V2: Address = address!("81D40F21F12A8F0E3252Bccb954D722d4c464B64");
pub const GATEWAY_WALLET: Address = address!("77777777Dcc4d5A8B6E418Fd04D8997ef11000eE");
pub const GATEWAY_MINTER: Address = address!("2222222d7164433c4C09B0b0D809a9b52C04C205");

alloy::sol! {
    #[sol(rpc)]
    interface ITokenMessengerV2 {
        function depositForBurn(
            uint256 amount, uint32 destinationDomain, bytes32 mintRecipient,
            address burnToken, bytes32 destinationCaller, uint256 maxFee, uint32 minFinalityThreshold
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
    #[derive(Debug, PartialEq, Eq)]
    struct TransferSpec {
        uint32 version; uint32 sourceDomain; uint32 destinationDomain;
        bytes32 sourceContract; bytes32 destinationContract;
        bytes32 sourceToken; bytes32 destinationToken;
        bytes32 sourceDepositor; bytes32 destinationRecipient;
        bytes32 sourceSigner; bytes32 destinationCaller;
        uint256 value; bytes32 salt; bytes hookData;
    }
    #[derive(Debug, PartialEq, Eq)]
    struct BurnIntent { uint256 maxBlockHeight; uint256 maxFee; TransferSpec spec; }
}

fn check_balance_with_arc_gas(balance: U256, value: U256, is_arc: bool, action: &str) -> Result<(), Stop> {
    if balance < value {
        return Err(Stop::new(Code::NoFunds, format!("insufficient USDC balance for {action}")));
    }
    if is_arc && balance - value < U256::from(ARC_MIN_GAS_RESERVE_MICROS) {
        return Err(Stop::new(Code::NoFunds, format!("leave at least $0.01 Arc USDC for native gas before {action}")));
    }
    Ok(())
}

pub fn is_valid_transfer_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn gateway_expiration_buffer_blocks(domain: u32) -> u64 {
    match domain { ARC_DOMAIN => 172_800, BASE_DOMAIN => 43_200, ETH_DOMAIN => 7_200, _ => 10_000 }
}

pub fn gateway_eip712_domain() -> Eip712Domain {
    Eip712Domain::new(Some("GatewayWallet".into()), Some("1".into()), None, None, None)
}

pub fn address_to_bytes32(addr: Address) -> FixedBytes<32> {
    let mut out = [0u8; 32];
    out[12..].copy_from_slice(addr.as_slice());
    FixedBytes::from(out)
}

pub fn domain_config(network: &Network, domain: u32) -> Result<(u64, Address, Vec<&str>), Stop> {
    match domain {
        ARC_DOMAIN => Ok((ARC_CHAIN_ID, ARC_USDC, vec![ARC_RPC_URL])),
        BASE_DOMAIN => Ok((BASE_CHAIN, BASE_USDC, base_rpc_urls(network))),
        ETH_DOMAIN => Ok((ETH_CHAIN_ID, ETH_USDC, vec![ETH_RPC_URL])),
        other => Err(Stop::failed(format!("unsupported Circle domain {other}"))),
    }
}

async fn verify_chain<P: Provider>(provider: &P, expected: u64) -> Result<(), Stop> {
    let actual = provider.get_chain_id().await?;
    if actual != expected {
        return Err(Stop::failed(format!("RPC chain ID mismatch: expected {expected}, got {actual}")));
    }
    Ok(())
}

async fn select_verified_rpc_url(network: &Network, expected_chain_id: u64, urls: &[&str]) -> Result<reqwest::Url, Stop> {
    let mut last_err = None;
    for raw_url in urls {
        match read_http_provider(network, raw_url, &format!("RPC URL {raw_url}")) {
            Ok(p) => match verify_chain(&p, expected_chain_id).await {
                Ok(()) => return raw_url.parse().map_err(|e| Stop::failed(format!("RPC URL {raw_url}: {e}"))),
                Err(e) => last_err = Some(e),
            },
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Stop::failed(format!("no healthy RPC for chain {expected_chain_id}"))))
}

pub(crate) fn require_success_receipt(receipt: TransactionReceipt, label: &str) -> Result<TransactionReceipt, Stop> {
    if !receipt.status() {
        return Err(Stop::failed(format!("{label} reverted on-chain (tx {:#x})", receipt.transaction_hash)));
    }
    Ok(receipt)
}

pub(crate) async fn connect_domain_signer(network: &Network, key: &crate::SecretKey, domain: u32) -> Result<(u64, Address, Address, impl Provider), Stop> {
    let (chain_id, token, urls) = domain_config(network, domain)?;
    let url = select_verified_rpc_url(network, chain_id, &urls).await?;
    let pk = signer(key)?.with_chain_id(Some(chain_id));
    let owner = pk.address();
    let provider = ProviderBuilder::new().wallet(EthereumWallet::from(pk))
        .connect_client(ClientBuilder::default().http_with_client(network.client(&fresh())?, url));
    verify_chain(&provider, chain_id).await?;
    Ok((chain_id, token, owner, provider))
}

pub async fn arc_status(network: &Network, address: Address) -> Result<Value, Stop> {
    let arc_rpc = read_http_provider(network, ARC_RPC_URL, &format!("RPC URL {ARC_RPC_URL}"))?;
    verify_chain(&arc_rpc, ARC_CHAIN_ID).await?;
    let arc_usdc = IERC20::new(ARC_USDC, &arc_rpc);
    let erc20_call = arc_usdc.balanceOf(address);
    let (native_res, erc20_res, block_res, base_res, gw_res, iris_res) = tokio::join!(
        arc_rpc.get_balance(address),
        erc20_call.call(),
        arc_rpc.get_block_number(),
        read_base_usdc(network, address),
        fetch_gateway_balances(network, address),
        fetch_iris_fast_fee_bps(network, ARC_DOMAIN, BASE_DOMAIN),
    );
    let native_wei = native_res?;
    let erc20_units = u128::try_from(erc20_res?).map_err(|_| Stop::failed("Arc ERC-20 USDC balance exceeds u128"))?;
    Ok(format_arc_status_json(block_res?, native_wei, erc20_units, base_res.ok(), gw_res, iris_res.ok()))
}

fn format_arc_status_json(block_number: u64, native_wei: U256, erc20_units: u128, base_usdc: Option<u128>, gw_res: Result<GatewayBalanceSummary, Stop>, iris_fee_bps: Option<u64>) -> Value {
    let (gw_avail, gw_arc, gw_base, gw_eth, gw_err) = match gw_res {
        Ok(gw) => (true, Some(Amount(gw.arc)), Some(Amount(gw.base)), Some(Amount(gw.ethereum)), None),
        Err(e) => (false, None, None, None, Some(e.detail)),
    };
    json!({
        "chainId": ARC_CHAIN_ID, "blockNumber": block_number, "nativeWei": native_wei.to_string(),
        "erc20Units": Amount(erc20_units), "baseUsdcUnits": base_usdc.map(Amount),
        "gatewayBalancesAvailable": gw_avail, "gatewayError": gw_err,
        "gatewayArcUnits": gw_arc, "gatewayBaseUnits": gw_base, "gatewayEthUnits": gw_eth,
        "cctpArcToBaseFastFeeBps": iris_fee_bps,
    })
}

async fn read_base_usdc(network: &Network, address: Address) -> Result<u128, Stop> {
    with_base_rpc(network, |base| async move {
        let bal = IERC20::new(BASE_USDC, &base).balanceOf(address).call().await?;
        u128::try_from(bal).map_err(|_| Stop::failed("Base USDC balance exceeds u128"))
    }).await
}

#[derive(Default)]
struct GatewayBalanceSummary { arc: u128, base: u128, ethereum: u128 }
#[derive(Deserialize)] struct GatewayBalancesResponse { balances: Vec<GatewayBalanceEntry> }
#[derive(Deserialize)] struct GatewayBalanceEntry { domain: u32, balance: String }

pub fn parse_decimal_usdc_micros_checked(raw: &str, round_up: bool) -> Result<u128, Stop> {
    let s = raw.trim();
    let bad = || Stop::failed(format!("invalid decimal USDC amount '{raw}'"));
    if s.is_empty() || s.starts_with('-') || s.starts_with('+') { return Err(bad()); }
    let mut parts = s.split('.');
    let (whole_s, frac_s) = (parts.next().unwrap_or(""), parts.next());
    if parts.next().is_some() || (whole_s.is_empty() && frac_s.is_none_or(str::is_empty)) || !whole_s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let whole: u128 = if whole_s.is_empty() { 0 } else { whole_s.parse().map_err(|_| Stop::failed(format!("USDC whole part overflow in '{raw}'")))? };
    let (frac, bump) = match frac_s {
        Some(f) => {
            if !f.bytes().all(|b| b.is_ascii_digit()) { return Err(Stop::failed(format!("invalid decimal USDC fraction in '{raw}'"))); }
            let prefix: String = f.chars().take(6).collect();
            let val: u128 = format!("{prefix:0<6}").parse().map_err(|_| Stop::failed(format!("USDC fraction overflow in '{raw}'")))?;
            (val, u128::from(round_up && f.chars().skip(6).any(|c| c != '0')))
        }
        None => (0, 0),
    };
    whole.checked_mul(1_000_000).and_then(|v| v.checked_add(frac)).and_then(|v| v.checked_add(bump))
        .ok_or_else(|| Stop::failed(format!("USDC micro-unit overflow in '{raw}'")))
}

pub fn parse_decimal_usdc_micros(raw: &str) -> u128 { parse_decimal_usdc_micros_checked(raw, false).unwrap_or(0) }

async fn fetch_gateway_balances(network: &Network, address: Address) -> Result<GatewayBalanceSummary, Stop> {
    let dep = format!("{address:#x}");
    let body = json!({ "token": "USDC", "sources": [
        {"domain": ARC_DOMAIN, "depositor": dep}, {"domain": BASE_DOMAIN, "depositor": dep}, {"domain": ETH_DOMAIN, "depositor": dep},
    ]});
    let parsed: GatewayBalancesResponse = network.rpc_client(&fresh())?
        .post(format!("{CIRCLE_GATEWAY_API}/v1/balances")).json(&body).send().await?.error_for_status()?
        .json().await.map_err(|e| Stop::failed(format!("Circle Gateway balances JSON: {e}")))?;
    let mut sum = GatewayBalanceSummary::default();
    for item in parsed.balances {
        let m = parse_decimal_usdc_micros_checked(&item.balance, false)?;
        match item.domain { ARC_DOMAIN => sum.arc = m, BASE_DOMAIN => sum.base = m, ETH_DOMAIN => sum.ethereum = m, _ => {} }
    }
    Ok(sum)
}

#[derive(Deserialize)]
struct IrisFeeEntry { #[serde(rename = "finalityThreshold")] finality_threshold: u32, #[serde(rename = "minimumFee")] minimum_fee: u64 }

async fn fetch_iris_fast_fee_bps(network: &Network, src: u32, dst: u32) -> Result<u64, Stop> {
    let entries: Vec<IrisFeeEntry> = network.rpc_client(&fresh())?
        .get(format!("{CIRCLE_IRIS_API}/v2/burn/USDC/fees/{src}/{dst}")).send().await?.error_for_status()?
        .json().await.map_err(|e| Stop::failed(format!("Circle IRIS fee JSON: {e}")))?;
    Ok(entries.iter().find(|e| e.finality_threshold == 1000).or_else(|| entries.first()).map(|e| e.minimum_fee).unwrap_or(0))
}

pub async fn arc_transfer(network: &Network, key: &crate::SecretKey, to: Address, amount: Amount) -> Result<Value, Stop> {
    if amount.0 == 0 { return Err(Stop::failed("transfer amount must be greater than zero")); }
    if to.is_zero() { return Err(Stop::failed("recipient address cannot be zero")); }
    let (_, _, from, provider) = connect_domain_signer(network, key, ARC_DOMAIN).await?;
    let usdc = IERC20::new(ARC_USDC, &provider);
    let value = U256::from(amount.0);
    check_balance_with_arc_gas(usdc.balanceOf(from).call().await?, value, true, "Arc USDC transfer")?;
    let receipt = require_success_receipt(
        usdc.transfer(to, value).send().await?.get_receipt().await.map_err(|e| Stop::failed(format!("Arc transfer receipt: {e}")))?,
        "Arc USDC transfer",
    )?;
    Ok(json!({ "txHash": format!("{:#x}", receipt.transaction_hash), "blockNumber": receipt.block_number, "from": format!("{from:#x}"), "to": format!("{to:#x}"), "amount": amount }))
}

async fn ensure_allowance<P: Provider>(token: Address, owner: Address, spender: Address, required: U256, provider: &P) -> Result<(), Stop> {
    let erc20 = IERC20::new(token, provider);
    if erc20.allowance(owner, spender).call().await? >= required { return Ok(()); }
    let receipt = erc20.approve(spender, required).send().await?.get_receipt().await
        .map_err(|e| Stop::failed(format!("USDC approve receipt: {e}")))?;
    require_success_receipt(receipt, "USDC approve")?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn circle_cctp_burn(
    network: &Network, key: &crate::SecretKey, source_domain: u32, destination_domain: u32,
    recipient: Address, amount: Amount, max_fee: Amount, min_finality_threshold: u32,
) -> Result<Value, Stop> {
    if amount.0 == 0 { return Err(Stop::failed("burn amount must be greater than zero")); }
    if recipient.is_zero() { return Err(Stop::failed("recipient address cannot be zero")); }
    if max_fee.0 >= amount.0 { return Err(Stop::failed("CCTP maxFee must be strictly less than burn amount")); }
    if source_domain == destination_domain { return Err(Stop::failed("source and destination domains must differ")); }
    let (_, token, owner, provider) = connect_domain_signer(network, key, source_domain).await?;
    let value = U256::from(amount.0);
    check_balance_with_arc_gas(IERC20::new(token, &provider).balanceOf(owner).call().await?, value, source_domain == ARC_DOMAIN, "CCTP burn")?;
    ensure_allowance(token, owner, TOKEN_MESSENGER_V2, value, &provider).await?;
    let pending = ITokenMessengerV2::new(TOKEN_MESSENGER_V2, &provider)
        .depositForBurn(value, destination_domain, address_to_bytes32(recipient), token, FixedBytes::ZERO, U256::from(max_fee.0), min_finality_threshold)
        .send().await?;
    let burn_tx_hash = *pending.tx_hash();
    let confirmed = match pending.get_receipt().await {
        Ok(r) => { require_success_receipt(r, "CCTP V2 depositForBurn")?; true }
        Err(_) => false,
    };
    Ok(json!({
        "burnTxHash": format!("{burn_tx_hash:#x}"), "sourceDomain": source_domain, "destinationDomain": destination_domain,
        "recipient": format!("{recipient:#x}"), "amount": amount, "confirmed": confirmed,
    }))
}

pub fn cctp_v2_message_nonce(message: &[u8]) -> Option<(u32, B256)> {
    if message.len() < 44 || u32::from_be_bytes(message[0..4].try_into().ok()?) != 1 { return None; }
    Some((u32::from_be_bytes(message[8..12].try_into().ok()?), B256::from_slice(&message[12..44])))
}

async fn check_cctp_v2_nonce_used(network: &Network, dest_domain: u32, nonce: B256) -> Option<bool> {
    let (chain_id, _, urls) = domain_config(network, dest_domain).ok()?;
    let url = select_verified_rpc_url(network, chain_id, &urls).await.ok()?;
    let provider: RootProvider = ProviderBuilder::default().connect_client(
        ClientBuilder::default().http_with_client(network.rpc_client(&fresh()).ok()?, url),
    );
    let used = IMessageTransmitterV2::new(MESSAGE_TRANSMITTER_V2, &provider).usedNonces(nonce).call().await.ok()?;
    Some(!used.is_zero())
}

#[derive(Deserialize)] struct IrisMessagesResponse { messages: Vec<IrisMessageEntry> }
#[derive(Deserialize)] struct IrisMessageEntry { status: String, message: Option<String>, attestation: Option<String> }

pub async fn circle_cctp_attestation(network: &Network, source_domain: u32, tx_hash: B256) -> Result<Value, Stop> {
    let pending = || json!({ "status": "pending", "message": Value::Null, "attestation": Value::Null, "alreadyMinted": false });
    let resp = network.rpc_client(&fresh())?.get(format!("{CIRCLE_IRIS_API}/v2/messages/{source_domain}?transactionHash={tx_hash:#x}")).send().await?;
    if resp.status().as_u16() == 404 { return Ok(pending()); }
    let parsed: IrisMessagesResponse = resp.error_for_status()?.json().await.map_err(|e| Stop::failed(format!("Circle IRIS attestation JSON: {e}")))?;
    let Some(first) = parsed.messages.into_iter().next() else { return Ok(pending()); };
    let mut already_minted = false;
    if first.status == "complete" {
        if let Some(Ok(msg_bytes)) = first.message.as_deref().map(str::parse::<Bytes>) {
            if let Some((dest, nonce)) = cctp_v2_message_nonce(&msg_bytes) {
                already_minted = check_cctp_v2_nonce_used(network, dest, nonce).await == Some(true);
            }
        }
    }
    Ok(json!({ "status": first.status, "message": first.message, "attestation": first.attestation, "alreadyMinted": already_minted }))
}

pub async fn circle_cctp_mint(network: &Network, key: &crate::SecretKey, destination_domain: u32, message: Bytes, attestation: Bytes) -> Result<Value, Stop> {
    if message.is_empty() || attestation.is_empty() { return Err(Stop::failed("CCTP message and attestation cannot be empty")); }
    let (chain_id, _, from, provider) = connect_domain_signer(network, key, destination_domain).await?;
    let txm = IMessageTransmitterV2::new(MESSAGE_TRANSMITTER_V2, &provider);
    if let Some((msg_dest, nonce)) = cctp_v2_message_nonce(&message) {
        if msg_dest == destination_domain && txm.usedNonces(nonce).call().await.is_ok_and(|u| !u.is_zero()) {
            return Ok(json!({ "mintTxHash": "", "alreadyMinted": true, "destinationDomain": destination_domain }));
        }
    }
    if destination_domain != ARC_DOMAIN && provider.get_balance(from).await?.is_zero() {
        return Err(Stop::new(Code::NoFunds, format!("Signer {from:#x} has 0 native ETH on chain {chain_id} for CCTP mint gas. Fund Base ETH or choose a funded Base wallet.")));
    }
    let receipt = require_success_receipt(
        txm.receiveMessage(message, attestation).send().await?.get_receipt().await.map_err(|e| Stop::failed(format!("CCTP receiveMessage receipt: {e}")))?,
        "CCTP V2 receiveMessage",
    )?;
    Ok(json!({ "mintTxHash": format!("{:#x}", receipt.transaction_hash), "alreadyMinted": false, "destinationDomain": destination_domain }))
}

pub async fn circle_gateway_deposit(network: &Network, key: &crate::SecretKey, source_domain: u32, amount: Amount) -> Result<Value, Stop> {
    if amount.0 == 0 { return Err(Stop::failed("deposit amount must be greater than zero")); }
    let (_, token, owner, provider) = connect_domain_signer(network, key, source_domain).await?;
    let value = U256::from(amount.0);
    check_balance_with_arc_gas(IERC20::new(token, &provider).balanceOf(owner).call().await?, value, source_domain == ARC_DOMAIN, "Gateway deposit")?;
    ensure_allowance(token, owner, GATEWAY_WALLET, value, &provider).await?;
    let pending = IGatewayWallet::new(GATEWAY_WALLET, &provider).deposit(token, value).send().await?;
    let deposit_tx_hash = *pending.tx_hash();
    let (confirmed, receipt_error) = match pending.get_receipt().await {
        Ok(r) => {
            require_success_receipt(r, "GatewayWallet deposit")?;
            (true, None)
        }
        Err(e) => (false, Some(format!("GatewayWallet deposit receipt: {e}"))),
    };
    let mut out = json!({
        "depositTxHash": format!("{deposit_tx_hash:#x}"),
        "sourceDomain": source_domain,
        "amount": amount,
        "confirmed": confirmed,
    });
    if let Some(err) = receipt_error {
        out["receiptError"] = json!(err);
    }
    Ok(out)
}

#[derive(Deserialize)] struct GatewayInfoResponse { domains: Vec<GatewayInfoDomain> }
#[derive(Deserialize)] struct GatewayInfoDomain { domain: u32, #[serde(rename = "burnIntentExpirationHeight")] burn_intent_expiration_height: String }
#[derive(Deserialize)] struct GatewayFeesJSON { total: Option<String> }
#[derive(Deserialize)]
struct GatewayTransferAPIResponse {
    #[serde(rename = "transferId")] transfer_id: Option<String>,
    #[serde(default)] attestation: Option<String>,
    #[serde(default)] signature: Option<String>,
    #[serde(default)] fees: Option<GatewayFeesJSON>,
}

async fn fetch_gateway_max_block_height(client: &reqwest::Client, source_domain: u32) -> Result<U256, Stop> {
    let info: GatewayInfoResponse = client.get(format!("{CIRCLE_GATEWAY_API}/v1/info")).send().await?.error_for_status()?
        .json().await.map_err(|e| Stop::failed(format!("Circle Gateway info JSON: {e}")))?;
    let h = info.domains.into_iter().find(|d| d.domain == source_domain).map(|d| d.burn_intent_expiration_height)
        .ok_or_else(|| Stop::failed(format!("Circle Gateway domain {source_domain} not listed")))?;
    let min_exp = U256::from_str_radix(&h, 10).map_err(|e| Stop::failed(format!("invalid expiration height: {e}")))?;
    Ok(min_exp.saturating_add(U256::from(gateway_expiration_buffer_blocks(source_domain))))
}

fn burn_intent_json(i: &BurnIntent) -> Value {
    json!({
        "maxBlockHeight": i.maxBlockHeight.to_string(),
        "maxFee": i.maxFee.to_string(),
        "spec": {
            "version": i.spec.version,
            "sourceDomain": i.spec.sourceDomain,
            "destinationDomain": i.spec.destinationDomain,
            "sourceContract": format!("{:#x}", i.spec.sourceContract),
            "destinationContract": format!("{:#x}", i.spec.destinationContract),
            "sourceToken": format!("{:#x}", i.spec.sourceToken),
            "destinationToken": format!("{:#x}", i.spec.destinationToken),
            "sourceDepositor": format!("{:#x}", i.spec.sourceDepositor),
            "destinationRecipient": format!("{:#x}", i.spec.destinationRecipient),
            "sourceSigner": format!("{:#x}", i.spec.sourceSigner),
            "destinationCaller": format!("{:#x}", i.spec.destinationCaller),
            "value": i.spec.value.to_string(),
            "salt": format!("{:#x}", i.spec.salt),
            "hookData": "0x",
        },
    })
}

fn gateway_endpoint(path: &str, forwarder: bool) -> String {
    if forwarder { format!("{CIRCLE_GATEWAY_API}{path}?enableForwarder=true") } else { format!("{CIRCLE_GATEWAY_API}{path}") }
}

async fn execute_gateway_mint_after_attestation(
    network: &Network,
    key: &crate::SecretKey,
    destination_domain: u32,
    attested: &GatewayTransferAPIResponse,
) -> Result<String, (Option<String>, String)> {
    let att: Bytes = attested
        .attestation
        .as_deref()
        .ok_or_else(|| (None, "Circle Gateway response omitted attestation for manual mint".to_owned()))?
        .parse()
        .map_err(|e| (None, format!("invalid attestation hex: {e}")))?;
    let sig: Bytes = attested
        .signature
        .as_deref()
        .ok_or_else(|| (None, "Circle Gateway response omitted operator signature for manual mint".to_owned()))?
        .parse()
        .map_err(|e| (None, format!("invalid operator signature hex: {e}")))?;
    let (_, _, _, provider) = connect_domain_signer(network, key, destination_domain)
        .await
        .map_err(|e| (None, e.detail))?;
    let pending = IGatewayMinter::new(GATEWAY_MINTER, &provider)
        .gatewayMint(att, sig)
        .send()
        .await
        .map_err(|e| (None, format!("GatewayMinter gatewayMint send: {e}")))?;
    let tx_hash = format!("{:#x}", *pending.tx_hash());
    let receipt = pending
        .get_receipt()
        .await
        .map_err(|e| (Some(tx_hash.clone()), format!("GatewayMinter gatewayMint receipt: {e}")))?;
    require_success_receipt(receipt, "GatewayMinter gatewayMint")
        .map_err(|e| (Some(tx_hash.clone()), e.detail))?;
    Ok(tx_hash)
}

fn build_gateway_transfer_payload(
    attested: GatewayTransferAPIResponse,
    source_domain: u32,
    destination_domain: u32,
    amount: Amount,
    mint_result: Option<Result<String, (Option<String>, String)>>,
) -> Value {
    let total_fee = attested.fees.and_then(|f| f.total);
    let mut out = json!({
        "transferId": attested.transfer_id,
        "attestation": attested.attestation,
        "operatorSignature": attested.signature,
        "totalFeeUSDC": total_fee,
        "mintTxHash": Value::Null,
        "sourceDomain": source_domain,
        "destinationDomain": destination_domain,
        "amount": amount,
    });
    match mint_result {
        Some(Ok(tx_hash)) => {
            out["mintTxHash"] = json!(tx_hash);
            out["mintConfirmed"] = json!(true);
        }
        Some(Err((attempt_tx_hash, mint_err))) => {
            out["mintConfirmed"] = json!(false);
            out["mintError"] = json!(mint_err);
            if let Some(tx_hash) = attempt_tx_hash {
                out["mintAttemptTxHash"] = json!(tx_hash);
            }
        }
        None => {}
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub async fn circle_gateway_transfer(
    network: &Network, key: &crate::SecretKey, source_domain: u32, destination_domain: u32,
    recipient: Address, amount: Amount, max_fee: Amount, enable_forwarder: bool, execute_mint: bool,
) -> Result<Value, Stop> {
    if amount.0 == 0 { return Err(Stop::failed("transfer amount must be greater than zero")); }
    if recipient.is_zero() { return Err(Stop::failed("recipient address cannot be zero")); }
    if max_fee.0 > GATEWAY_MAX_FEE_CEILING_MICROS { return Err(Stop::failed("Gateway maxFee exceeds safety ceiling ($50 USDC)")); }
    if source_domain == destination_domain { return Err(Stop::failed("source and destination domains must differ")); }
    let (_, source_token, _) = domain_config(network, source_domain)?;
    let (_, dest_token, _) = domain_config(network, destination_domain)?;
    let pk = signer(key)?;
    let client = network.client(&fresh())?;
    let max_h = fetch_gateway_max_block_height(&client, source_domain).await?;
    let intent = build_burn_intent(source_domain, destination_domain, source_token, dest_token, pk.address(), recipient, U256::from(amount.0), max_h, U256::from(max_fee.0), B256::random());
    let payload = json!([{ "burnIntent": burn_intent_json(&intent), "signature": sign_burn_intent(&pk, &intent)? }]);
    let resp = client.post(gateway_endpoint("/v1/transfer", enable_forwarder)).json(&payload).send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if text.to_ascii_lowercase().contains("insufficient balance") {
            return Err(Stop::new(Code::NoFunds, format!("Circle Gateway balance too low: {text}")));
        }
        return Err(Stop::failed(format!("Circle Gateway transfer HTTP {status}: {text}")));
    }
    let attested: GatewayTransferAPIResponse = resp.json().await.map_err(|e| Stop::failed(format!("Circle Gateway transfer response JSON: {e}")))?;
    // Never discard the burn attestation/signature once Circle /v1/transfer has accepted it:
    // return them alongside `mintError` so the caller can persist and retry `gatewayMint`.
    let mint_result = if execute_mint && !enable_forwarder {
        Some(execute_gateway_mint_after_attestation(network, key, destination_domain, &attested).await)
    } else {
        None
    };
    Ok(build_gateway_transfer_payload(attested, source_domain, destination_domain, amount, mint_result))
}

fn parse_gateway_estimate_value(raw: Value, fallback_max_height: String) -> Result<Value, Stop> {
    let first_height = |v: Option<&Value>| v.and_then(|a| a.get(0)).and_then(|i| i.pointer("/burnIntent/maxBlockHeight")).and_then(Value::as_str).map(str::to_owned);
    if raw.is_array() {
        return Ok(json!({
            "baseFeeUSDC": "0", "forwardingFeeUSDC": Value::Null, "totalFeeUSDC": "0",
            "totalFeeMicros": Amount(0), "maxBlockHeight": first_height(Some(&raw)).unwrap_or(fallback_max_height),
        }));
    }
    if !raw.is_object() { return Err(Stop::failed("Circle Gateway estimate JSON: expected object or array")); }
    let max_h = first_height(raw.get("body")).unwrap_or(fallback_max_height);
    let total_s = raw.pointer("/fees/total").and_then(Value::as_str).unwrap_or("0").to_owned();
    let base_s = raw.pointer("/fees/perIntent/0/baseFee").and_then(Value::as_str).unwrap_or("0").to_owned();
    let fwd_s = raw.pointer("/fees/forwardingFee").and_then(Value::as_str).map(str::to_owned);
    let total_micros = parse_decimal_usdc_micros_checked(&total_s, true)?;
    Ok(json!({ "baseFeeUSDC": base_s, "forwardingFeeUSDC": fwd_s, "totalFeeUSDC": total_s, "totalFeeMicros": Amount(total_micros), "maxBlockHeight": max_h }))
}

#[allow(clippy::too_many_arguments)]
pub async fn circle_gateway_estimate(
    network: &Network, source_domain: u32, destination_domain: u32,
    depositor: Address, recipient: Address, amount: Amount, max_fee: Amount, enable_forwarder: bool,
) -> Result<Value, Stop> {
    if amount.0 == 0 { return Err(Stop::failed("estimate amount must be greater than zero")); }
    if depositor.is_zero() || recipient.is_zero() { return Err(Stop::failed("depositor and recipient addresses cannot be zero")); }
    if source_domain == destination_domain { return Err(Stop::failed("source and destination domains must differ")); }
    let (_, src_tok, _) = domain_config(network, source_domain)?;
    let (_, dst_tok, _) = domain_config(network, destination_domain)?;
    let client = network.rpc_client(&fresh())?;
    let max_h = fetch_gateway_max_block_height(&client, source_domain).await?;
    let intent = build_burn_intent(source_domain, destination_domain, src_tok, dst_tok, depositor, recipient, U256::from(amount.0), max_h, U256::from(max_fee.0), B256::random());
    let resp = client.post(gateway_endpoint("/v1/estimate", enable_forwarder)).json(&json!([burn_intent_json(&intent)])).send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(Stop::failed(format!("Circle Gateway estimate HTTP {status}: {text}")));
    }
    let raw: Value = resp.json().await.map_err(|e| Stop::failed(format!("Circle Gateway estimate response JSON: {e}")))?;
    parse_gateway_estimate_value(raw, intent.maxBlockHeight.to_string())
}

pub async fn circle_gateway_status(network: &Network, transfer_id: &str) -> Result<Value, Stop> {
    let id = transfer_id.trim();
    if !is_valid_transfer_id(id) { return Err(Stop::failed("invalid Circle Gateway transferId")); }
    let resp = network.rpc_client(&fresh())?.get(format!("{CIRCLE_GATEWAY_API}/v1/transfer/{id}")).send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(Stop::failed(format!("Circle Gateway status HTTP {status}: {text}")));
    }
    let raw: Value = resp.json().await.map_err(|e| Stop::failed(format!("Circle Gateway status JSON: {e}")))?;
    let state = raw.get("status").and_then(Value::as_str).or_else(|| raw.pointer("/forwarding/status").and_then(Value::as_str)).unwrap_or("unknown");
    let mint_tx = ["/mintTxHash", "/forwarding/txHash", "/forwarding/transactionHash"]
        .into_iter().find_map(|p| raw.pointer(p).and_then(Value::as_str)).map(String::from);
    Ok(json!({ "transferId": id, "status": state, "mintTxHash": mint_tx, "hasAttestation": raw.get("attestation").and_then(Value::as_str).is_some() }))
}

#[allow(clippy::too_many_arguments)]
pub fn build_burn_intent(
    source_domain: u32, destination_domain: u32, source_token: Address, destination_token: Address,
    depositor: Address, recipient: Address, value: U256, max_block_height: U256, max_fee: U256, salt: B256,
) -> BurnIntent {
    BurnIntent {
        maxBlockHeight: max_block_height, maxFee: max_fee,
        spec: TransferSpec {
            version: 1, sourceDomain: source_domain, destinationDomain: destination_domain,
            sourceContract: address_to_bytes32(GATEWAY_WALLET), destinationContract: address_to_bytes32(GATEWAY_MINTER),
            sourceToken: address_to_bytes32(source_token), destinationToken: address_to_bytes32(destination_token),
            sourceDepositor: address_to_bytes32(depositor), destinationRecipient: address_to_bytes32(recipient),
            sourceSigner: address_to_bytes32(depositor), destinationCaller: FixedBytes::ZERO,
            value, salt, hookData: Bytes::new(),
        },
    }
}

pub fn sign_burn_intent(pk: &PrivateKeySigner, intent: &BurnIntent) -> Result<String, Stop> {
    sign_hash_hex(pk, &intent.eip712_signing_hash(&gateway_eip712_domain()), Some("EIP-712 BurnIntent sign"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[test]
    fn address_padding_is_canonical_32_bytes() {
        let p = address_to_bytes32(ARC_USDC);
        assert_eq!((&p.as_slice()[..12], &p.as_slice()[12..]), (&[0u8; 12][..], ARC_USDC.as_slice()));
    }

    #[test]
    fn decimal_usdc_parser_is_exact() {
        for (s, exp) in [("0", 0), ("5", 5_000_000), ("12.34", 12_340_000), ("0.000001", 1), ("1.123456789", 1_123_456)] {
            assert_eq!(parse_decimal_usdc_micros(s), exp);
        }
    }

    #[test]
    fn burn_intent_eip712_signs_and_recovers_signer() {
        let pk = PrivateKeySigner::from_bytes(&B256::from([0x11u8; 32])).unwrap();
        let intent = build_burn_intent(
            ARC_DOMAIN, BASE_DOMAIN, ARC_USDC, BASE_USDC, pk.address(), address!("000000000000000000000000000000000000bEEF"),
            U256::from(2_500_000u64), U256::from(35_000_000u64), U256::from(100_000u64), B256::from([0x22u8; 32]),
        );
        let sig_hex = sign_burn_intent(&pk, &intent).unwrap();
        assert_eq!(sig_hex.len(), 132);
        let sig: alloy::primitives::Signature = sig_hex.parse().unwrap();
        assert_eq!(sig.recover_address_from_prehash(&intent.eip712_signing_hash(&gateway_eip712_domain())).unwrap(), pk.address());
    }

    #[test]
    fn gateway_domain_separator_matches_live_onchain_contract() {
        assert_eq!(format!("{:#x}", gateway_eip712_domain().separator()), "0x23a37920eca61226c76d13c4462857a362147e4b18da665dba894fa297ae4f34");
    }

    #[test]
    fn forwarder_gateway_response_deserializes_without_top_level_attestation() {
        let p: GatewayTransferAPIResponse = serde_json::from_str(r#"{"transferId":"3c90c3cc-0d44-4b50-8888-8dd25736052a","fees":{"total":"0.056028","token":"USDC"}}"#).unwrap();
        assert_eq!((p.transfer_id.as_deref(), p.attestation.is_none(), p.signature.is_none(), p.fees.and_then(|f| f.total).as_deref()),
            (Some("3c90c3cc-0d44-4b50-8888-8dd25736052a"), true, true, Some("0.056028")));
    }

    #[test]
    fn gateway_expiration_buffer_provides_headroom_for_fast_chains() {
        assert!(gateway_expiration_buffer_blocks(ARC_DOMAIN) >= 100_000 && gateway_expiration_buffer_blocks(BASE_DOMAIN) >= 10_000 && gateway_expiration_buffer_blocks(ETH_DOMAIN) >= 1_000);
    }

    #[test]
    fn transfer_id_and_estimate_parser_validate_strictly() {
        assert!(is_valid_transfer_id("3c90c3cc-0d44-4b50-8888-8dd25736052a"));
        for bad in ["", "../info", "abc?foo=1"] { assert!(!is_valid_transfer_id(bad)); }
        let raw = json!({"body": [{"burnIntent": {"maxBlockHeight": "34981655"}}], "fees": {"token": "USDC", "total": "0.056028", "perIntent": [{"domain": 26, "baseFee": "0.0035"}], "forwardingFee": "0.052528"}});
        let p = parse_gateway_estimate_value(raw, "0".into()).unwrap();
        assert_eq!((&p["baseFeeUSDC"], &p["forwardingFeeUSDC"], &p["totalFeeUSDC"], &p["totalFeeMicros"], &p["maxBlockHeight"]),
            (&json!("0.0035"), &json!("0.052528"), &json!("0.056028"), &json!("56028"), &json!("34981655")));
        assert!(check_balance_with_arc_gas(U256::from(1_000_000u64), U256::from(1_000_000u64), true, "transfer").is_err());
        assert!(check_balance_with_arc_gas(U256::from(1_009_999u64), U256::from(1_000_000u64), true, "transfer").is_err());
        assert!(check_balance_with_arc_gas(U256::from(1_010_000u64), U256::from(1_000_000u64), true, "transfer").is_ok());
        assert!(check_balance_with_arc_gas(U256::from(1_000_000u64), U256::from(1_000_000u64), false, "burn").is_ok());
    }

    #[test]
    fn property_decimal_usdc_parser_and_transfer_id_invariants() {
        let mut st: u64 = 0x5EED_C10A_4004_2026;
        for _ in 0..2_000 {
            let (whole, frac) = (u128::from(splitmix64(&mut st) % 1_000_000_000), u128::from(splitmix64(&mut st) % 1_000_000));
            let fmt = format!("{whole}.{frac:06}");
            let exp = whole * 1_000_000 + frac;
            assert_eq!((parse_decimal_usdc_micros_checked(&fmt, false).unwrap(), parse_decimal_usdc_micros_checked(&fmt, true).unwrap()), (exp, exp));
            let ext = format!("{fmt}{}", (splitmix64(&mut st) % 9) + 1);
            assert_eq!((parse_decimal_usdc_micros_checked(&ext, false).unwrap(), parse_decimal_usdc_micros_checked(&ext, true).unwrap()), (exp, exp + 1));
        }
        for bad in ["", " ", "-1.0", "+1.0", "1e-6", "12.34 USD", "1.2.3", ".", "NaN", "999999999999999999999999999999999999999"] {
            assert!(parse_decimal_usdc_micros_checked(bad, true).is_err(), "accepted '{bad}'");
        }
        for bad_id in ["", "../info", "a/b", "a?b=1", "a#frag", "a%2fb", "id\r\nX-Foo: bar", &"a".repeat(129)] {
            assert!(!is_valid_transfer_id(bad_id), "accepted '{bad_id}'");
        }
    }

    #[test]
    fn property_eip712_burn_intent_signs_and_recovers_100_random_keys() {
        let (mut st, domain) = (0xA1C0_5042_CAFE_BABE, gateway_eip712_domain());
        for _ in 0..100 {
            let mut key = [0u8; 32];
            for c in key.chunks_exact_mut(8) { c.copy_from_slice(&splitmix64(&mut st).to_le_bytes()); }
            key[0] |= 1;
            let pk = PrivateKeySigner::from_bytes(&B256::from(key)).unwrap();
            let mut recip = [0u8; 20];
            for c in recip.chunks_exact_mut(4) { c.copy_from_slice(&(splitmix64(&mut st) as u32).to_le_bytes()); }
            recip[19] |= 1;
            let intent = build_burn_intent(
                ARC_DOMAIN, BASE_DOMAIN, ARC_USDC, BASE_USDC, pk.address(), Address::from(recip),
                U256::from((splitmix64(&mut st) % 100_000_000) + 1), U256::from(35_000_000u64 + (splitmix64(&mut st) % 1_000_000)),
                U256::from((splitmix64(&mut st) % 500_000) + 1), B256::from(key),
            );
            let sig: alloy::primitives::Signature = sign_burn_intent(&pk, &intent).unwrap().parse().unwrap();
            assert_eq!(sig.recover_address_from_prehash(&intent.eip712_signing_hash(&domain)).unwrap(), pk.address());
        }
    }

    #[test]
    fn cctp_v2_message_nonce_extracts_destination_domain_and_nonce() {
        let mut msg = vec![0u8; 64];
        msg[0..4].copy_from_slice(&1u32.to_be_bytes());
        msg[4..8].copy_from_slice(&ARC_DOMAIN.to_be_bytes());
        msg[8..12].copy_from_slice(&BASE_DOMAIN.to_be_bytes());
        let nonce = B256::repeat_byte(0xab);
        msg[12..44].copy_from_slice(nonce.as_slice());
        assert_eq!(cctp_v2_message_nonce(&msg), Some((BASE_DOMAIN, nonce)));
        let mut v1 = msg.clone();
        v1[0..4].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!((cctp_v2_message_nonce(&v1), cctp_v2_message_nonce(&msg[..43])), (None, None));
        // GHF-6: Gateway balance failure must report unavailable (null), never coerce to "0".
        let err_doc = format_arc_status_json(1, U256::ZERO, 500, None, Err(Stop::failed("gateway timeout")), None);
        assert_eq!((&err_doc["gatewayBalancesAvailable"], &err_doc["gatewayArcUnits"], &err_doc["gatewayError"]), (&json!(false), &json!(null), &json!("gateway timeout")));
        let ok_doc = format_arc_status_json(1, U256::ZERO, 500, Some(10), Ok(GatewayBalanceSummary { arc: 123, base: 45, ethereum: 6 }), Some(1));
        assert_eq!((&ok_doc["gatewayBalancesAvailable"], &ok_doc["gatewayArcUnits"]), (&json!(true), &json!("123")));
    }

    #[test]
    fn gateway_transfer_preserves_attestation_and_signature_when_mint_fails() {
        let attested = GatewayTransferAPIResponse {
            transfer_id: Some("gw-transfer-recover-1".into()),
            attestation: Some("0xdeadbeef".into()),
            signature: Some("0xcafebabe".into()),
            fees: Some(GatewayFeesJSON { total: Some("0.05".into()) }),
        };
        let payload = build_gateway_transfer_payload(
            attested,
            ARC_DOMAIN,
            BASE_DOMAIN,
            Amount(5_000_000),
            Some(Err((Some("0x1111".into()), "GatewayMinter gatewayMint receipt: timeout".into()))),
        );
        assert_eq!(payload["transferId"], "gw-transfer-recover-1");
        assert_eq!(payload["attestation"], "0xdeadbeef");
        assert_eq!(payload["operatorSignature"], "0xcafebabe");
        assert!(payload["mintTxHash"].is_null());
        assert_eq!(payload["mintConfirmed"], false);
        assert_eq!(payload["mintAttemptTxHash"], "0x1111");
        assert!(payload["mintError"].as_str().unwrap().contains("timeout"));
    }
}
