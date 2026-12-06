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

/// JSON-RPC's code for a method the node does not offer.
const METHOD_NOT_FOUND: i64 = -32601;

/// How long to wait for a broadcast transaction to be mined.
const CONFIRMATION_WAIT: Duration = Duration::from_secs(600);

/// Hardened HTTP RPC provider (TLS session resumption disabled, Referer disabled,
/// isolated Tor circuit tag via `HTTPS_PROXY` when present).
pub fn provider_scoped(rpc: Url, scope: &str) -> Result<DynProvider, Failure> {
    let is_local = matches!(rpc.host_str(), Some("127.0.0.1" | "localhost"));
    let client = http::build_client(scope, Duration::from_secs(45))?;
    let transport = Http::with_client(client, rpc);
    let rpc_client = RpcClient::new(transport, is_local);
    Ok(RootProvider::new(rpc_client).erased())
}

/// Primary RPC provider plus optional secondary RPC providers for multi-RPC quorum.
/// When `providers.len() >= 2`, critical reads (`eth_chainId`, `eth_getBalance`,
/// `shieldFee`/`unshieldFee`, Chainlink `latestRoundData`, `balanceOf`) query
/// endpoints and require matching agreement across >= 2 endpoints (fail-closed on
/// disagreement).
#[derive(Clone)]
pub struct QuorumRpc {
    providers: Vec<DynProvider>,
}

impl QuorumRpc {
    pub fn new(urls: &[Url]) -> Result<Self, Failure> {
        if urls.is_empty() {
            return Err(Failure::invalid_request(
                "At least one RPC address is required.",
                "rpc",
            ));
        }
        let mut providers = Vec::with_capacity(urls.len());
        for (idx, url) in urls.iter().enumerate() {
            providers.push(provider_scoped(url.clone(), &format!("rpc-{idx}"))?);
        }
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

    /// Checks `eth_chainId` across all configured endpoints (requiring unanimous match
    /// across at least 2 endpoints when quorum is active).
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
                Err(_) if self.providers.len() == 1 => {
                    return Err(Failure::network("eth_chainId"));
                }
                Err(_) => {}
            }
        }
        let needed = if self.quorum_active() { 2 } else { 1 };
        if agreed < needed {
            return Err(Failure::new(
                Code::Network,
                "Could not reach enough RPC endpoints to agree on the network.",
                "eth_chainId quorum",
            ));
        }
        Ok(())
    }

    pub async fn block_number(&self) -> Result<u64, Failure> {
        const MAX_QUORUM_BLOCK_DRIFT: u64 = 32;
        if !self.quorum_active() {
            return block_number(self.primary()).await;
        }
        let mut blocks = Vec::with_capacity(self.providers.len());
        for provider in &self.providers {
            if let Ok(num) = provider.get_block_number().await {
                blocks.push(num);
            }
        }
        if blocks.len() < 2 {
            return Err(Failure::new(
                Code::Network,
                "Could not reach at least two RPC endpoints for quorum.",
                "eth_blockNumber quorum",
            ));
        }
        blocks.sort_unstable();
        // Find a quorum pair within MAX_QUORUM_BLOCK_DRIFT blocks (tolerating normal
        // 1-2 block propagation jitter while failing closed on forked/spoofed tips).
        for pair in blocks.windows(2) {
            if pair[1].saturating_sub(pair[0]) <= MAX_QUORUM_BLOCK_DRIFT {
                return Ok(pair[0]);
            }
        }
        Err(Failure::new(
            Code::Network,
            "RPC endpoints disagreed on the current block height.",
            "eth_blockNumber quorum",
        ))
    }

    pub async fn block_timestamp(&self, number: u64) -> Result<u64, Failure> {
        const MAX_QUORUM_TIMESTAMP_SKEW_SECS: u64 = 60;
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
        for provider in &self.providers {
            if let Ok(Some(block)) = provider.get_block_by_number(number.into()).await {
                timestamps.push(block.header.timestamp);
            }
        }
        if timestamps.len() < 2 {
            return Err(Failure::new(
                Code::Network,
                "Could not reach at least two RPC endpoints for block timestamp quorum.",
                "eth_getBlockByNumber quorum",
            ));
        }
        timestamps.sort_unstable();
        for pair in timestamps.windows(2) {
            if pair[1].saturating_sub(pair[0]) <= MAX_QUORUM_TIMESTAMP_SKEW_SECS {
                return Ok(pair[1]);
            }
        }
        Err(Failure::new(
            Code::Network,
            "RPC endpoints disagreed on the block timestamp.",
            "eth_getBlockByNumber quorum",
        ))
    }

    pub async fn eth_balance(&self, owner: Address, block: BlockId) -> Result<U256, Failure> {
        if !self.quorum_active() {
            return eth_balance(self.primary(), owner, block).await;
        }
        let mut answers = Vec::with_capacity(self.providers.len());
        for provider in &self.providers {
            if let Ok(val) = provider.get_balance(owner).block_id(block).await {
                answers.push(val);
            }
        }
        require_quorum_agreement(&answers, "eth_getBalance quorum")
    }

    /// Calls a required view function across configured RPC endpoints and requires >= 2
    /// agreeing answers when multi-RPC quorum is active.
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
        let mut raw_answers: Vec<Bytes> = Vec::with_capacity(self.providers.len());
        for provider in &self.providers {
            let request = TransactionRequest::default()
                .to(contract)
                .input(encoded.clone().into());
            if let Ok(output) = provider.call(request).block(block).await {
                raw_answers.push(output);
            }
        }
        let agreed = require_quorum_agreement(&raw_answers, "eth_call quorum")?;
        C::abi_decode_returns(&agreed).map_err(|_| {
            Failure::new(
                Code::Network,
                "The network gave a wrong answer.",
                "contract call quorum",
            )
        })
    }
}

