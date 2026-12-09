//! Reading the chain (with multi-RPC quorum when >= 2 endpoints are configured),
//! simulating, signing and broadcasting through hardened, Tor-isolated HTTP clients.

use std::time::Duration;

use alloy::{
    eips::BlockId,
    network::{EthereumWallet, NetworkTransactionBuilder, TransactionBuilder},
    primitives::{Address, B256, Bytes, U256},
    providers::{DynProvider, PendingTransactionBuilder, Provider, RootProvider},
    rpc::{
        client::RpcClient,
        types::{
            TransactionRequest,
            simulate::{SimBlock, SimulatePayload},
        },
    },
    signers::local::PrivateKeySigner,
    sol,
    sol_types::SolCall,
    transports::{
        RpcError, TransportErrorKind,
        http::{Http, reqwest::Url},
    },
};

use crate::{
    http,
    protocol::{Code, Failure},
};

sol! {
    interface Erc20 {
        function symbol() external view returns (string);
        function decimals() external view returns (uint8);
        function balanceOf(address owner) external view returns (uint256);
        function allowance(address owner, address spender) external view returns (uint256);
        function approve(address spender, uint256 value) external returns (bool);
        function mint(address to, uint256 value) external;
    }

    interface RailgunPool {
        function shieldFee() external view returns (uint120);
        function unshieldFee() external view returns (uint120);
    }
}

const METHOD_NOT_FOUND: i64 = -32601;
const CONFIRMATION_WAIT: Duration = Duration::from_secs(600);
const FEE_HISTORY_BLOCKS: u64 = 5;
const FEE_HISTORY_PERCENTILES: [f64; 3] = [10.0, 25.0, 50.0];

/// Hardened HTTP RPC provider (TLS session resumption disabled, isolated Tor circuit tag).
pub fn provider_scoped(rpc: Url, scope: &str) -> Result<DynProvider, Failure> {
    let is_local = matches!(rpc.host_str(), Some("127.0.0.1" | "localhost"));
    let client = http::build_client(scope, Duration::from_secs(45))?;
    let rpc_client = RpcClient::new(Http::with_client(client, rpc), is_local);
    Ok(RootProvider::new(rpc_client).erased())
}

/// Primary RPC provider plus optional secondary endpoints for fail-closed multi-RPC quorum.
#[derive(Clone)]
pub struct QuorumRpc {
    providers: Vec<DynProvider>,
}

impl QuorumRpc {
    pub fn new(urls: &[Url]) -> Result<Self, Failure> {
        if urls.is_empty() {
            return Err(Failure::invalid_request("At least one RPC address is required.", "rpc"));
        }
        let providers = urls
            .iter()
            .enumerate()
            .map(|(i, url)| provider_scoped(url.clone(), &format!("rpc-{i}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { providers })
    }

    pub fn primary(&self) -> &DynProvider {
        &self.providers[0]
    }
    pub fn endpoint_count(&self) -> usize {
        self.providers.len()
    }
    pub fn quorum_active(&self) -> bool {
        self.providers.len() >= 2
    }

    pub async fn check_chain(&self, expected_chain_id: u64) -> Result<(), Failure> {
        let mut agreed = 0usize;
        for provider in &self.providers {
            match provider.get_chain_id().await {
                Ok(actual) if actual == expected_chain_id => agreed += 1,
                Ok(_) => {
                    return Err(Failure::new(
                        Code::WrongChain,
                        "The network address belongs to a different chain.",
                        "eth_chainId",
                    ));
                }
                Err(_) if self.providers.len() == 1 => return Err(Failure::network("eth_chainId")),
                Err(_) => {}
            }
        }
        if agreed < if self.quorum_active() { 2 } else { 1 } {
            return Err(Failure::new(
                Code::Network,
                "Could not reach enough RPC endpoints to agree on the network.",
                "eth_chainId quorum",
            ));
        }
        Ok(())
    }

    pub async fn block_number(&self) -> Result<u64, Failure> {
        if !self.quorum_active() {
            return block_number(self.primary()).await;
        }
        let mut blocks = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            if let Ok(num) = p.get_block_number().await {
                blocks.push(num);
            }
        }
        quorum_within_window(
            &mut blocks,
            32,
            false,
            "Could not reach at least two RPC endpoints for quorum.",
            "RPC endpoints disagreed on the current block height.",
            "eth_blockNumber quorum",
        )
    }

    pub async fn block_timestamp(&self, number: u64) -> Result<u64, Failure> {
        if !self.quorum_active() {
            let block = self
                .primary()
                .get_block_by_number(number.into())
                .await
                .map_err(|_| Failure::network("eth_getBlockByNumber"))?
                .ok_or_else(|| Failure::network("eth_getBlockByNumber"))?;
            return Ok(block.header.timestamp);
        }
        let mut timestamps = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            if let Ok(Some(b)) = p.get_block_by_number(number.into()).await {
                timestamps.push(b.header.timestamp);
            }
        }
        quorum_within_window(
            &mut timestamps,
            60,
            true,
            "Could not reach at least two RPC endpoints for block timestamp quorum.",
            "RPC endpoints disagreed on the block timestamp.",
            "eth_getBlockByNumber quorum",
        )
    }

    pub async fn eth_balance(&self, owner: Address, block: BlockId) -> Result<U256, Failure> {
        if !self.quorum_active() {
            return eth_balance(self.primary(), owner, block).await;
        }
        let mut answers = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            if let Ok(val) = p.get_balance(owner).block_id(block).await {
                answers.push(val);
            }
        }
        require_quorum_agreement(&answers, "eth_getBalance quorum")
    }

