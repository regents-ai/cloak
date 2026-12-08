//! Gasless, unlinkable broadcasting (`public_broadcaster` and `relay_adapt_7702`),
//! Chainlink on-chain oracle fee sanity checks, and shared-nullifier double-payment
//! protection on alternate-broadcaster retries.

use std::time::Duration;

use alloy::{
    consensus::{SignableTransaction, TxEip7702},
    eips::{BlockId, eip2718::Encodable2718, eip7702::Authorization},
    primitives::{Address, B256, Bytes, U256, keccak256},
    providers::{DynProvider, Provider},
    rpc::types::TransactionRequest,
    signers::{SignerSync, local::PrivateKeySigner},
    sol,
    sol_types::{SolCall, SolValue},
};
use serde::{Deserialize, Serialize};

use crate::{
    chain::{self, QuorumRpc},
    chains, http,
    protocol::{BroadcasterSpec, Code, Failure, OracleSanity, RelayAdapt7702Spec},
};

/// Mainnet Chainlink AggregatorV3 feeds (Ethereum mainnet, chain ID 1).
pub const MAINNET_ETH_USD_FEED: Address = chains::MAINNET_ETH_USD_FEED;
pub const MAINNET_USDC_USD_FEED: Address = chains::MAINNET_USDC_USD_FEED;

/// Sepolia Chainlink ETH/USD feed (USDC treated as 1 USD peg on Sepolia testnet when no feed exists).
pub const SEPOLIA_ETH_USD_FEED: Address = chains::SEPOLIA_ETH_USD_FEED;

/// Maximum allowed Chainlink oracle age (seconds) before failing closed:
/// ETH/USD keeps a tight 1h (+5m slack) ceiling; USDC/USD matches Chainlink's 24h (+5m slack)
/// heartbeat on Ethereum, Arbitrum, Polygon, and Base so stablecoin feeds do not falsely trip.
const MAINNET_ETH_MAX_ORACLE_AGE_SECS: u64 = 3_900;
const MAINNET_USDC_MAX_ORACLE_AGE_SECS: u64 = 86_700;
const TESTNET_MAX_ORACLE_AGE_SECS: u64 = 86_400;

/// Maximum permitted broadcaster fee markup over Chainlink-computed fair gas cost (3.0x = 30,000 bps).
pub const MAX_ORACLE_MARKUP_BPS: u128 = 30_000;

/// Minimum allowed flat floor for tiny gas environments (0.25 USDC in 6-decimal base units).
const MIN_USDC_FEE_FLOOR: u128 = 250_000;
/// Minimum allowed flat floor in WETH/ETH (0.0002 ETH in wei).
const MIN_WETH_FEE_FLOOR: u128 = 200_000_000_000_000;

