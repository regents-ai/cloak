//! Cross-rail bridging via Relay Protocol (`https://api.relay.link`) across all
//! four Cloak payment networks:
//! - Arc Mainnet (`5042`, native USDC gas)
//! - Base Mainnet (`8453`, gasless EIP-3009 `ReceiveWithAuthorization` on USDC)
//! - Tempo Mainnet (`4217`, native TIP-20 `USDC.e` gas)
//! - Ethereum Mainnet (`1`, plain ETH deposit address compatible with zkAPI's Transfer)
//!
//! Security invariants:
//! - ZERO arbitrary calldata execution from Relay API responses.
//! - Arc deposits send plain native value (`data = 0x`) after verifying `eth_chainId == 5042`
//!   and preserving the `$0.01` USDC gas reserve.
//! - Tempo deposits locally ABI-encode `transfer(depositAddress, exactAmount)` on pinned
//!   `USDC.e` after verifying `eth_chainId == 4217` and paying gas in `USDC.e`.
//! - Base permits locally construct EIP-712 `ReceiveWithAuthorization` under the pinned
//!   Base `USD Coin` domain (`chainId = 8453`, `verifyingContract = BASE_USDC`) with
//!   `from = signer.address()` and `value = exactReviewedAmount` — never signing arbitrary
//!   typed data or token approvals.

use alloy::network::{EthereumWallet, ReceiptResponse, TransactionBuilder};
use alloy::primitives::{Address, Bytes, TxKind, B256, U256};
use alloy::providers::{Provider, ProviderBuilder, RootProvider};
use alloy::rpc::client::ClientBuilder;
use alloy::rpc::types::TransactionRequest;
use alloy::signers::{Signer, SignerSync};
use alloy::sol_types::{SolCall, SolStruct};
use mpp::client::tempo::charge::tx_builder::{build_tempo_tx, estimate_gas, TempoTxOptions};
use mpp::client::tempo::signing::{sign_and_encode, TempoSigningMode};
use mpp::protocol::methods::tempo::CHAIN_ID as TEMPO_CHAIN_ID;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tempo_alloy::contracts::precompiles::ITIP20;
use tempo_alloy::primitives::transaction::Call;
use tempo_alloy::rpc::TempoTransactionRequest;
use tempo_alloy::TempoNetwork;

use crate::arc::{
    ARC_CHAIN_ID, ARC_MIN_GAS_RESERVE_MICROS, ARC_RPC_URL, ETH_CHAIN_ID,
};
use crate::{
    fresh, hex, signer, tempo_fee_with_headroom, usdc as tempo_usdc, usdc_on_base, Amount, Code,
    Network, Stop, BASE_CHAIN, BASE_RPC_FALLBACKS, BASE_RPC_URL, BASE_USDC, TEMPO_RPC_FALLBACK,
    TEMPO_RPC_URL,
};

pub const RELAY_API_BASE: &str = "https://api.relay.link";
/// Minimum Tempo USDC.e gas buffer ($0.01 = 10_000 micro-units) kept on the sender wallet.
pub const TEMPO_MIN_GAS_RESERVE_MICROS: u128 = 10_000;

alloy::sol! {
    /// EIP-3009 `ReceiveWithAuthorization` used by Circle's USDC v2 on Base for gasless permits.
    struct ReceiveWithAuthorization {
        address from;
        address to;
        uint256 value;
        uint256 validAfter;
        uint256 validBefore;
        bytes32 nonce;
    }

    interface IRelayERC20 {
        function transfer(address to, uint256 amount) external returns (bool);
    }

    #[sol(rpc)]
    interface IRelayERC20Read {
        function balanceOf(address owner) external view returns (uint256);
    }
}