    pub async fn read_required<C: SolCall>(
        &self,
        contract: Address,
        call: C,
        block: BlockId,
    ) -> Result<C::Return, Failure> {
        if !self.quorum_active() {
            return read_required(self.primary(), contract, call, block).await;
        }
        let encoded = Bytes::from(call.abi_encode());
        let mut raw_answers = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            let req = TransactionRequest::default().to(contract).input(encoded.clone().into());
            if let Ok(output) = p.call(req).block(block).await {
                raw_answers.push(output);
            }
        }
        let agreed = require_quorum_agreement(&raw_answers, "eth_call quorum")?;
        C::abi_decode_returns(&agreed)
            .map_err(|_| Failure::new(Code::Network, "The network gave a wrong answer.", "contract call quorum"))
    }

    /// Reads the canonical block hash at `number`, requiring multi-RPC agreement when quorum is active.
    pub async fn block_hash(&self, number: u64) -> Result<B256, Failure> {
        if !self.quorum_active() {
            let block = self
                .primary()
                .get_block_by_number(number.into())
                .await
                .map_err(|_| Failure::network("eth_getBlockByNumber hash"))?
                .ok_or_else(|| Failure::network("eth_getBlockByNumber hash"))?;
            return Ok(block.header.hash);
        }
        let mut hashes = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            if let Ok(Some(b)) = p.get_block_by_number(number.into()).await {
                hashes.push(b.header.hash);
            }
        }
        require_quorum_agreement(&hashes, "eth_getBlockByNumber hash quorum")
    }

    /// Reads on-chain bytecode at `address`, requiring multi-RPC agreement when quorum is active.
    pub async fn code_at(&self, address: Address, block: BlockId) -> Result<Bytes, Failure> {
        if !self.quorum_active() {
            return self
                .primary()
                .get_code_at(address)
                .block_id(block)
                .await
                .map_err(|_| Failure::network("eth_getCode"));
        }
        let mut codes = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            if let Ok(code) = p.get_code_at(address).block_id(block).await {
                codes.push(code);
            }
        }
        require_quorum_agreement(&codes, "eth_getCode quorum")
    }

    /// Reads a transaction receipt, enforcing agreement on `(status, block_hash, block_number)`
    /// across >= 2 RPC endpoints when quorum is active.
    pub async fn transaction_receipt(
        &self,
        tx_hash: B256,
    ) -> Result<Option<alloy::rpc::types::TransactionReceipt>, Failure> {
        if !self.quorum_active() {
            return self
                .primary()
                .get_transaction_receipt(tx_hash)
                .await
                .map_err(|_| Failure::network("eth_getTransactionReceipt"));
        }
        let mut receipts = Vec::with_capacity(self.providers.len());
        let mut keys = Vec::with_capacity(self.providers.len());
        for p in &self.providers {
            if let Ok(Some(r)) = p.get_transaction_receipt(tx_hash).await {
                keys.push((r.status(), r.block_hash, r.block_number));
                receipts.push(r);
            }
        }
        if receipts.is_empty() {
            return Ok(None);
        }
        let agreed_key = require_quorum_agreement(&keys, "eth_getTransactionReceipt quorum")?;
        let matched = receipts
            .into_iter()
            .find(|r| (r.status(), r.block_hash, r.block_number) == agreed_key)
            .ok_or_else(|| Failure::network("eth_getTransactionReceipt quorum"))?;
        Ok(Some(matched))
    }
}