sol! {
    interface AggregatorV3Interface {
        function decimals() external view returns (uint8);
        function latestRoundData() external view returns (
            uint80 roundId,
            int256 answer,
            uint256 startedAt,
            uint256 updatedAt,
            uint80 answeredInRound
        );
    }

    interface RailgunNullifiers {
        function nullifiers(uint256 tree, bytes32 nullifier) external view returns (bool);
    }

    /// Minimal calldata shape for RelayAdapt7702 sponsored execution (coinbase fee cap bound
    /// via `adaptParams` inside the RAILGUN ZK proof).
    interface RelayAdapt7702 {
        function executeSponsored(
            bytes calldata railgunCalldata,
            uint256 maxCoinbaseTip,
            bytes32 adaptParams
        ) external;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct OracleFeeds {
    pub eth_usd: Option<Address>,
    pub usdc_usd: Option<Address>,
    pub eth_max_age_secs: u64,
    pub usdc_max_age_secs: u64,
}

impl OracleFeeds {
    pub fn for_chain(
        chain_id: u64,
        test_eth_usd: Option<Address>,
        test_usdc_usd: Option<Address>,
    ) -> Self {
        let (eth_usd, usdc_usd, eth_max_age_secs, usdc_max_age_secs) = match chain_id {
            1 => (Some(chains::MAINNET_ETH_USD_FEED), Some(chains::MAINNET_USDC_USD_FEED), MAINNET_ETH_MAX_ORACLE_AGE_SECS, MAINNET_USDC_MAX_ORACLE_AGE_SECS),
            42_161 => (Some(chains::ARBITRUM_ETH_USD_FEED), Some(chains::ARBITRUM_USDC_USD_FEED), MAINNET_ETH_MAX_ORACLE_AGE_SECS, MAINNET_USDC_MAX_ORACLE_AGE_SECS),
            137 => (Some(chains::POLYGON_ETH_USD_FEED), Some(chains::POLYGON_USDC_USD_FEED), MAINNET_ETH_MAX_ORACLE_AGE_SECS, MAINNET_USDC_MAX_ORACLE_AGE_SECS),
            8_453 => (Some(chains::BASE_ETH_USD_FEED), Some(chains::BASE_USDC_USD_FEED), MAINNET_ETH_MAX_ORACLE_AGE_SECS, MAINNET_USDC_MAX_ORACLE_AGE_SECS),
            11_155_111 => (Some(chains::SEPOLIA_ETH_USD_FEED), None, TESTNET_MAX_ORACLE_AGE_SECS, TESTNET_MAX_ORACLE_AGE_SECS),
            31_337 => (test_eth_usd, test_usdc_usd, TESTNET_MAX_ORACLE_AGE_SECS, TESTNET_MAX_ORACLE_AGE_SECS),
            _ => (None, None, MAINNET_ETH_MAX_ORACLE_AGE_SECS, MAINNET_USDC_MAX_ORACLE_AGE_SECS),
        };
        Self { eth_usd, usdc_usd, eth_max_age_secs, usdc_max_age_secs }
    }

    pub fn max_age_for_feed(&self, feed: Address) -> u64 {
        if self.usdc_usd == Some(feed) { self.usdc_max_age_secs } else { self.eth_max_age_secs }
    }
}

/// Verified reading from an on-chain Chainlink `AggregatorV3Interface` feed.
#[derive(Clone, Debug)]
pub struct ChainlinkReading {
    pub feed: Address,
    pub answer: U256,
    pub decimals: u8,
    pub updated_at: u64,
    pub round_id: u128,
}

pub fn validate_chainlink_freshness(updated_at: u64, block_timestamp: u64, max_age_secs: u64) -> Result<(), Failure> {
    if updated_at == 0 || block_timestamp.saturating_sub(updated_at) > max_age_secs {
        return Err(Failure::rejected("The on-chain price oracle data is stale.", "chainlink stale"));
    }
    if updated_at > block_timestamp.saturating_add(120) {
        return Err(Failure::rejected("The on-chain price oracle timestamp is in the future.", "chainlink skew"));
    }
    Ok(())
}

/// Reads a Chainlink `AggregatorV3Interface` price feed (across quorum RPCs when >= 2
/// endpoints are configured), verifying positivity, round completeness, future skew,
/// and staleness.
pub async fn read_chainlink_round(
    rpc: &QuorumRpc,
    feed: Address,
    block_timestamp: u64,
    max_age_secs: u64,
    block: BlockId,
) -> Result<ChainlinkReading, Failure> {
    let decimals = rpc
        .read_required(feed, AggregatorV3Interface::decimalsCall {}, block)
        .await?;
    let round = rpc
        .read_required(feed, AggregatorV3Interface::latestRoundDataCall {}, block)
        .await?;
    if round.answer.is_negative() || round.answer.is_zero() {
        return Err(Failure::rejected("The on-chain price oracle returned a non-positive price.", "chainlink answer"));
    }
    if round.answeredInRound < round.roundId {
        return Err(Failure::rejected("The on-chain price oracle round is incomplete.", "chainlink round"));
    }
    let updated_at: u64 = round.updatedAt.try_into().unwrap_or(0);
    validate_chainlink_freshness(updated_at, block_timestamp, max_age_secs)?;
    Ok(ChainlinkReading {
        feed,
        answer: round.answer.into_raw(),
        decimals,
        updated_at,
        round_id: round.roundId.try_into().unwrap_or(0),
    })
}

async fn read_chainlink_price(
    rpc: &QuorumRpc,
    feed: Address,
    block_timestamp: u64,
    max_age_secs: u64,
    block: BlockId,
) -> Result<(U256, u8), Failure> {
    let reading = read_chainlink_round(rpc, feed, block_timestamp, max_age_secs, block).await?;
    Ok((reading.answer, reading.decimals))
}

/// Verifies a broadcaster's quoted fee against BOTH the user's hard `max_fee_cap` AND
/// the Chainlink on-chain oracle's fair gas cost ceiling (`fair_gas * 3.0x`).
#[allow(clippy::too_many_arguments)]
pub async fn check_broadcaster_fee_sanity(
    rpc: &QuorumRpc,
    feeds: OracleFeeds,
    fee_token: Address,
    weth: Address,
    usdc: Address,
    gas_ceiling_wei: U256,
    fee_amount: u128,
    max_fee_cap: u128,
) -> Result<OracleSanity, Failure> {
    if fee_amount == 0 {
        return Err(Failure::invalid_request("Broadcaster fee must be greater than zero.", "broadcaster fee"));
    }
    if max_fee_cap == 0 || fee_amount > max_fee_cap {
        return Err(Failure::rejected("The broadcaster's fee exceeds your maximum fee cap.", "broadcaster fee cap"));
    }

    let block_num = rpc.block_number().await?;
    let block = BlockId::number(block_num);
    let block_ts = rpc.block_timestamp(block_num).await?;

    let (fair_fee_units, floor_units, source_label) = if fee_token == weth {
        (gas_ceiling_wei.try_into().unwrap_or(u128::MAX), MIN_WETH_FEE_FLOOR, "native-weth-1:1")
    } else if fee_token == usdc {
        let eth_feed = feeds.eth_usd.ok_or_else(|| {
            Failure::rejected("No on-chain Chainlink oracle is configured to verify broadcaster fees.", "chainlink missing")
        })?;
        let (eth_price, eth_dec) = read_chainlink_price(rpc, eth_feed, block_ts, feeds.eth_max_age_secs, block).await?;
        let (usdc_price, usdc_dec) = match feeds.usdc_usd {
            Some(usdc_feed) => read_chainlink_price(rpc, usdc_feed, block_ts, feeds.usdc_max_age_secs, block).await?,
            None => (U256::from(100_000_000u64), 8u8),
        };
        let num = gas_ceiling_wei
            .saturating_mul(eth_price)
            .saturating_mul(U256::from(10u64).pow(U256::from(6u8 + usdc_dec)));
        let den = U256::from(10u64)
            .pow(U256::from(18u8 + eth_dec))
            .saturating_mul(usdc_price);
        let fair_u256 = if den.is_zero() { U256::ZERO } else { (num + den - U256::from(1)) / den };
        (fair_u256.try_into().unwrap_or(u128::MAX), MIN_USDC_FEE_FLOOR, "chainlink-eth-usdc")
    } else {
        return Err(Failure::rejected("Gasless broadcaster fee verification currently supports USDC and WETH only.", "broadcaster fee token"));
    };

    let oracle_max = fair_fee_units
        .saturating_mul(MAX_ORACLE_MARKUP_BPS)
        .div_ceil(10_000)
        .max(floor_units);
    if fee_amount > oracle_max {
        return Err(Failure::rejected("The broadcaster's fee is abusively high compared to on-chain gas prices.", "chainlink sanity"));
    }

    Ok(OracleSanity {
        source: source_label.to_owned(),
        fair_gas_fee: fair_fee_units.to_string(),
        max_allowed_fee: oracle_max.to_string(),
        verified: true,
    })
}

/// Checks on-chain whether ANY of `nullifiers` in `tree` has already been spent on the
/// RAILGUN Smart Wallet contract. Used before alternate-broadcaster retries to guarantee
/// zero double-payment.
pub async fn any_nullifier_spent_on_chain(
    provider: &DynProvider,
    pool: Address,
    tree: u32,
    nullifiers: &[B256],
) -> Result<bool, Failure> {
    let at = BlockId::latest();
    for &nf in nullifiers {
        let spent = chain::read_required(
            provider,
            pool,
            RailgunNullifiers::nullifiersCall {
                tree: U256::from(tree),
                nullifier: nf,
            },
            at,
        )
        .await?;
        if spent {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Verifies that a retry's committed input nullifiers intersect the previous in-flight
/// broadcast's nullifiers so RAILGUN's on-chain nullifier set enforces mutual exclusion
/// (at most ONE of the two proofs can ever be mined).
pub fn require_shared_nullifier(previous: &[String], candidate: &[String]) -> Result<(), Failure> {
    if !candidate.iter().any(|nf| previous.contains(nf)) {
        return Err(Failure::rejected(
            "Cannot retry through an alternate broadcaster without sharing an input note with the pending broadcast.",
            "shared nullifier",
        ));
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BroadcasterSubmitRequest {
    chain_id: u64,
    to: String,
    data: String,
    broadcaster_address: String,
    fee_token: String,
    fee_amount: String,
    max_fee_cap: String,
    nullifiers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BroadcasterSubmitResponse {
    tx_hash: String,
}

/// Submits a proved `RailgunSmartWallet.transact` payload to a pinned Public Broadcaster
/// over an isolated Tor circuit (`scope = "broadcast"`), returning the broadcast tx hash.
pub async fn submit_to_broadcaster(
    spec: &BroadcasterSpec,
    chain_id: u64,
    pool: Address,
    tx: &TransactionRequest,
    nullifiers: &[String],
) -> Result<B256, Failure> {
    let calldata = tx
        .input
        .input()
        .ok_or_else(|| Failure::internal("broadcaster calldata"))?;
    let payload = BroadcasterSubmitRequest {
        chain_id,
        to: pool.to_checksum(None),
        data: format!("0x{}", hex::encode(calldata)),
        broadcaster_address: spec.railgun_address.clone(),
        fee_token: spec.fee_token.clone(),
        fee_amount: spec.fee_amount.clone(),
        max_fee_cap: spec.max_fee_cap.clone(),
        nullifiers: nullifiers.to_vec(),
    };
    let resp = http::build_client("broadcast", Duration::from_secs(60))?
        .post(&spec.url)
        .json(&payload)
        .send()
        .await
        .map_err(|_| {
            Failure::new(
                Code::Network,
                "The broadcaster could not be reached. Sync or retry with an alternate broadcaster.",
                "broadcaster submit",
            )
        })?;
    let status = resp.status();
    if !status.is_success() {
        let detail = resp.text().await.unwrap_or_default();
        eprintln!("cloak-wallet: broadcaster HTTP {status}: {}", detail.chars().take(200).collect::<String>());
        return Err(if status.is_server_error() {
            Failure::new(Code::Network, "The broadcaster encountered a server error. Sync or retry with an alternate broadcaster.", "broadcaster 5xx")
        } else {
            Failure::rejected("The broadcaster refused the transaction.", "broadcaster status")
        });
    }
    let body: BroadcasterSubmitResponse = resp
        .json()
        .await
        .map_err(|_| Failure::new(Code::Network, "The broadcaster returned an unreadable answer.", "broadcaster decode"))?;
    body.tx_hash
        .parse::<B256>()
        .map_err(|_| Failure::new(Code::Network, "The broadcaster returned an invalid transaction hash.", "broadcaster txHash"))
}

/// Deterministically binds the RelayAdapt7702 coinbase tip ceiling, gas price ceiling,
/// and ephemeral EOA into the 32-byte RAILGUN `adaptParams` commitment inside the ZK proof.
pub fn compute_7702_adapt_params(
    max_coinbase_tip: u128,
    max_fee_per_gas: u128,
    ephemeral_eoa: Address,
) -> [u8; 32] {
    let encoded = (
        U256::from(max_coinbase_tip),
        U256::from(max_fee_per_gas),
        ephemeral_eoa,
    )
        .abi_encode();
    keccak256(encoded).into()
}

/// Builds and signs a genuine EIP-7702 Type-4 sponsored self-broadcast transaction from a
/// brand-new, zero-ETH ephemeral EOA (zero on-chain link to the user's wallet EOA).
#[allow(clippy::too_many_arguments)]
pub fn build_signed_eip7702_tx(
    chain_id: u64,
    relay_adapt_7702: Address,
    railgun_calldata: &[u8],
    max_coinbase_tip: u128,
    adapt_params: [u8; 32],
    gas_limit: u64,
    max_fee_per_gas: u128,
    max_priority_fee_per_gas: u128,
    ephemeral: &PrivateKeySigner,
) -> Result<(B256, Bytes), Failure> {
    // EIP-7702 increments `tx.sender`'s nonce (0 -> 1) BEFORE validating authorization_list
    // entries, so self-delegation from a fresh nonce-0 ephemeral EOA MUST sign nonce = 1.
    let auth = Authorization {
        chain_id: U256::from(chain_id),
        address: relay_adapt_7702,
        nonce: 1,
    };
    let auth_sig = ephemeral
        .sign_hash_sync(&auth.signature_hash())
        .map_err(|_| Failure::internal("eip7702 auth sign"))?;
    let signed_auth = auth.into_signed(auth_sig);

    let wrapped_input = RelayAdapt7702::executeSponsoredCall {
        railgunCalldata: Bytes::copy_from_slice(railgun_calldata),
        maxCoinbaseTip: U256::from(max_coinbase_tip),
        adaptParams: B256::from(adapt_params),
    }
    .abi_encode();

    // When gas is paid inside `executeSponsored` via coinbase tip (`max_coinbase_tip > 0`),
    // a zero-ETH ephemeral EOA must set outer gas fees to 0 so EVM upfront balance checks pass
    // (the block builder collects its fee from the coinbase tip).
    let (outer_max_fee, outer_priority_fee) = if max_coinbase_tip > 0 {
        (0, 0)
    } else {
        (max_fee_per_gas, max_priority_fee_per_gas)
    };

    let tx = TxEip7702 {
        chain_id,
        nonce: 0,
        gas_limit,
        max_fee_per_gas: outer_max_fee,
        max_priority_fee_per_gas: outer_priority_fee,
        // Type-4 self-call to the delegated ephemeral EOA executing RelayAdapt7702 code.
        to: ephemeral.address(),
        value: U256::ZERO,
        access_list: Default::default(),
        authorization_list: vec![signed_auth],
        input: Bytes::from(wrapped_input),
    };
    let tx_sig = ephemeral
        .sign_hash_sync(&tx.signature_hash())
        .map_err(|_| Failure::internal("eip7702 tx sign"))?;
    let signed = tx.into_signed(tx_sig);
    let tx_hash = *signed.hash();
    let mut raw = Vec::new();
    signed.encode_2718(&mut raw);
    Ok((tx_hash, Bytes::from(raw)))
}

/// EIP-7702 delegation designator prefix (`0xef0100 || 20-byte-delegate-address`).
pub const EIP7702_DESIGNATOR_PREFIX: [u8; 3] = [0xef, 0x01, 0x00];

/// Result of inspecting an account's on-chain bytecode before signing an EIP-7702 delegation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eip7702DelegationState {
    CleanEoa,
    AlreadyDelegatedToExpected,
}

/// Inspects an account's bytecode against EIP-7702 delegation safety invariants:
/// - Empty bytecode -> safe clean EOA.
/// - `0xef0100 || expected_delegate` -> already delegated to the expected contract.
/// - `0xef0100 || other_delegate` -> fails closed (`eip7702 delegation_collision`).
/// - Any other non-empty bytecode -> fails closed (`eip7702 non_eoa_code`).
pub fn inspect_eip7702_code(
    code: &[u8],
    expected_delegate: Address,
) -> Result<Eip7702DelegationState, Failure> {
    if code.is_empty() {
        return Ok(Eip7702DelegationState::CleanEoa);
    }
    if code.len() == 23 && code[..3] == EIP7702_DESIGNATOR_PREFIX {
        let current = Address::from_slice(&code[3..23]);
        if current == expected_delegate {
            return Ok(Eip7702DelegationState::AlreadyDelegatedToExpected);
        }
        return Err(Failure::rejected(
            "This account is already delegated via EIP-7702 to a different contract. Revoke the existing delegation first.",
            "eip7702 delegation_collision",
        ));
    }
    Err(Failure::rejected(
        "Target account holds non-EOA contract bytecode and cannot be delegated via EIP-7702.",
        "eip7702 non_eoa_code",
    ))
}

/// Quorum-checks BOTH that `expected_delegate` has deployed on-chain bytecode AND that
/// `account` does not collide with an existing foreign EIP-7702 delegation or contract code.
pub async fn assert_safe_eip7702_delegation_target(
    rpc: &QuorumRpc,
    account: Address,
    expected_delegate: Address,
) -> Result<Eip7702DelegationState, Failure> {
    if expected_delegate == Address::ZERO {
        return Err(Failure::rejected(
            "EIP-7702 delegate contract cannot be the zero address.",
            "eip7702 zero_delegate",
        ));
    }
    let at = BlockId::latest();
    let delegate_code = rpc.code_at(expected_delegate, at).await?;
    if delegate_code.is_empty() {
        return Err(Failure::rejected(
            "The configured EIP-7702 delegate contract has no deployed bytecode on-chain.",
            "eip7702 empty_delegate_code",
        ));
    }
    let account_code = rpc.code_at(account, at).await?;
    inspect_eip7702_code(&account_code, expected_delegate)
}

/// Builds and signs a post-use EIP-7702 Type-4 revocation transaction that clears an EOA's
/// `0xef0100...` delegation designator by authorizing `Address::ZERO`.
/// Because the EOA sends the transaction to itself, the authorization nonce is `account_nonce + 1`.
pub fn build_signed_eip7702_revocation_tx(
    chain_id: u64,
    account_nonce: u64,
    gas_limit: u64,
    max_fee_per_gas: u128,
    max_priority_fee_per_gas: u128,
    signer: &PrivateKeySigner,
) -> Result<(B256, Bytes), Failure> {
    let auth_nonce = account_nonce.checked_add(1).ok_or_else(|| {
        Failure::rejected("Account nonce overflow while building EIP-7702 revocation.", "eip7702 revoke_nonce")
    })?;
    let auth = Authorization {
        chain_id: U256::from(chain_id),
        address: Address::ZERO,
        nonce: auth_nonce,
    };
    let auth_sig = signer
        .sign_hash_sync(&auth.signature_hash())
        .map_err(|_| Failure::internal("eip7702 revoke auth sign"))?;
    let signed_auth = auth.into_signed(auth_sig);

    let tx = TxEip7702 {
        chain_id,
        nonce: account_nonce,
        gas_limit,
        max_fee_per_gas,
        max_priority_fee_per_gas,
        to: signer.address(),
        value: U256::ZERO,
        access_list: Default::default(),
        authorization_list: vec![signed_auth],
        input: Bytes::new(),
    };
    let tx_sig = signer
        .sign_hash_sync(&tx.signature_hash())
        .map_err(|_| Failure::internal("eip7702 revoke tx sign"))?;
    let signed = tx.into_signed(tx_sig);
    let tx_hash = *signed.hash();
    let mut raw = Vec::new();
    signed.encode_2718(&mut raw);
    Ok((tx_hash, Bytes::from(raw)))
}

/// Submits a signed EIP-7702 Type-4 sponsored transaction to the configured block-builder
/// JSON-RPC endpoint (`eth_sendRawTransaction`) over an isolated Tor circuit, verifying
/// that the returned hash matches the locally computed, pre-persisted `expected_tx_hash`.
pub async fn submit_eip7702_to_builder(
    spec: &RelayAdapt7702Spec,
    expected_tx_hash: B256,
    raw_tx: &Bytes,
) -> Result<B256, Failure> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_sendRawTransaction",
        "params": [format!("0x{}", hex::encode(raw_tx))],
    });
    let resp = http::build_client("broadcast-7702", Duration::from_secs(60))?
        .post(&spec.builder_rpc)
        .json(&body)
        .send()
        .await
        .map_err(|_| Failure::new(Code::Network, "The block builder could not be reached. Sync to see whether anything was sent.", "eip7702 builder"))?;
    if !resp.status().is_success() {
        return Err(Failure::rejected("The block builder refused the EIP-7702 transaction.", "eip7702 builder status"));
    }
    let val: serde_json::Value = resp
        .json()
        .await
        .map_err(|_| Failure::new(Code::Network, "The block builder returned an unreadable answer.", "eip7702 decode"))?;
    if val.get("error").is_some() {
        return Err(Failure::rejected("The block builder refused the EIP-7702 transaction.", "eip7702 rpc error"));
    }
    let returned = val
        .get("result")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Failure::new(Code::Network, "The block builder returned no transaction hash.", "eip7702 txHash"))?
        .parse::<B256>()
        .map_err(|_| Failure::new(Code::Network, "The block builder returned an invalid transaction hash.", "eip7702 txHash parse"))?;
    if returned != expected_tx_hash {
        return Err(Failure::new(
            Code::Network,
            "The block builder returned a transaction hash that disagrees with the signed EIP-7702 transaction. Sync before retrying.",
            "eip7702 hash_mismatch",
        ));
    }
    Ok(returned)
}

/// Waits for a gasless transaction hash to be mined on `QuorumRpc` (enforcing multi-RPC
/// quorum receipt agreement when >= 2 endpoints exist) and cross-verifies against an
/// optional secondary RPC endpoint so a compromised builder/RPC cannot spoof receipts.
pub async fn confirm_dual_receipt(
    rpc: &QuorumRpc,
    secondary_rpc_url: Option<&str>,
    tx_hash: B256,
) -> Result<B256, Failure> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let (status_ok, primary_block_hash) = loop {
        if let Ok(Some(receipt)) = rpc.transaction_receipt(tx_hash).await {
            break (receipt.status(), receipt.block_hash);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Failure::new(
                Code::Network,
                "The transaction was sent, but its confirmation could not be read. Sync to see the result.",
                "gasless receipt timeout",
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    if !status_ok {
        return Err(Failure::new(Code::Reverted, "The transaction failed on the network.", "gasless receipt"));
    }
    if let Some(sec_url) = secondary_rpc_url.map(str::trim).filter(|s| !s.is_empty()) {
        verify_secondary_receipt(sec_url, tx_hash, primary_block_hash).await?;
    }
    Ok(tx_hash)
}

async fn verify_secondary_receipt(
    secondary_rpc_url: &str,
    tx_hash: B256,
    expected_block_hash: Option<B256>,
) -> Result<(), Failure> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_getTransactionReceipt",
        "params": [format!("{tx_hash:#x}")],
    });
    let client = http::build_client("receipt-verify", Duration::from_secs(20))?;
    let resp = client.post(secondary_rpc_url).json(&body).send().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "Secondary RPC could not be reached to cross-verify the transaction receipt.",
            "dual_receipt unreachable",
        )
    })?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Network,
            "Secondary RPC returned an HTTP error during receipt cross-verification.",
            "dual_receipt http_status",
        ));
    }
    let val = resp.json::<serde_json::Value>().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "Secondary RPC returned an unreadable receipt response.",
            "dual_receipt decode",
        )
    })?;
    if val.get("error").is_some_and(|e| !e.is_null()) {
        return Err(Failure::new(
            Code::Network,
            "Secondary RPC returned an RPC error during receipt cross-verification.",
            "dual_receipt rpc_error",
        ));
    }
    let result = val.get("result").filter(|v| !v.is_null()).ok_or_else(|| {
        Failure::new(
            Code::Network,
            "Secondary RPC did not return a receipt for the transaction.",
            "dual_receipt missing_receipt",
        )
    })?;
    let status_hex = result.get("status").and_then(|v| v.as_str()).ok_or_else(|| {
        Failure::new(
            Code::Network,
            "Secondary RPC receipt is missing execution status.",
            "dual_receipt missing_status",
        )
    })?;
    if !status_hex.eq_ignore_ascii_case("0x1") {
        return Err(Failure::new(
            Code::Reverted,
            "Secondary RPC reported that the transaction reverted.",
            "dual_receipt status_mismatch",
        ));
    }
    if let Some(expected_bh) = expected_block_hash {
        let sec_bh_str = result.get("blockHash").and_then(|v| v.as_str()).ok_or_else(|| {
            Failure::new(
                Code::Network,
                "Secondary RPC receipt is missing blockHash.",
                "dual_receipt missing_block_hash",
            )
        })?;
        let sec_bh = sec_bh_str.parse::<B256>().map_err(|_| {
            Failure::new(
                Code::Network,
                "Secondary RPC returned an invalid receipt block hash.",
                "dual_receipt block_hash_parse",
            )
        })?;
        if sec_bh != expected_bh {
            return Err(Failure::new(
                Code::Network,
                "Primary and secondary RPC endpoints disagreed on the transaction receipt block hash.",
                "dual_receipt block_hash_mismatch",
            ));
        }
    }
    Ok(())
}