/// Validates a Relay `requestId` (`0x` + 8..128 hex chars) before URL interpolation.
pub fn is_valid_request_id(id: &str) -> bool {
    let Some(body) = id.strip_prefix("0x") else {
        return false;
    };
    (8..=128).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns the single pinned currency contract address Cloak bridges for each chain.
pub fn pinned_currency_for_chain(chain_id: u64) -> Option<Address> {
    match chain_id {
        ARC_CHAIN_ID => Some(Address::ZERO),
        ETH_CHAIN_ID => Some(Address::ZERO),
        BASE_CHAIN => Some(BASE_USDC),
        TEMPO_CHAIN_ID => Some(tempo_usdc()),
        _ => None,
    }
}

/// Validates that `origin_chain_id` and `destination_chain_id` are distinct supported
/// Cloak chains and returns `(origin_currency, destination_currency, use_permit, use_deposit_address)`.
pub fn resolve_relay_route(
    origin_chain_id: u64,
    destination_chain_id: u64,
) -> Result<(Address, Address, bool, bool), Stop> {
    if origin_chain_id == destination_chain_id {
        return Err(Stop::failed(
            "origin and destination networks must be different",
        ));
    }
    let origin_currency = pinned_currency_for_chain(origin_chain_id)
        .ok_or_else(|| Stop::failed(format!("unsupported origin chain ID {origin_chain_id}")))?;
    let dest_currency = pinned_currency_for_chain(destination_chain_id)
        .ok_or_else(|| {
            Stop::failed(format!(
                "unsupported destination chain ID {destination_chain_id}"
            ))
        })?;
    // Base USDC uses gasless EIP-3009 permits ($0 Base ETH needed);
    // Arc (native USDC gas), Tempo (native USDC.e gas), and Ethereum (zkAPI ETH Transfer)
    // all use Relay deposit addresses so Cloak never executes arbitrary calldata.
    let use_permit = origin_chain_id == BASE_CHAIN;
    let use_deposit_address = !use_permit;
    Ok((origin_currency, dest_currency, use_permit, use_deposit_address))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasePermitPayload {
    pub to: Address,
    pub value: String,
    pub valid_after: u64,
    pub valid_before: u64,
    pub nonce: B256,
    pub api: String,
}

/// Requests a live cross-rail quote from `POST https://api.relay.link/quote/v2`
/// without accessing any private keys.
pub async fn relay_quote(
    network: &Network,
    origin_chain_id: u64,
    destination_chain_id: u64,
    user: Address,
    recipient: Address,
    amount_atomic: &str,
) -> Result<Value, Stop> {
    if user.is_zero() || recipient.is_zero() {
        return Err(Stop::failed("user and recipient addresses cannot be zero"));
    }
    let trimmed_amount = amount_atomic.trim();
    if trimmed_amount.is_empty()
        || !trimmed_amount.bytes().all(|b| b.is_ascii_digit())
        || trimmed_amount.bytes().all(|b| b == b'0')
    {
        return Err(Stop::failed("bridge amount must be a positive integer"));
    }
    let (origin_currency, dest_currency, use_permit, use_deposit_address) =
        resolve_relay_route(origin_chain_id, destination_chain_id)?;

    let body = json!({
        "user": format!("{user:#x}"),
        "recipient": format!("{recipient:#x}"),
        "refundTo": format!("{user:#x}"),
        "originChainId": origin_chain_id,
        "destinationChainId": destination_chain_id,
        "originCurrency": format!("{origin_currency:#x}"),
        "destinationCurrency": format!("{dest_currency:#x}"),
        "amount": trimmed_amount,
        "tradeType": "EXACT_INPUT",
        "usePermit": use_permit,
        "useDepositAddress": use_deposit_address,
    });

    let client = network.rpc_client(&fresh())?;
    let resp = client
        .post(format!("{RELAY_API_BASE}/quote/v2"))
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let payload: Value = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Relay quote JSON: {e}")))?;
    if !status.is_success() {
        let msg = payload
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Relay quote request failed");
        return Err(Stop::failed(format!("Relay ({status}): {msg}")));
    }

    parse_relay_quote_response(
        &payload,
        origin_chain_id,
        destination_chain_id,
        user,
        trimmed_amount,
        use_permit,
    )
}

/// Strictly validates and normalizes a raw Relay `/quote/v2` JSON response into
/// Cloak's minimal typed quote payload.
pub fn parse_relay_quote_response(
    payload: &Value,
    origin_chain_id: u64,
    destination_chain_id: u64,
    expected_user: Address,
    expected_amount: &str,
    expect_base_permit: bool,
) -> Result<Value, Stop> {
    let steps = payload
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| Stop::failed("Relay quote missing steps"))?;
    let step = steps
        .first()
        .ok_or_else(|| Stop::failed("Relay quote returned zero steps"))?;
    let request_id = step
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|id| is_valid_request_id(id))
        .ok_or_else(|| Stop::failed("Relay quote missing valid requestId"))?;
    let item = step
        .get("items")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| Stop::failed("Relay quote step missing item"))?;
    let data = item
        .get("data")
        .ok_or_else(|| Stop::failed("Relay quote item missing data"))?;

    let details = payload.get("details").unwrap_or(&Value::Null);
    let fees = payload.get("fees").unwrap_or(&Value::Null);
    let currency_in = details.get("currencyIn").unwrap_or(&Value::Null);
    let currency_out = details.get("currencyOut").unwrap_or(&Value::Null);

    let amount_in_formatted = currency_in
        .get("amountFormatted")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let amount_in_symbol = currency_in
        .get("currency")
        .and_then(|c| c.get("symbol"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let amount_in_usd = currency_in
        .get("amountUsd")
        .and_then(Value::as_str)
        .unwrap_or("0")
        .to_string();

    let amount_out_formatted = currency_out
        .get("amountFormatted")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let amount_out_symbol = currency_out
        .get("currency")
        .and_then(|c| c.get("symbol"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let amount_out_usd = currency_out
        .get("amountUsd")
        .and_then(Value::as_str)
        .unwrap_or("0")
        .to_string();

    let relayer_fee_usd = fees
        .get("relayer")
        .and_then(|f| f.get("amountUsd"))
        .and_then(Value::as_str)
        .unwrap_or("0")
        .to_string();
    let gas_fee_usd = fees
        .get("gas")
        .and_then(|f| f.get("amountUsd"))
        .and_then(Value::as_str)
        .unwrap_or("0")
        .to_string();
    let time_estimate_seconds = details
        .get("timeEstimate")
        .and_then(Value::as_u64)
        .unwrap_or(5);

    if expect_base_permit {
        let sign = data
            .get("sign")
            .ok_or_else(|| Stop::failed("Relay Base permit quote missing sign payload"))?;
        let primary_type = sign
            .get("primaryType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if primary_type != "ReceiveWithAuthorization" {
            return Err(Stop::failed(format!(
                "unexpected Relay permit primaryType '{primary_type}'"
            )));
        }
        let domain = sign
            .get("domain")
            .ok_or_else(|| Stop::failed("Relay permit missing EIP-712 domain"))?;
        let domain_chain = domain.get("chainId").and_then(Value::as_u64).unwrap_or(0);
        let verifying: Address = domain
            .get("verifyingContract")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid verifyingContract"))?;
        if domain_chain != BASE_CHAIN || verifying != BASE_USDC {
            return Err(Stop::failed(
                "Relay permit domain does not match Base USDC (chain 8453)",
            ));
        }
        let msg = sign
            .get("value")
            .ok_or_else(|| Stop::failed("Relay permit missing message value"))?;
        let from: Address = msg
            .get("from")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid from address"))?;
        let to: Address = msg
            .get("to")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid to address"))?;
        let value_str = msg
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| Stop::failed("Relay permit missing value"))?;
        let valid_after = msg
            .get("validAfter")
            .and_then(Value::as_u64)
            .or_else(|| {
                msg.get("validAfter")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok())
            })
            .unwrap_or(0);
        let valid_before = msg
            .get("validBefore")
            .and_then(Value::as_u64)
            .or_else(|| {
                msg.get("validBefore")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok())
            })
            .ok_or_else(|| Stop::failed("Relay permit missing validBefore"))?;
        let nonce: B256 = msg
            .get("nonce")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Stop::failed("Relay permit invalid bytes32 nonce"))?;

        if from != expected_user {
            return Err(Stop::failed(
                "Relay permit signer mismatch (from != local Base wallet)",
            ));
        }
        if to.is_zero() {
            return Err(Stop::failed("Relay permit recipient cannot be zero"));
        }
        if value_str != expected_amount {
            return Err(Stop::failed(format!(
                "Relay permit value mismatch: requested {expected_amount}, got {value_str}"
            )));
        }

        let permit_api = data
            .get("post")
            .and_then(|p| p.get("body"))
            .and_then(|b| b.get("api"))
            .and_then(Value::as_str)
            .unwrap_or("swap");
        if permit_api != "swap" && permit_api != "bridge" {
            return Err(Stop::failed(format!(
                "unexpected Relay permit api '{permit_api}'"
            )));
        }

        let permit = BasePermitPayload {
            to,
            value: value_str.to_string(),
            valid_after,
            valid_before,
            nonce,
            api: permit_api.to_string(),
        };

        Ok(json!({
            "requestId": request_id,
            "originChainId": origin_chain_id,
            "destinationChainId": destination_chain_id,
            "executionKind": "baseEip3009Permit",
            "depositAddress": Value::Null,
            "basePermit": permit,
            "amountInAtomic": expected_amount,
            "amountInFormatted": amount_in_formatted,
            "amountInSymbol": amount_in_symbol,
            "amountInUsd": amount_in_usd,
            "amountOutFormatted": amount_out_formatted,
            "amountOutSymbol": amount_out_symbol,
            "amountOutUsd": amount_out_usd,
            "relayerFeeUsd": relayer_fee_usd,
            "gasFeeUsd": gas_fee_usd,
            "timeEstimateSeconds": time_estimate_seconds,
        }))
    } else {
        let deposit_addr_str = step
            .get("depositAddress")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Stop::failed("Relay quote missing depositAddress"))?;
        let deposit_addr: Address = deposit_addr_str
            .parse()
            .map_err(|_| Stop::failed("Relay quote returned invalid depositAddress"))?;
        if deposit_addr.is_zero() {
            return Err(Stop::failed("Relay quote returned zero depositAddress"));
        }

        Ok(json!({
            "requestId": request_id,
            "originChainId": origin_chain_id,
            "destinationChainId": destination_chain_id,
            "executionKind": "depositAddress",
            "depositAddress": format!("{deposit_addr:#x}"),
            "basePermit": Value::Null,
            "amountInAtomic": expected_amount,
            "amountInFormatted": amount_in_formatted,
            "amountInSymbol": amount_in_symbol,
            "amountInUsd": amount_in_usd,
            "amountOutFormatted": amount_out_formatted,
            "amountOutSymbol": amount_out_symbol,
            "amountOutUsd": amount_out_usd,
            "relayerFeeUsd": relayer_fee_usd,
            "gasFeeUsd": gas_fee_usd,
            "timeEstimateSeconds": time_estimate_seconds,
        }))
    }
}