fn quorum_within_window(
    values: &mut [u64],
    max_delta: u64,
    pick_high: bool,
    too_few_msg: &'static str,
    disagree_msg: &'static str,
    place: &'static str,
) -> Result<u64, Failure> {
    if values.len() < 2 {
        return Err(Failure::new(Code::Network, too_few_msg, place));
    }
    values.sort_unstable();
    for pair in values.windows(2) {
        if pair[1].saturating_sub(pair[0]) <= max_delta {
            return Ok(if pick_high { pair[1] } else { pair[0] });
        }
    }
    Err(Failure::new(Code::Network, disagree_msg, place))
}

/// Requires at least 2 identical answers across responding RPC endpoints; fails closed otherwise.
pub fn require_quorum_agreement<T: PartialEq + Clone>(
    answers: &[T],
    place: &'static str,
) -> Result<T, Failure> {
    if answers.len() < 2 {
        return Err(Failure::new(
            Code::Network,
            "Could not reach at least two RPC endpoints for quorum.",
            place,
        ));
    }
    for candidate in answers {
        if answers.iter().filter(|other| *other == candidate).count() >= 2 {
            return Ok(candidate.clone());
        }
    }
    Err(Failure::new(Code::Network, "Configured RPC endpoints disagreed on chain state.", place))
}

pub async fn block_number(provider: &DynProvider) -> Result<u64, Failure> {
    provider.get_block_number().await.map_err(|_| Failure::network("eth_blockNumber"))
}

pub async fn eth_balance(provider: &DynProvider, owner: Address, block: BlockId) -> Result<U256, Failure> {
    provider.get_balance(owner).block_id(block).await.map_err(|_| Failure::network("eth_getBalance"))
}

pub async fn read<C: SolCall>(
    provider: &DynProvider,
    contract: Address,
    call: C,
    block: BlockId,
) -> Result<Option<C::Return>, Failure> {
    let req = TransactionRequest::default().to(contract).input(call.abi_encode().into());
    match provider.call(req).block(block).await {
        Ok(output) => Ok(C::abi_decode_returns(&output).ok()),
        Err(RpcError::ErrorResp(_)) => Ok(None),
        Err(_) => Err(Failure::network("eth_call")),
    }
}

pub async fn read_required<C: SolCall>(
    provider: &DynProvider,
    contract: Address,
    call: C,
    block: BlockId,
) -> Result<C::Return, Failure> {
    read(provider, contract, call, block)
        .await?
        .ok_or_else(|| Failure::new(Code::Network, "The network gave a wrong answer.", "contract call"))
}

pub fn approve(token: Address, spender: Address, value: u128) -> TransactionRequest {
    TransactionRequest::default().to(token).input(
        Erc20::approveCall { spender, value: U256::from(value) }.abi_encode().into(),
    )
}

pub async fn simulate(provider: &DynProvider, calls: Vec<TransactionRequest>) -> Result<Vec<u64>, Failure> {
    let expected = calls.len();
    let payload = SimulatePayload {
        block_state_calls: vec![SimBlock { calls, ..SimBlock::default() }],
        ..SimulatePayload::default()
    };
    let blocks = provider
        .simulate(&payload)
        .latest()
        .await
        .map_err(|e| refusal_or_network(&e, "eth_simulateV1"))?;
    let results: Vec<u64> = blocks
        .into_iter()
        .flat_map(|b| b.calls)
        .map(|c| if c.status { Ok(c.gas_used) } else { Err(refused("simulation")) })
        .collect::<Result<_, _>>()?;
    if results.len() != expected {
        return Err(Failure::new(Code::Network, "The network gave a wrong answer.", "eth_simulateV1"));
    }
    Ok(results)
}

pub async fn estimate_gas(provider: &DynProvider, tx: TransactionRequest) -> Result<u64, Failure> {
    provider
        .estimate_gas(tx)
        .block(BlockId::latest())
        .await
        .map_err(|e| refusal_or_network(&e, "eth_estimateGas"))
}