/// Requires at least 2 identical answers across responding RPC endpoints; fails closed on
/// disagreement or insufficient responses.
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
        let count = answers.iter().filter(|other| *other == candidate).count();
        if count >= 2 {
            return Ok(candidate.clone());
        }
    }
    Err(Failure::new(
        Code::Network,
        "Configured RPC endpoints disagreed on chain state.",
        place,
    ))
}

pub async fn block_number(provider: &DynProvider) -> Result<u64, Failure> {
    provider
        .get_block_number()
        .await
        .map_err(|_| Failure::network("eth_blockNumber"))
}

pub async fn eth_balance(
    provider: &DynProvider,
    owner: Address,
    block: BlockId,
) -> Result<U256, Failure> {
    provider
        .get_balance(owner)
        .block_id(block)
        .await
        .map_err(|_| Failure::network("eth_getBalance"))
}

/// Calls a view function. `None` means the contract did not answer as the function promises.
pub async fn read<C: SolCall>(
    provider: &DynProvider,
    contract: Address,
    call: C,
    block: BlockId,
) -> Result<Option<C::Return>, Failure> {
    let request = TransactionRequest::default()
        .to(contract)
        .input(call.abi_encode().into());
    match provider.call(request).block(block).await {
        Ok(output) => Ok(C::abi_decode_returns(&output).ok()),
        Err(RpcError::ErrorResp(_)) => Ok(None),
        Err(_) => Err(Failure::network("eth_call")),
    }
}

/// Like [`read`], for a contract that must answer: the network's USDC and RAILGUN pool.
pub async fn read_required<C: SolCall>(
    provider: &DynProvider,
    contract: Address,
    call: C,
    block: BlockId,
) -> Result<C::Return, Failure> {
    read(provider, contract, call, block).await?.ok_or_else(|| {
        Failure::new(
            Code::Network,
            "The network gave a wrong answer.",
            "contract call",
        )
    })
}

pub fn approve(token: Address, spender: Address, value: u128) -> TransactionRequest {
    TransactionRequest::default().to(token).input(
        Erc20::approveCall {
            spender,
            value: U256::from(value),
        }
        .abi_encode()
        .into(),
    )
}

