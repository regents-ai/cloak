//! Gasless, unlinkable broadcasting (`public_broadcaster` and `relay_adapt_7702`),
//! Chainlink on-chain oracle fee sanity checks, and shared-nullifier double-payment
//! protection on alternate-broadcaster retries.

use std::time::Duration;

use alloy::{
    consensus::{SignableTransaction, TxEip7702},
    eips::{BlockId, eip2718::Encodable2718, eip7702::Authorization},
    primitives::{Address, B256, Bytes, TxKind, U256, keccak256},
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

/// Maximum allowed Chainlink oracle age (seconds) before failing closed.
const MAINNET_MAX_ORACLE_AGE_SECS: u64 = 3_600;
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
    pub max_age_secs: u64,
}

impl OracleFeeds {
    pub fn for_chain(
        chain_id: u64,
        test_eth_usd: Option<Address>,
        test_usdc_usd: Option<Address>,
    ) -> Self {
        match chain_id {
            1 => Self {
                eth_usd: Some(chains::MAINNET_ETH_USD_FEED),
                usdc_usd: Some(chains::MAINNET_USDC_USD_FEED),
                max_age_secs: MAINNET_MAX_ORACLE_AGE_SECS,
            },
            42_161 => Self {
                eth_usd: Some(chains::ARBITRUM_ETH_USD_FEED),
                usdc_usd: Some(chains::ARBITRUM_USDC_USD_FEED),
                max_age_secs: MAINNET_MAX_ORACLE_AGE_SECS,
            },
            137 => Self {
                eth_usd: Some(chains::POLYGON_ETH_USD_FEED),
                usdc_usd: Some(chains::POLYGON_USDC_USD_FEED),
                max_age_secs: MAINNET_MAX_ORACLE_AGE_SECS,
            },
            8_453 => Self {
                eth_usd: Some(chains::BASE_ETH_USD_FEED),
                usdc_usd: Some(chains::BASE_USDC_USD_FEED),
                max_age_secs: MAINNET_MAX_ORACLE_AGE_SECS,
            },
            11_155_111 => Self {
                eth_usd: Some(chains::SEPOLIA_ETH_USD_FEED),
                usdc_usd: None,
                max_age_secs: TESTNET_MAX_ORACLE_AGE_SECS,
            },
            31_337 => Self {
                eth_usd: test_eth_usd,
                usdc_usd: test_usdc_usd,
                max_age_secs: TESTNET_MAX_ORACLE_AGE_SECS,
            },
            _ => Self {
                eth_usd: None,
                usdc_usd: None,
                max_age_secs: MAINNET_MAX_ORACLE_AGE_SECS,
            },
        }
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
        return Err(Failure::new(
            Code::Rejected,
            "The on-chain price oracle returned a non-positive price.",
            "chainlink answer",
        ));
    }
    if round.answeredInRound < round.roundId {
        return Err(Failure::new(
            Code::Rejected,
            "The on-chain price oracle round is incomplete.",
            "chainlink round",
        ));
    }
    let updated_at: u64 = round.updatedAt.try_into().unwrap_or(0);
    if updated_at == 0 || block_timestamp.saturating_sub(updated_at) > max_age_secs {
        return Err(Failure::new(
            Code::Rejected,
            "The on-chain price oracle data is stale.",
            "chainlink stale",
        ));
    }
    if updated_at > block_timestamp.saturating_add(120) {
        return Err(Failure::new(
            Code::Rejected,
            "The on-chain price oracle timestamp is in the future.",
            "chainlink skew",
        ));
    }
    let round_id: u128 = round.roundId.try_into().unwrap_or(0);
    Ok(ChainlinkReading {
        feed,
        answer: round.answer.into_raw(),
        decimals,
        updated_at,
        round_id,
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
        return Err(Failure::invalid_request(
            "Broadcaster fee must be greater than zero.",
            "broadcaster fee",
        ));
    }
    if max_fee_cap == 0 || fee_amount > max_fee_cap {
        return Err(Failure::new(
            Code::Rejected,
            "The broadcaster's fee exceeds your maximum fee cap.",
            "broadcaster fee cap",
        ));
    }

    let block_num = rpc.block_number().await?;
    let block = BlockId::number(block_num);
    let block_ts = rpc.block_timestamp(block_num).await?;

    let (fair_fee_units, floor_units, source_label) = if fee_token == weth {
        let fair: u128 = gas_ceiling_wei.try_into().unwrap_or(u128::MAX);
        (fair, MIN_WETH_FEE_FLOOR, "native-weth-1:1")
    } else if fee_token == usdc {
        let Some(eth_feed) = feeds.eth_usd else {
            return Err(Failure::new(
                Code::Rejected,
                "No on-chain Chainlink oracle is configured to verify broadcaster fees.",
                "chainlink missing",
            ));
        };
        let (eth_price, eth_dec) =
            read_chainlink_price(rpc, eth_feed, block_ts, feeds.max_age_secs, block).await?;
        let (usdc_price, usdc_dec) = match feeds.usdc_usd {
            Some(usdc_feed) => {
                read_chainlink_price(rpc, usdc_feed, block_ts, feeds.max_age_secs, block).await?
            }
            None => (U256::from(100_000_000u64), 8u8),
        };
        // fair_usdc_6dec = ceil(gas_ceiling_wei * eth_price * 10^(6 + usdc_dec) / (10^(18 + eth_dec) * usdc_price))
        let num = gas_ceiling_wei
            .saturating_mul(eth_price)
            .saturating_mul(U256::from(10u64).pow(U256::from(6u8 + usdc_dec)));
        let den = U256::from(10u64)
            .pow(U256::from(18u8 + eth_dec))
            .saturating_mul(usdc_price);
        let fair_u256 = if den.is_zero() {
            U256::ZERO
        } else {
            (num + den - U256::from(1)) / den
        };
        let fair: u128 = fair_u256.try_into().unwrap_or(u128::MAX);
        (fair, MIN_USDC_FEE_FLOOR, "chainlink-eth-usdc")
    } else {
        return Err(Failure::new(
            Code::Rejected,
            "Gasless broadcaster fee verification currently supports USDC and WETH only.",
            "broadcaster fee token",
        ));
    };

    let oracle_max = fair_fee_units
        .saturating_mul(MAX_ORACLE_MARKUP_BPS)
        .div_ceil(10_000)
        .max(floor_units);

    if fee_amount > oracle_max {
        return Err(Failure::new(
            Code::Rejected,
            "The broadcaster's fee is abusively high compared to on-chain gas prices.",
            "chainlink sanity",
        ));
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
    let shares_input = candidate.iter().any(|nf| previous.contains(nf));
    if !shares_input {
        return Err(Failure::new(
            Code::Rejected,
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
    let client = http::build_client("broadcast", Duration::from_secs(60))?;
    let resp = client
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
        let snippet: String = detail.chars().take(200).collect();
        eprintln!("cloak-wallet: broadcaster HTTP {status}: {snippet}");
        if status.is_server_error() {
            return Err(Failure::new(
                Code::Network,
                "The broadcaster encountered a server error. Sync or retry with an alternate broadcaster.",
                "broadcaster 5xx",
            ));
        }
        return Err(Failure::new(
            Code::Rejected,
            "The broadcaster refused the transaction.",
            "broadcaster status",
        ));
    }
    let body: BroadcasterSubmitResponse = resp.json().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "The broadcaster returned an unreadable answer.",
            "broadcaster decode",
        )
    })?;
    body.tx_hash.parse::<B256>().map_err(|_| {
        Failure::new(
            Code::Network,
            "The broadcaster returned an invalid transaction hash.",
            "broadcaster txHash",
        )
    })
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

/// Submits a signed EIP-7702 Type-4 sponsored transaction to the configured block-builder
/// JSON-RPC endpoint (`eth_sendRawTransaction`) over an isolated Tor circuit.
pub async fn submit_eip7702_to_builder(
    spec: &RelayAdapt7702Spec,
    raw_tx: &Bytes,
) -> Result<B256, Failure> {
    let client = http::build_client("broadcast-7702", Duration::from_secs(60))?;
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_sendRawTransaction",
        "params": [format!("0x{}", hex::encode(raw_tx))],
    });
    let resp = client
        .post(&spec.builder_rpc)
        .json(&body)
        .send()
        .await
        .map_err(|_| {
            Failure::new(
                Code::Network,
                "The block builder could not be reached. Sync to see whether anything was sent.",
                "eip7702 builder",
            )
        })?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "The block builder refused the EIP-7702 transaction.",
            "eip7702 builder status",
        ));
    }
    let val: serde_json::Value = resp.json().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "The block builder returned an unreadable answer.",
            "eip7702 decode",
        )
    })?;
    if val.get("error").is_some() {
        return Err(Failure::new(
            Code::Rejected,
            "The block builder refused the EIP-7702 transaction.",
            "eip7702 rpc error",
        ));
    }
    let hash_str = val.get("result").and_then(|v| v.as_str()).ok_or_else(|| {
        Failure::new(
            Code::Network,
            "The block builder returned no transaction hash.",
            "eip7702 txHash",
        )
    })?;
    hash_str.parse::<B256>().map_err(|_| {
        Failure::new(
            Code::Network,
            "The block builder returned an invalid transaction hash.",
            "eip7702 txHash parse",
        )
    })
}

/// Waits for a gasless transaction hash (submitted by a broadcaster or block builder)
/// to be mined and asserts `receipt.status() == true`.
pub async fn confirm_by_hash(provider: &DynProvider, tx_hash: B256) -> Result<B256, Failure> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    loop {
        if let Ok(Some(receipt)) = provider.get_transaction_receipt(tx_hash).await {
            if receipt.status() {
                return Ok(tx_hash);
            }
            return Err(Failure::new(
                Code::Reverted,
                "The transaction failed on the network.",
                "gasless receipt",
            ));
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

/// Helper to keep unused import lint clean if `TxKind` is needed in callers.
#[allow(dead_code)]
fn _tx_kind_call(addr: Address) -> TxKind {
    TxKind::Call(addr)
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
}
