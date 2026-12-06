//! Reading the chain, simulating, signing and broadcasting through the network's RPC endpoint.

use std::time::Duration;

use alloy::{
    eips::BlockId,
    network::{EthereumWallet, NetworkTransactionBuilder, TransactionBuilder},
    primitives::{Address, B256, Bytes, U256},
    providers::{DynProvider, PendingTransactionBuilder, Provider, RootProvider},
    rpc::types::{
        TransactionRequest,
        simulate::{SimBlock, SimulatePayload},
    },
    signers::local::PrivateKeySigner,
    sol,
    sol_types::SolCall,
    transports::{RpcError, TransportErrorKind, http::reqwest::Url},
};

use crate::protocol::{Code, Failure};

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

/// An HTTP client for the endpoint. It honours `HTTPS_PROXY`; plain `http://127.0.0.1` is
/// reached directly.
pub fn provider(rpc: Url) -> DynProvider {
    RootProvider::new_http(rpc).erased()
}

/// Every operation that uses the network starts here.
pub async fn check_chain(provider: &DynProvider, chain_id: u64) -> Result<(), Failure> {
    let actual = provider
        .get_chain_id()
        .await
        .map_err(|_| Failure::network("eth_chainId"))?;
    if actual == chain_id {
        Ok(())
    } else {
        Err(Failure::new(
            Code::WrongChain,
            "The network address belongs to a different chain.",
            "eth_chainId",
        ))
    }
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