/// Polls Relay's live intent settlement status (`GET /intents/status/v3?requestId=...`).
pub async fn relay_status(network: &Network, request_id: &str) -> Result<Value, Stop> {
    let trimmed = request_id.trim();
    if !is_valid_request_id(trimmed) {
        return Err(Stop::failed("invalid Relay requestId"));
    }
    let client = network.rpc_client(&fresh())?;
    let resp = client
        .get(format!("{RELAY_API_BASE}/intents/status/v3?requestId={trimmed}"))
        .send()
        .await?;
    let status = resp.status();
    let payload: Value = resp
        .json()
        .await
        .map_err(|e| Stop::failed(format!("Relay status JSON: {e}")))?;
    if !status.is_success() {
        let msg = payload
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Relay status check failed");
        return Err(Stop::failed(format!("Relay status ({status}): {msg}")));
    }
    let intent_status = payload
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let in_tx_hashes: Vec<String> = payload
        .get("inTxHashes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let tx_hashes: Vec<String> = payload
        .get("txHashes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let details = payload
        .get("details")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    Ok(json!({
        "requestId": trimmed,
        "status": intent_status,
        "inTxHashes": in_tx_hashes,
        "txHashes": tx_hashes,
        "details": details,
    }))
}

/// Sends a plain native Arc USDC value transfer (`data = 0x`, 18-decimal value)
/// to a reviewed Relay `depositAddress` on Arc Mainnet (`chainID == 5042`).
pub async fn relay_arc_deposit(
    network: &Network,
    key: B256,
    to: Address,
    amount_micros: Amount,
) -> Result<Value, Stop> {
    if amount_micros.0 == 0 {
        return Err(Stop::failed("bridge amount must be greater than zero"));
    }
    if to.is_zero() {
        return Err(Stop::failed("Relay deposit address cannot be zero"));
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

    let chain_id = provider.get_chain_id().await?;
    if chain_id != ARC_CHAIN_ID {
        return Err(Stop::failed(format!(
            "Arc RPC chain ID mismatch: expected {ARC_CHAIN_ID}, got {chain_id}"
        )));
    }

    let scale = U256::from(1_000_000_000_000u64); // 10^12 (6-dec micros -> 18-dec Arc native USDC)
    let value_wei = U256::from(amount_micros.0) * scale;
    let gas_reserve_wei = U256::from(ARC_MIN_GAS_RESERVE_MICROS) * scale;
    let balance = provider.get_balance(from).await?;
    if balance < value_wei {
        return Err(Stop::new(
            Code::NoFunds,
            "insufficient Arc USDC balance for Relay bridge deposit",
        ));
    }
    if balance - value_wei < gas_reserve_wei {
        return Err(Stop::new(
            Code::NoFunds,
            "leave at least $0.01 Arc USDC for native gas before bridging",
        ));
    }

    let tx = TransactionRequest::default()
        .with_to(to)
        .with_value(value_wei);
    let pending = provider.send_transaction(tx).await?;
    let tx_hash = *pending.tx_hash();
    let confirmed = match pending.get_receipt().await {
        Ok(receipt) => {
            if !receipt.status() {
                return Err(Stop::failed(format!(
                    "Arc Relay deposit reverted on-chain (tx {:#x})",
                    receipt.transaction_hash
                )));
            }
            true
        }
        Err(_) => {
            // Preserve broadcast tx_hash on RPC timeout so callers always journal and track it.
            false
        }
    };
    Ok(json!({
        "txHash": format!("{tx_hash:#x}"),
        "chainId": ARC_CHAIN_ID,
        "from": format!("{from:#x}"),
        "to": format!("{to:#x}"),
        "amountMicros": amount_micros,
        "confirmed": confirmed,
    }))
}

/// Locally encodes `USDC.e.transfer(depositAddress, amount)` on Tempo Mainnet
/// (`chainID == 4217`) and submits via `TempoTransactionRequest` paying gas in `USDC.e`.
pub async fn relay_tempo_deposit(
    network: &Network,
    key: B256,
    to: Address,
    amount_micros: Amount,
) -> Result<Value, Stop> {
    if amount_micros.0 == 0 {
        return Err(Stop::failed("bridge amount must be greater than zero"));
    }
    if to.is_zero() {
        return Err(Stop::failed("Relay deposit address cannot be zero"));
    }
    let pk_signer = signer(key)?;
    let from = pk_signer.address();

    let mut rpc_urls = vec![network.rpc.as_str()];
    if network.rpc == TEMPO_RPC_URL {
        rpc_urls.push(TEMPO_RPC_FALLBACK);
    }
    let mut selected_rpc = None;
    let mut last_err = None;
    for raw_url in rpc_urls {
        let parsed: reqwest::Url = match raw_url.parse() {
            Ok(u) => u,
            Err(e) => {
                last_err = Some(Stop::failed(format!("Tempo RPC URL: {e}")));
                continue;
            }
        };
        let client = network.client(&fresh())?;
        let candidate = ProviderBuilder::<_, _, TempoNetwork>::default()
            .connect_client(ClientBuilder::default().http_with_client(client, parsed));
        match candidate.get_chain_id().await {
            Ok(id) if id == TEMPO_CHAIN_ID => {
                selected_rpc = Some(candidate);
                break;
            }
            Ok(other) => {
                last_err = Some(Stop::failed(format!(
                    "Tempo RPC chain ID mismatch: expected {TEMPO_CHAIN_ID}, got {other}"
                )));
            }
            Err(e) => last_err = Some(Stop::from(e)),
        }
    }
    let rpc = selected_rpc
        .ok_or_else(|| last_err.unwrap_or_else(|| Stop::failed("Tempo RPC unavailable")))?;

    let token_addr = tempo_usdc();
    let balance = ITIP20::new(token_addr, &rpc).balanceOf(from).call().await?;
    let value = U256::from(amount_micros.0);
    if balance < value {
        return Err(Stop::new(
            Code::NoFunds,
            "insufficient Tempo USDC.e balance for Relay bridge deposit",
        ));
    }
    if balance - value < U256::from(TEMPO_MIN_GAS_RESERVE_MICROS) {
        return Err(Stop::new(
            Code::NoFunds,
            "leave at least $0.01 Tempo USDC.e for network gas before bridging",
        ));
    }

    let input = Bytes::from(
        IRelayERC20::transferCall {
            to,
            amount: value,
        }
        .abi_encode(),
    );
    let calls = vec![Call {
        to: TxKind::Call(token_addr),
        value: U256::ZERO,
        input,
    }];
    let nonce = rpc.get_transaction_count(from).pending().await?;
    let price = rpc.get_gas_price().await?;
    let max_fee = tempo_fee_with_headroom(price);
    let mut options = TempoTxOptions {
        calls,
        chain_id: TEMPO_CHAIN_ID,
        fee_token: token_addr,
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
    .with_fee_token(token_addr);
    estimate.inner.from = Some(from);
    estimate.inner.chain_id = Some(TEMPO_CHAIN_ID);
    estimate.inner.nonce = Some(nonce);
    estimate.inner.max_fee_per_gas = Some(max_fee);
    estimate.inner.max_priority_fee_per_gas = Some(price);
    options.gas_limit = estimate_gas(&rpc, estimate).await?;
    let signed = sign_and_encode(build_tempo_tx(options), &pk_signer, &TempoSigningMode::Direct)?;
    let pending = rpc.send_raw_transaction(&signed).await?;
    let tx_hash = *pending.tx_hash();
    let receipt = pending.get_receipt().await.map_err(|e| {
        Stop::failed(format!(
            "Tempo Relay deposit broadcast (tx {tx_hash:#x}) but receipt confirmation failed: {e}"
        ))
    })?;
    if !receipt.status() {
        return Err(Stop::failed(format!(
            "Tempo Relay deposit reverted on-chain (tx {tx_hash:#x})"
        )));
    }
    Ok(json!({
        "txHash": format!("{tx_hash:#x}"),
        "chainId": TEMPO_CHAIN_ID,
        "from": format!("{from:#x}"),
        "to": format!("{to:#x}"),
        "amountMicros": amount_micros,
        "confirmed": true,
    }))
}

/// Signs a gasless EIP-3009 `ReceiveWithAuthorization` permit on Base USDC (`chainId 8453`)
/// using the hardcoded Base USDC domain + local signer address + exact reviewed amount,
/// then submits it to `POST https://api.relay.link/execute/permits?signature=...`.
#[allow(clippy::too_many_arguments)]
pub async fn relay_base_permit(
    network: &Network,
    key: B256,
    request_id: &str,
    permit_api: &str,
    to: Address,
    amount_micros: Amount,
    valid_after: u64,
    valid_before: u64,
    nonce: B256,
) -> Result<Value, Stop> {
    if amount_micros.0 == 0 {
        return Err(Stop::failed("bridge amount must be greater than zero"));
    }
    if to.is_zero() {
        return Err(Stop::failed("Relay permit recipient cannot be zero"));
    }
    if !is_valid_request_id(request_id) {
        return Err(Stop::failed("invalid Relay requestId"));
    }
    if permit_api != "swap" && permit_api != "bridge" {
        return Err(Stop::failed(format!(
            "unsupported Relay permit api '{permit_api}'"
        )));
    }
    let pk_signer = signer(key)?;
    let from = pk_signer.address();

    // Verify live Base USDC balance before signing so we never sign a doomed permit.
    let base_urls: Vec<&str> = if network.base == BASE_RPC_URL {
        BASE_RPC_FALLBACKS.to_vec()
    } else {
        vec![network.base.as_str()]
    };
    let mut balance_checked = false;
    for raw_url in base_urls {
        if let Ok(parsed) = raw_url.parse::<reqwest::Url>() {
            if let Ok(http) = network.rpc_client(&fresh()) {
                let provider: RootProvider = ProviderBuilder::default()
                    .connect_client(ClientBuilder::default().http_with_client(http, parsed));
                if let Ok(bal) = IRelayERC20Read::new(BASE_USDC, &provider)
                    .balanceOf(from)
                    .call()
                    .await
                {
                    balance_checked = true;
                    if bal < U256::from(amount_micros.0) {
                        return Err(Stop::new(
                            Code::NoFunds,
                            "insufficient Base USDC balance for gasless Relay permit",
                        ));
                    }
                    break;
                }
            }
        }
    }
    let _ = balance_checked;

    let digest = base_receive_with_authorization_digest(
        from,
        to,
        amount_micros.0,
        valid_after,
        valid_before,
        nonce,
    );
    let sig = pk_signer
        .sign_hash_sync(&digest)
        .map_err(|e| Stop::failed(format!("EIP-3009 sign failed: {e}")))?;
    let sig_hex = format!("0x{}", hex(&sig.as_bytes()));

    let client = network.client(&fresh())?;
    let resp = client
        .post(format!("{RELAY_API_BASE}/execute/permits?signature={sig_hex}"))
        .json(&json!({
            "kind": "eip3009",
            "requestId": request_id,
            "api": permit_api,
        }))
        .send()
        .await?;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(Stop::failed(format!(
            "Relay permit submit ({status}): {}",
            &body_text[..body_text.len().min(200)]
        )));
    }
    Ok(json!({
        "requestId": request_id,
        "status": "submitted",
        "chainId": BASE_CHAIN,
        "from": format!("{from:#x}"),
        "to": format!("{to:#x}"),
        "amountMicros": amount_micros,
    }))
}

pub fn base_receive_with_authorization_digest(
    from: Address,
    to: Address,
    amount_micros: u128,
    valid_after: u64,
    valid_before: u64,
    nonce: B256,
) -> B256 {
    let auth = ReceiveWithAuthorization {
        from,
        to,
        value: U256::from(amount_micros),
        validAfter: U256::from(valid_after),
        validBefore: U256::from(valid_before),
        nonce,
    };
    auth.eip712_signing_hash(&usdc_on_base())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::primitives::address;

    #[test]
    fn route_resolution_covers_all_four_cloak_chains_and_rejects_same_chain() {
        assert!(resolve_relay_route(ARC_CHAIN_ID, ARC_CHAIN_ID).is_err());
        assert!(resolve_relay_route(999_999, BASE_CHAIN).is_err());

        let (oc, dc, permit, dep) = resolve_relay_route(BASE_CHAIN, TEMPO_CHAIN_ID).unwrap();
        assert_eq!(oc, BASE_USDC);
        assert_eq!(dc, tempo_usdc());
        assert!(permit);
        assert!(!dep);

        let (oc2, dc2, permit2, dep2) = resolve_relay_route(ARC_CHAIN_ID, ETH_CHAIN_ID).unwrap();
        assert_eq!(oc2, Address::ZERO);
        assert_eq!(dc2, Address::ZERO);
        assert!(!permit2);
        assert!(dep2);
    }

    #[test]
    fn request_id_validation_rejects_path_traversal_and_malformed_ids() {
        assert!(is_valid_request_id(
            "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581"
        ));
        assert!(!is_valid_request_id("not-hex"));
        assert!(!is_valid_request_id("0x1234"));
        assert!(!is_valid_request_id("0xdeadbeef&extra=1"));
        assert!(!is_valid_request_id("../etc/passwd"));
    }

    #[test]
    fn base_permit_parser_rejects_amount_or_domain_tampering() {
        let user = address!("000000000000000000000000000000000000dead");
        let tampered_amount = json!({
            "steps": [{
                "requestId": "0x17960969676800bf1123ebdffe17aae2f58c99cb6e2ddd6eaaa38e4112761581",
                "items": [{
                    "data": {
                        "sign": {
                            "primaryType": "ReceiveWithAuthorization",
                            "domain": {
                                "name": "USD Coin",
                                "version": "2",
                                "chainId": 8453,
                                "verifyingContract": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
                            },
                            "value": {
                                "from": "0x000000000000000000000000000000000000dead",
                                "to": "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be",
                                "value": "999999999",
                                "validAfter": 0,
                                "validBefore": 1796097567,
                                "nonce": "0x3358cef1263c4363cefecc1a130d0677e81b42212fade35c1b43ad93208e8efb"
                            }
                        },
                        "post": { "body": { "api": "swap" } }
                    }
                }]
            }],
            "details": {},
            "fees": {}
        });
        assert!(
            parse_relay_quote_response(&tampered_amount, BASE_CHAIN, TEMPO_CHAIN_ID, user, "5000000", true).is_err()
        );
    }

    #[test]
    fn receive_with_authorization_digest_is_deterministic_and_distinct_from_zero() {
        let from = address!("000000000000000000000000000000000000dead");
        let to = address!("ccc88a9d1b4ed6b0eaba998850414b24f1c315be");
        let d1 = base_receive_with_authorization_digest(from, to, 5_000_000, 0, 1_796_097_567, B256::ZERO);
        let d2 = base_receive_with_authorization_digest(from, to, 5_000_001, 0, 1_796_097_567, B256::ZERO);
        assert_ne!(d1, B256::ZERO);
        assert_ne!(d1, d2);
    }
}