/// Bounds `eth_feeHistory` reward samples per RPC so a malicious endpoint cannot
/// outvote honest peers in the lower-quartile priority fee calculation.
pub fn bounded_priority_fee_from_rewards(per_rpc_rewards: &[Vec<Vec<u128>>]) -> Option<u128> {
    let mut pooled = Vec::new();
    for rpc_rows in per_rpc_rewards {
        for row in rpc_rows.iter().take(FEE_HISTORY_BLOCKS as usize) {
            pooled.extend(row.iter().take(FEE_HISTORY_PERCENTILES.len()).copied());
        }
    }
    if pooled.is_empty() { return None; }
    pooled.sort_unstable();
    Some(pooled[pooled.len() / 4])
}

pub fn bump_replacement_fee(prev: u128) -> u128 { prev.saturating_add(prev.div_ceil(8)).max(prev.saturating_add(1)) }

pub fn reprice_for_broadcast(quoted_max: u128, quoted_tip: u128, live_base: u128, live_tip: u128, replace_floor: Option<(u128, u128)>) -> Result<(u128, u128), Failure> {
    let base_floor = live_base.saturating_add(live_base / 4);
    let (min_max, min_tip) = replace_floor.map_or((base_floor, live_tip), |(pm, pt)| (base_floor.max(bump_replacement_fee(pm)), live_tip.max(bump_replacement_fee(pt))));
    let tip = quoted_tip.max(min_tip);
    if quoted_max < min_max || quoted_max < tip {
        return Err(Failure::rejected("Network fees rose above your quoted fee ceiling. Get a new quote.", "stale fee cap"));
    }
    Ok((quoted_max, tip))
}

pub async fn fees_with_base(provider: &DynProvider) -> Result<(u128, u128, u128), Failure> {
    if let Ok(hist) = provider.get_fee_history(FEE_HISTORY_BLOCKS, alloy::eips::BlockNumberOrTag::Latest, &FEE_HISTORY_PERCENTILES).await
        && let Some(&next_base) = hist.base_fee_per_gas.last()
    {
        let tip = bounded_priority_fee_from_rewards(&[hist.reward.unwrap_or_default()]).unwrap_or(1_000_000_000);
        return Ok((next_base.saturating_mul(2).saturating_add(tip).max(tip), tip, next_base));
    }
    let e = provider.estimate_eip1559_fees().await.map_err(|_| Failure::network("eth_feeHistory"))?;
    let est_base = e.max_fee_per_gas.saturating_sub(e.max_priority_fee_per_gas) / 2;
    Ok((est_base.saturating_mul(2).saturating_add(e.max_priority_fee_per_gas).max(e.max_fee_per_gas), e.max_priority_fee_per_gas, est_base))
}

pub async fn fees(provider: &DynProvider) -> Result<(u128, u128), Failure> { fees_with_base(provider).await.map(|(m, t, _)| (m, t)) }
pub async fn latest_nonce(provider: &DynProvider, owner: Address) -> Result<u64, Failure> { provider.get_transaction_count(owner).latest().await.map_err(|_| Failure::network("eth_getTransactionCount")) }

pub async fn broadcast(provider: &DynProvider, signer: &PrivateKeySigner, chain_id: u64, transactions: Vec<TransactionRequest>) -> Result<Vec<PendingTransactionBuilder<alloy::network::Ethereum>>, Failure> {
    broadcast_at_nonce(provider, signer, chain_id, transactions, None).await.map(|(_, p)| p)
}

pub async fn broadcast_at_nonce(provider: &DynProvider, signer: &PrivateKeySigner, chain_id: u64, transactions: Vec<TransactionRequest>, replace_nonce: Option<u64>) -> Result<(u64, Vec<PendingTransactionBuilder<alloy::network::Ethereum>>), Failure> {
    let nonce = match replace_nonce {
        Some(stuck) if latest_nonce(provider, signer.address()).await? == stuck => stuck,
        _ => provider.get_transaction_count(signer.address()).pending().await.map_err(|_| Failure::network("eth_getTransactionCount"))?,
    };
    let wallet = EthereumWallet::from(signer.clone());
    let mut pending = Vec::with_capacity(transactions.len());
    for (offset, tx) in (0u64..).zip(transactions) {
        let envelope = tx
            .with_nonce(nonce + offset)
            .with_chain_id(chain_id)
            .build(&wallet)
            .await
            .map_err(|_| Failure::internal("sign"))?;
        match provider.send_tx_envelope(envelope).await {
            Ok(sent) => pending.push(sent),
            Err(_) if !pending.is_empty() => {
                return Err(Failure::new(
                    Code::Network,
                    "Only part of this was sent. Sync to see the result.",
                    "eth_sendRawTransaction",
                ));
            }
            Err(RpcError::ErrorResp(_)) => {
                return Err(Failure::rejected(
                    "The network refused the transaction, so nothing was sent.",
                    "eth_sendRawTransaction",
                ));
            }
            Err(_) => {
                return Err(Failure::new(
                    Code::Network,
                    "The network could not be reached. Sync to see whether anything was sent.",
                    "eth_sendRawTransaction",
                ));
            }
        }
    }
    Ok((nonce, pending))
}