/// Waits for a gasless transaction hash (submitted by a broadcaster or block builder)
/// to be mined and asserts `receipt.status() == true`.
pub async fn confirm_by_hash(provider: &DynProvider, tx_hash: B256) -> Result<B256, Failure> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    loop {
        if let Ok(Some(receipt)) = provider.get_transaction_receipt(tx_hash).await {
            return if receipt.status() {
                Ok(tx_hash)
            } else {
                Err(Failure::new(Code::Reverted, "The transaction failed on the network.", "gasless receipt"))
            };
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Failure::new(
                Code::Network,
                "The transaction was sent, but its confirmation could not be read. Sync to see the result.",
                "gasless receipt timeout",
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::primitives::address;

    #[test]
    fn shared_nullifier_guard_blocks_disjoint_retries() {
        let prev = vec!["0x1111".to_owned(), "0x2222".to_owned()];
        let disjoint = vec!["0x3333".to_owned()];
        let overlapping = vec!["0x2222".to_owned(), "0x4444".to_owned()];
        assert!(require_shared_nullifier(&prev, &disjoint).is_err());
        assert!(require_shared_nullifier(&prev, &overlapping).is_ok());
    }

    #[test]
    fn builds_and_signs_eip7702_type4_tx_from_zero_eth_ephemeral_eoa() {
        use alloy::consensus::{Transaction, TxEnvelope};
        use alloy::eips::eip2718::Decodable2718;

        let ephemeral = PrivateKeySigner::random();
        let adapt_contract = address!("0xAc9f360Ae85469B27aEDdEaFC579Ef2d052aD405");
        let params =
            compute_7702_adapt_params(5_000_000_000_000_000, 30_000_000_000, ephemeral.address());
        let (tx_hash, raw) = build_signed_eip7702_tx(
            1,
            adapt_contract,
            &[0xde, 0xad, 0xbe, 0xef],
            5_000_000_000_000_000,
            params,
            500_000,
            30_000_000_000,
            1_000_000_000,
            &ephemeral,
        )
        .expect("EIP-7702 Type-4 transaction signs cleanly");
        assert_eq!(
            raw[0], 0x04,
            "EIP-7702 typed transaction envelope must start with 0x04"
        );
        assert_ne!(tx_hash, B256::ZERO);

        let mut slice = raw.as_ref();
        let decoded = TxEnvelope::decode_2718(&mut slice).expect("valid EIP-2718 Type-4 tx");
        assert_eq!(decoded.nonce(), 0);
        assert_eq!(
            decoded.max_fee_per_gas(),
            0,
            "sponsored zero-ETH Type-4 tx must set outer max_fee_per_gas = 0"
        );
        assert_eq!(
            decoded.max_priority_fee_per_gas(),
            Some(0),
            "sponsored zero-ETH Type-4 tx must set outer max_priority_fee_per_gas = 0"
        );
        let auths = decoded
            .authorization_list()
            .expect("Type-4 tx must carry authorization_list");
        assert_eq!(auths.len(), 1);
        assert_eq!(
            auths[0].nonce, 1,
            "self-delegating EIP-7702 authorization from nonce-0 EOA must sign nonce = 1"
        );
    }

    #[test]
    fn eip7702_collision_guard_blocks_foreign_delegation_and_non_eoa_bytecode() {
        let expected = address!("0xAc9f360Ae85469B27aEDdEaFC579Ef2d052aD405");
        let foreign = address!("0x1111111111111111111111111111111111111111");

        assert_eq!(
            inspect_eip7702_code(&[], expected).unwrap(),
            Eip7702DelegationState::CleanEoa
        );

        let mut same_designator = Vec::with_capacity(23);
        same_designator.extend_from_slice(&EIP7702_DESIGNATOR_PREFIX);
        same_designator.extend_from_slice(expected.as_slice());
        assert_eq!(
            inspect_eip7702_code(&same_designator, expected).unwrap(),
            Eip7702DelegationState::AlreadyDelegatedToExpected
        );

        let mut foreign_designator = Vec::with_capacity(23);
        foreign_designator.extend_from_slice(&EIP7702_DESIGNATOR_PREFIX);
        foreign_designator.extend_from_slice(foreign.as_slice());
        assert_eq!(
            inspect_eip7702_code(&foreign_designator, expected)
                .unwrap_err()
                .place,
            "eip7702 delegation_collision"
        );

        let contract_code = [0x60u8, 0x80, 0x60, 0x40, 0x52];
        assert_eq!(
            inspect_eip7702_code(&contract_code, expected)
                .unwrap_err()
                .place,
            "eip7702 non_eoa_code"
        );
    }

    #[test]
    fn builds_and_signs_eip7702_revocation_to_zero_address() {
        use alloy::consensus::{Transaction, TxEnvelope};
        use alloy::eips::eip2718::Decodable2718;

        let signer = PrivateKeySigner::random();
        let (tx_hash, raw) = build_signed_eip7702_revocation_tx(
            1,
            7,
            60_000,
            25_000_000_000,
            1_000_000_000,
            &signer,
        )
        .expect("revocation tx signs cleanly");
        assert_eq!(raw[0], 0x04);
        assert_ne!(tx_hash, B256::ZERO);

        let mut slice = raw.as_ref();
        let decoded = TxEnvelope::decode_2718(&mut slice).expect("valid EIP-2718 Type-4 tx");
        assert_eq!(decoded.nonce(), 7);
        let auths = decoded.authorization_list().expect("authorization_list");
        assert_eq!(auths.len(), 1);
        assert_eq!(
            auths[0].address,
            Address::ZERO,
            "EIP-7702 revocation must authorize Address::ZERO"
        );
        assert_eq!(
            auths[0].nonce, 8,
            "self-revocation authorization nonce must be account_nonce + 1"
        );
    }

    #[tokio::test]
    async fn submit_eip7702_fails_closed_on_builder_hash_mismatch() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake_hash = B256::repeat_byte(0x99);
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = format!(
                r#"{{"jsonrpc":"2.0","id":1,"result":"{fake_hash:#x}"}}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let spec = RelayAdapt7702Spec {
            contract: format!("{:#x}", address!("0xAc9f360Ae85469B27aEDdEaFC579Ef2d052aD405")),
            builder_rpc: format!("http://127.0.0.1:{port}"),
            max_coinbase_tip: "5000000000000000".to_owned(),
        };
        let expected = B256::repeat_byte(0x11);
        let err = submit_eip7702_to_builder(&spec, expected, &Bytes::from_static(&[0x04, 0x01]))
            .await
            .unwrap_err();
        assert_eq!(err.place, "eip7702 hash_mismatch");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn verify_secondary_receipt_fails_closed_on_errors_and_accepts_match() {
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        let (tx_hash, bh, other) = (B256::repeat_byte(0xaa), B256::repeat_byte(0xbb), B256::repeat_byte(0xcc));
        assert_eq!(verify_secondary_receipt("http://127.0.0.1:1", tx_hash, Some(bh)).await.unwrap_err().place, "dual_receipt unreachable");
        async fn run_one(status_line: &'static str, body: String) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096]; let _ = sock.read(&mut buf).await;
                let resp = format!("HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            });
            format!("http://127.0.0.1:{port}")
        }
        assert_eq!(verify_secondary_receipt(&run_one("500 Internal Server Error", "{}".into()).await, tx_hash, Some(bh)).await.unwrap_err().place, "dual_receipt http_status");
        assert_eq!(verify_secondary_receipt(&run_one("200 OK", r#"{"jsonrpc":"2.0","id":1,"result":null}"#.into()).await, tx_hash, Some(bh)).await.unwrap_err().place, "dual_receipt missing_receipt");
        assert_eq!(verify_secondary_receipt(&run_one("200 OK", format!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"blockHash":"{bh:#x}"}}}}"#)).await, tx_hash, Some(bh)).await.unwrap_err().place, "dual_receipt missing_status");
        assert_eq!(verify_secondary_receipt(&run_one("200 OK", format!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"status":"0x1","blockHash":"{other:#x}"}}}}"#)).await, tx_hash, Some(bh)).await.unwrap_err().place, "dual_receipt block_hash_mismatch");
        verify_secondary_receipt(&run_one("200 OK", format!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"status":"0x1","blockHash":"{bh:#x}"}}}}"#)).await, tx_hash, Some(bh)).await.unwrap();
    }

    #[test]
    fn per_feed_oracle_heartbeats_reject_stale_eth_and_accept_24h_usdc() {
        let now = 1_796_700_000u64;
        for chain_id in [1u64, 42_161, 137, 8_453] {
            let feeds = OracleFeeds::for_chain(chain_id, None, None);
            assert_eq!(feeds.eth_max_age_secs, 3_900);
            assert_eq!(feeds.usdc_max_age_secs, 86_700);
            assert_eq!(feeds.max_age_for_feed(feeds.eth_usd.unwrap()), 3_900);
            assert_eq!(feeds.max_age_for_feed(feeds.usdc_usd.unwrap()), 86_700);
            // Stale ETH/USD (4,951s or 3,901s) MUST still fail closed.
            assert_eq!(validate_chainlink_freshness(now - 3_901, now, feeds.eth_max_age_secs).unwrap_err().place, "chainlink stale");
            assert_eq!(validate_chainlink_freshness(now - 4_951, now, feeds.eth_max_age_secs).unwrap_err().place, "chainlink stale");
            // Live Mainnet (4,951s) and Base (48,168s) USDC/USD readings pass under 24h + 5m slack.
            assert!(validate_chainlink_freshness(now - 4_951, now, feeds.usdc_max_age_secs).is_ok());
            assert!(validate_chainlink_freshness(now - 48_168, now, feeds.usdc_max_age_secs).is_ok());
            // Stale USDC/USD (> 86,700s) and future skew (> +120s) still fail closed.
            assert_eq!(validate_chainlink_freshness(now - 86_701, now, feeds.usdc_max_age_secs).unwrap_err().place, "chainlink stale");
            assert_eq!(validate_chainlink_freshness(now + 121, now, feeds.usdc_max_age_secs).unwrap_err().place, "chainlink skew");
        }
    }
}