/// Executes the transactions in order on top of the latest block and returns the gas each
/// used. Any failure means the network would refuse them.
pub async fn simulate(
    provider: &DynProvider,
    calls: Vec<TransactionRequest>,
) -> Result<Vec<u64>, Failure> {
    let expected = calls.len();
    let payload = SimulatePayload {
        block_state_calls: vec![SimBlock {
            calls,
            ..SimBlock::default()
        }],
        ..SimulatePayload::default()
    };
    let blocks = provider
        .simulate(&payload)
        .latest()
        .await
        .map_err(|error| refusal_or_network(&error, "eth_simulateV1"))?;
    let results: Vec<u64> = blocks
        .into_iter()
        .flat_map(|block| block.calls)
        .map(|call| {
            if call.status {
                Ok(call.gas_used)
            } else {
                Err(refused("simulation"))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if results.len() != expected {
        return Err(Failure::new(
            Code::Network,
            "The network gave a wrong answer.",
            "eth_simulateV1",
        ));
    }
    Ok(results)
}

/// Gas for a RAILGUN transaction carrying a dummy proof, estimated from the address the
/// contract lets skip the proof check.
pub async fn estimate_gas(
    provider: &DynProvider,
    transaction: TransactionRequest,
) -> Result<u64, Failure> {
    provider
        .estimate_gas(transaction)
        .block(BlockId::latest())
        .await
        .map_err(|error| refusal_or_network(&error, "eth_estimateGas"))
}

/// EIP-1559 fees from the node: the maximum fee and the priority fee, in wei per gas.
pub async fn fees(provider: &DynProvider) -> Result<(u128, u128), Failure> {
    let estimate = provider
        .estimate_eip1559_fees()
        .await
        .map_err(|_| Failure::network("eth_feeHistory"))?;
    Ok((estimate.max_fee_per_gas, estimate.max_priority_fee_per_gas))
}

/// Signs and broadcasts the transactions in nonce order without waiting between them.
pub async fn broadcast(
    provider: &DynProvider,
    signer: &PrivateKeySigner,
    chain_id: u64,
    transactions: Vec<TransactionRequest>,
) -> Result<Vec<PendingTransactionBuilder<alloy::network::Ethereum>>, Failure> {
    let nonce = provider
        .get_transaction_count(signer.address())
        .pending()
        .await
        .map_err(|_| Failure::network("eth_getTransactionCount"))?;
    let wallet = EthereumWallet::from(signer.clone());
    let mut pending = Vec::with_capacity(transactions.len());
    for (offset, transaction) in (0u64..).zip(transactions) {
        let envelope = transaction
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
                return Err(Failure::new(
                    Code::Rejected,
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
    Ok(pending)
}

/// Waits for each transaction to be mined. Returns their hashes.
pub async fn confirm(
    pending: Vec<PendingTransactionBuilder<alloy::network::Ethereum>>,
) -> Result<Vec<B256>, Failure> {
    let mut hashes = Vec::with_capacity(pending.len());
    for sent in pending {
        hashes.push(*sent.tx_hash());
        let receipt = sent
            .with_timeout(Some(CONFIRMATION_WAIT))
            .get_receipt()
            .await
            .map_err(|_| {
                Failure::new(
                    Code::Network,
                    "The transaction was sent, but its confirmation could not be read. Sync to see the result.",
                    "receipt",
                )
            })?;
        if !receipt.status() {
            return Err(Failure::new(
                Code::Reverted,
                "The transaction failed on the network.",
                "receipt",
            ));
        }
    }
    Ok(hashes)
}

/// Test chain only: sets the address's ETH balance and mints test USDC to it from the node's
/// first unlocked account.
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
    let mint: Bytes = Erc20::mintCall {
        to: owner,
        value: usdc_amount,
    }
    .abi_encode()
    .into();
    let receipt = provider
        .send_transaction(
            TransactionRequest::default()
                .from(minter)
                .to(usdc)
                .input(mint.into()),
        )
        .await
        .map_err(|_| Failure::network("eth_sendTransaction"))?
        .get_receipt()
        .await
        .map_err(|_| Failure::network("receipt"))?;
    if receipt.status() {
        Ok(())
    } else {
        Err(Failure::internal("mint"))
    }
}

fn refused(place: &'static str) -> Failure {
    Failure::new(
        Code::Rejected,
        "The network would refuse this transaction, so nothing was sent.",
        place,
    )
}

fn refusal_or_network(error: &RpcError<TransportErrorKind>, place: &'static str) -> Failure {
    match error {
        RpcError::ErrorResp(payload) if payload.code == METHOD_NOT_FOUND => Failure::new(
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
        assert_eq!(
            require_quorum_agreement(&[100u64, 100u64], "test").unwrap(),
            100
        );
        assert_eq!(
            require_quorum_agreement(&[100u64, 200u64, 100u64], "test").unwrap(),
            100
        );
        assert!(require_quorum_agreement(&[100u64], "test").is_err());
        assert!(require_quorum_agreement(&[100u64, 200u64], "test").is_err());
    }
}