pub async fn confirm(
    pending: Vec<PendingTransactionBuilder<alloy::network::Ethereum>>,
) -> Result<Vec<B256>, Failure> {
    let mut hashes = Vec::with_capacity(pending.len());
    for sent in pending {
        hashes.push(*sent.tx_hash());
        let receipt = sent.with_timeout(Some(CONFIRMATION_WAIT)).get_receipt().await.map_err(|_| {
            Failure::new(
                Code::Network,
                "The transaction was sent, but its confirmation could not be read. Sync to see the result.",
                "receipt",
            )
        })?;
        if !receipt.status() {
            return Err(Failure::new(Code::Reverted, "The transaction failed on the network.", "receipt"));
        }
    }
    Ok(hashes)
}

pub async fn faucet(
    provider: &DynProvider,
    owner: Address,
    eth: U256,
    usdc: Address,
    usdc_amount: U256,
) -> Result<(), Failure> {
    let balance = eth_balance(provider, owner, BlockId::latest()).await?;
    provider
        .raw_request::<_, ()>("anvil_setBalance".into(), (owner, balance + eth))
        .await
        .map_err(|_| Failure::network("anvil_setBalance"))?;
    let minter = provider
        .get_accounts()
        .await
        .map_err(|_| Failure::network("eth_accounts"))?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::internal("eth_accounts"))?;
    let mint: Bytes = Erc20::mintCall { to: owner, value: usdc_amount }.abi_encode().into();
    let receipt = provider
        .send_transaction(TransactionRequest::default().from(minter).to(usdc).input(mint.into()))
        .await
        .map_err(|_| Failure::network("eth_sendTransaction"))?
        .get_receipt()
        .await
        .map_err(|_| Failure::network("receipt"))?;
    if receipt.status() { Ok(()) } else { Err(Failure::internal("mint")) }
}

fn refused(place: &'static str) -> Failure {
    Failure::rejected("The network would refuse this transaction, so nothing was sent.", place)
}

fn refusal_or_network(error: &RpcError<TransportErrorKind>, place: &'static str) -> Failure {
    match error {
        RpcError::ErrorResp(p) if p.code == METHOD_NOT_FOUND => Failure::new(
            Code::Network,
            "The network cannot check transactions before they are sent.",
            place,
        ),
        RpcError::ErrorResp(_) => refused(place),
        _ => Failure::network(place),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_rpc_quorum_requires_agreement_and_rejects_mismatch() {
        assert_eq!(require_quorum_agreement(&[100u64, 100], "test").unwrap(), 100);
        assert_eq!(require_quorum_agreement(&[100u64, 200, 100], "test").unwrap(), 100);
        assert!(require_quorum_agreement(&[100u64], "test").is_err());
        assert!(require_quorum_agreement(&[100u64, 200], "test").is_err());
    }

    #[test]
    fn oversized_fee_history_from_malicious_rpc_cannot_inflate_priority_tip() {
        let honest = vec![vec![2_000_000_000u128; 3]; 5];
        let flooding = vec![vec![1_000_000_000_000u128; 100]; 100];
        assert_eq!(bounded_priority_fee_from_rewards(&[honest, flooding]), Some(2_000_000_000));
    }

    #[test]
    fn reprice_rejects_basefee_spike_and_enforces_replacement_bump_within_quote_cap() {
        assert_eq!(reprice_for_broadcast(21, 1, 12, 2, None).unwrap(), (21, 2));
        assert_eq!(reprice_for_broadcast(21, 1, 18, 1, None).unwrap_err().place, "stale fee cap");
        assert_eq!(bump_replacement_fee(100), 113);
        assert_eq!(reprice_for_broadcast(110, 10, 50, 10, Some((100, 10))).unwrap_err().place, "stale fee cap");
        assert_eq!(reprice_for_broadcast(120, 12, 50, 10, Some((100, 10))).unwrap(), (120, 12));
    }
}
