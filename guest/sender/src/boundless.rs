//! Boundless x402 destinations are pinned at build time. No caller can supply an RPC
//! URL, transaction calldata, signing material or an alternative token.
use super::{
    BASE_CHAIN, BASE_RPC_URL, BASE_USDC, CONNECT_LIMIT, ClientBuilder, Frames, HttpProxy, IERC20,
    Network, REQUEST_LIMIT, Stop, VeniceMethod, fresh,
};
use alloy::primitives::{Address, B256, U256, address};
use alloy::providers::{Provider, RootProvider};
use alloy::rpc::types::{BlockId, BlockNumberOrTag, Filter, Header, Log};
use alloy::sol_types::SolEvent;
use alloy::transports::layers::{RateLimitRetryPolicy, RetryBackoffLayer};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

const PREVIEW: bool = match option_env!("CLOAK_BOUNDLESS_PREVIEW") {
    Some(value) => matches!(value.as_bytes(), b"1"),
    None => false,
};
struct Profile {
    chain: u64,
    usdc: Address,
    rpcs: &'static [&'static str],
    origin: &'static str,
}
const MAINNET_RPCS: &[&str] = &[
    "https://mainnet.base.org",
    "https://base.public.blockpi.network/v1/rpc/public",
    "https://base-rpc.publicnode.com",
    BASE_RPC_URL,
];
const SEPOLIA_RPCS: &[&str] = &["https://sepolia.base.org"];
const MAINNET: Profile = Profile {
    chain: BASE_CHAIN,
    usdc: BASE_USDC,
    rpcs: MAINNET_RPCS,
    origin: "https://api.inference.boundless.network",
};
const SEPOLIA: Profile = Profile {
    chain: 84532,
    usdc: address!("036CbD53842c5426634e7929541eC2318f3dCF7e"),
    rpcs: SEPOLIA_RPCS,
    origin: "https://api.staging.inference.boundless.network",
};
const PROFILES: &[Profile] = if PREVIEW {
    &[MAINNET, SEPOLIA]
} else {
    &[MAINNET]
};
const MODELS: &str = "/x402/v1/models";
const CHAT: &str = "/x402/v1/chat/completions";

pub(super) async fn send<S: Read + Write + 'static>(
    network: &Network,
    proxy: HttpProxy,
    frames: Arc<Mutex<Frames<S>>>,
) -> Result<Value, Stop> {
    // Compare raw strings before URL parsing can normalize credentials, ports,
    // encoded paths, or query/fragment suffixes.
    let (origin, path) = PROFILES
        .iter()
        .find_map(|p| {
            proxy
                .url
                .strip_prefix(p.origin)
                .map(|path| (p.origin, path))
        })
        .ok_or_else(|| Stop::failed("Unknown Boundless destination"))?;
    let header = |key: &str| proxy.headers.get(key).map(String::as_str);
    let json = "application/json";
    let content_type = header("content-type");
    let signature = header("payment-signature");
    let valid = match (&proxy.method, path, &proxy.body) {
        (VeniceMethod::Get, MODELS, None) => {
            signature.is_none()
                && content_type.is_none_or(|v| v == json)
                && header("accept").is_none_or(|v| v == json)
        }
        (VeniceMethod::Post, CHAT, Some(body)) => {
            content_type == Some(json)
                && header("accept")
                    .is_none_or(|v| v == json || v == "text/event-stream, application/json")
                && !body.trim().is_empty()
                && signature.is_none_or(|v| {
                    !v.is_empty()
                        && v.len() <= 16 * 1024
                        && v.len().is_multiple_of(4)
                        && v.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
                })
        }
        _ => false,
    };
    if !valid {
        return Err(Stop::failed("Invalid Boundless request"));
    }
    let request = proxy.build_request(
        origin,
        "Boundless x402's",
        &["content-type", "accept", "payment-signature"],
        |_, parsed| parsed == path,
    )?;
    let client = network
        .client_builder(&proxy.identity, CONNECT_LIMIT, REQUEST_LIMIT, None)?
        .retry(reqwest::retry::never())
        .build()?;
    let mut peer = {
        let guard = frames
            .lock()
            .map_err(|_| Stop::failed("Cannot monitor the Boundless connection"))?;
        reader(&guard.stream)
            .map_err(|_| Stop::failed("Cannot monitor the Boundless connection"))?
    };
    // The host sends no further frames on this connection. EOF means Stop,
    // even while acquiring a circuit or waiting for the first response byte.
    let closed = tokio::task::spawn_blocking(move || peer.read(&mut [0]));
    tokio::select! {
        biased;
        _ = closed => Err(Stop::failed("Boundless connection closed")),
        result = async {
            let response = client.execute(request).await.map_err(Stop::venice)?;
            if response.status().is_redirection() {
                return Err(Stop::failed("Boundless redirects are not allowed"));
            }
            HttpProxy::forward(response, frames, |name| {
                matches!(name, "content-type" | "payment-required" | "payment-response" | "retry-after")
            }).await
        } => result,
    }
}

fn reader(socket: &dyn std::any::Any) -> std::io::Result<Box<dyn Read + Send>> {
    #[cfg(unix)]
    if let Some(s) = socket.downcast_ref::<std::os::unix::net::UnixStream>() {
        s.set_read_timeout(Some(REQUEST_LIMIT))?;
        return Ok(Box::new(s.try_clone()?));
    }
    #[cfg(target_os = "linux")]
    if let Some(s) = socket.downcast_ref::<vsock::VsockStream>() {
        s.set_read_timeout(Some(REQUEST_LIMIT))?;
        return Ok(Box::new(s.try_clone()?));
    }
    if let Some(s) = socket.downcast_ref::<std::net::TcpStream>() {
        s.set_read_timeout(Some(REQUEST_LIMIT))?;
        return Ok(Box::new(s.try_clone()?));
    }
    Err(std::io::ErrorKind::Unsupported.into())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    Balance {
        payer: Address,
    },
    Debit {
        payer: Address,
        payee: Address,
        nonce: B256,
        amount: u64,
        transaction: Option<B256>,
        #[serde(rename = "fromBlock")]
        from_block: Option<u64>,
    },
    Refund {
        payer: Address,
        source: Address,
        amount: u64,
        transaction: B256,
    },
    Expiry {
        payer: Address,
        nonce: B256,
        #[serde(rename = "validBefore")]
        valid_before: u64,
    },
}

#[derive(Clone, Copy)]
enum QueryErrorKind {
    Deterministic,
    Retryable,
}

fn classify_query_error(err: &Stop) -> QueryErrorKind {
    match err.detail.as_str() {
        "The Base transaction does not match this payment"
        | "Inconsistent Base authorization evidence"
        | "USDC balance exceeds the supported range" => QueryErrorKind::Deterministic,
        _ => QueryErrorKind::Retryable,
    }
}

impl Query {
    pub(super) async fn run(self, network: &Network, chain: &str) -> Result<Value, Stop> {
        let profile = PROFILES
            .iter()
            .find(|p| chain == format!("eip155:{}", p.chain))
            .ok_or_else(|| Stop::failed("Boundless network mismatch"))?;
        let mut last_err: Option<Stop> = None;
        for rpc_url in profile.rpcs {
            match self.run_on_rpc(network, profile, rpc_url).await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    if matches!(classify_query_error(&err), QueryErrorKind::Deterministic) {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| Stop::failed("Base RPC unavailable")))
    }

    async fn run_on_rpc(
        &self,
        network: &Network,
        profile: &Profile,
        rpc_url: &str,
    ) -> Result<Value, Stop> {
        // dRPC also signals throttling with code 15. Retry just the read, never the payment.
        let policy = RateLimitRetryPolicy::default()
            .or(|e| e.as_error_resp().is_some_and(|err| err.code == 15));
        let retry = RetryBackoffLayer::new_with_policy(1, 1_500, u64::MAX, policy);
        let url = reqwest::Url::parse(rpc_url).map_err(|_| Stop::failed("Invalid Base RPC URL"))?;
        let http = network.rpc_client(&fresh())?;
        let builder = ClientBuilder::default().layer(retry);
        let rpc = RootProvider::new(builder.http_with_client(http, url));
        if rpc.get_chain_id().await? != profile.chain {
            return Err(Stop::failed("Base RPC returned the wrong network"));
        }
        let token = IERC20::new(profile.usdc, &rpc);
        match *self {
            Self::Balance { payer } => {
                let block = rpc.get_block_number().await?;
                let value = token
                    .balanceOf(payer)
                    .block(BlockId::number(block))
                    .call()
                    .await?;
                let balance = u64::try_from(value)
                    .map_err(|_| Stop::failed("USDC balance exceeds the supported range"))?;
                Ok(json!({ "balance": balance, "block": block }))
            }
            Self::Expiry {
                payer,
                nonce,
                valid_before,
            } => {
                // Releasing an unused hold must wait for full L1 finalized head.
                let block = finalized(&rpc).await?;
                let unused = block.timestamp > valid_before
                    && !token
                        .authorizationState(payer, nonce)
                        .block(BlockId::hash_canonical(block.hash))
                        .call()
                        .await?;
                Ok(json!({ "unusedAfterExpiry": unused }))
            }
            Self::Debit {
                payer,
                payee,
                nonce,
                amount,
                transaction,
                from_block,
            } => {
                let tx = match transaction {
                    Some(tx) => tx,
                    None => match find_authorization(&rpc, profile.usdc, payer, nonce, from_block)
                        .await?
                    {
                        AuthorizationScan::Found(tx) => tx,
                        AuthorizationScan::NotUsed => return Ok(json!({ "transfer": null })),
                        AuthorizationScan::UsedNotInWindow => {
                            return Ok(json!({ "transfer": null, "authorizationUsed": true }));
                        }
                    },
                };
                transfer(&rpc, profile.usdc, tx, payer, payee, amount, Some(nonce)).await
            }
            Self::Refund {
                payer,
                source,
                amount,
                transaction,
            } => transfer(&rpc, profile.usdc, transaction, source, payer, amount, None).await,
        }
    }
}

async fn finalized(rpc: &RootProvider) -> Result<Header, Stop> {
    rpc.get_block_by_number(BlockNumberOrTag::Finalized)
        .await?
        .map(|block| block.header)
        .ok_or_else(|| Stop::failed("Base finality unavailable"))
}

/// OP Stack L1-derived `safe` head proves the Base batch is posted to Ethereum L1
/// (~30s on Base mainnet) without waiting 15-30m for L1 beacon `finalized`.
async fn confirmed_head(rpc: &RootProvider) -> Result<Header, Stop> {
    if let Some(block) = rpc.get_block_by_number(BlockNumberOrTag::Safe).await? {
        return Ok(block.header);
    }
    finalized(rpc).await
}

#[derive(Debug, PartialEq, Eq)]
enum AuthorizationScan {
    NotUsed,
    Found(B256),
    UsedNotInWindow,
}

// Losing the HTTP response may lose the transaction hash. A missing result
// in this bounded window never means that the authorization is unused.
async fn find_authorization(
    rpc: &RootProvider,
    usdc: Address,
    payer: Address,
    nonce: B256,
    from_block: Option<u64>,
) -> Result<AuthorizationScan, Stop> {
    if !IERC20::new(usdc, rpc)
        .authorizationState(payer, nonce)
        .call()
        .await?
    {
        return Ok(AuthorizationScan::NotUsed);
    }
    let head = rpc.get_block_number().await?;
    let mut chunk_span: u64 = 999;
    let mut start = from_block.unwrap_or_else(|| head.saturating_sub(59_999));
    let filter = Filter::new()
        .address(usdc)
        .event_signature(IERC20::AuthorizationUsed::SIGNATURE_HASH)
        .topic1(payer.into_word())
        .topic2(nonce);
    // Check from the block observed before signing, with 1,000-block windows (60,000 blocks ~3.3h
    // on 200ms Base blocks), stepping down to 100-block windows if an RPC caps log range.
    for _ in 0..60 {
        if start > head {
            break;
        }
        let mut end = start.saturating_add(chunk_span).min(head);
        let window = filter.clone().from_block(start).to_block(end);
        let logs = match rpc.get_logs(&window).await {
            Ok(logs) => logs,
            Err(_) if chunk_span > 99 => {
                chunk_span = 99;
                end = start.saturating_add(chunk_span).min(head);
                let narrow = filter.clone().from_block(start).to_block(end);
                rpc.get_logs(&narrow).await?
            }
            Err(err) => return Err(err.into()),
        };
        match logs.as_slice() {
            [] if end == head => break,
            [] => start = end + 1,
            [log] if !log.removed && log.transaction_hash.is_some() => {
                if let Some(tx) = log.transaction_hash {
                    return Ok(AuthorizationScan::Found(tx));
                }
            }
            _ => return Err(Stop::failed("Inconsistent Base authorization evidence")),
        }
    }
    Ok(AuthorizationScan::UsedNotInWindow)
}

async fn transfer(
    rpc: &RootProvider,
    usdc: Address,
    tx: B256,
    from: Address,
    to: Address,
    amount: u64,
    nonce: Option<B256>,
) -> Result<Value, Stop> {
    let mismatch = || Stop::failed("The Base transaction does not match this payment");
    let Some(receipt) = rpc.get_transaction_receipt(tx).await? else {
        return Ok(json!({ "transfer": null }));
    };
    if !receipt.status()
        || receipt.transaction_hash != tx
        || amount == 0
        || from == to
        || from.is_zero()
        || to.is_zero()
    {
        return Err(mismatch());
    }
    let height = receipt.block_number.ok_or_else(mismatch)?;
    let hash = receipt.block_hash.ok_or_else(mismatch)?;
    let index = receipt.transaction_index.ok_or_else(mismatch)?;
    let block = rpc
        .get_block_by_number(height.into())
        .await?
        .ok_or_else(mismatch)?;
    if block.header.number != height
        || block.header.hash != hash
        || block.transactions.hashes().nth(index as usize) != Some(tx)
    {
        return Err(mismatch());
    }
    let belongs = |log: &Log| {
        log.address() == usdc
            && !log.removed
            && log.block_hash == Some(hash)
            && log.block_number == Some(height)
            && log.transaction_hash == Some(tx)
            && log.transaction_index == Some(index)
    };
    let logs = receipt.logs();
    let mut matched = None;
    for (i, log) in logs.iter().enumerate() {
        if !belongs(log)
            || !log
                .log_decode_validate::<IERC20::Transfer>()
                .is_ok_and(|event| {
                    let data = event.data();
                    data.from == from && data.to == to && data.value == U256::from(amount)
                })
        {
            continue;
        }
        let log_index = log.log_index.ok_or_else(mismatch)?;
        if let Some(nonce) = nonce {
            // USDC emits AuthorizationUsed immediately before its Transfer.
            // Do not pair unrelated events in a batched transaction.
            if i == 0
                || !belongs(&logs[i - 1])
                || logs[i - 1].log_index != log_index.checked_sub(1)
                || !logs[i - 1]
                    .log_decode_validate::<IERC20::AuthorizationUsed>()
                    .is_ok_and(|event| {
                        event.data().authorizer == from && event.data().nonce == nonce
                    })
            {
                continue;
            }
        }
        if matched.replace(log_index).is_some() {
            return Err(mismatch());
        }
    }
    let log_index = matched.ok_or_else(mismatch)?;
    let finalized = confirmed_head(rpc).await?.number >= height;
    Ok(json!({ "transfer": {
        "transaction": tx, "blockHash": hash, "blockNumber": height,
        "logIndex": log_index, "finalized": finalized
    }}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_deserialization_validates_variants_and_rejects_unknown_fields() {
        let bal: Query = serde_json::from_value(json!({
            "kind": "balance",
            "payer": "0x1111111111111111111111111111111111111111"
        }))
        .unwrap();
        assert!(matches!(bal, Query::Balance { .. }));

        let debit: Query = serde_json::from_value(json!({
            "kind": "debit",
            "payer": "0x1111111111111111111111111111111111111111",
            "payee": "0x0a29D1b5E3064CAca395CC5E687e4736215b5390",
            "nonce": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "amount": 25000,
            "transaction": null,
            "fromBlock": 100
        }))
        .unwrap();
        assert!(matches!(
            debit,
            Query::Debit {
                from_block: Some(100),
                ..
            }
        ));

        // deny_unknown_fields blocks injected RPC URLs or custom tokens.
        let injected = serde_json::from_value::<Query>(json!({
            "kind": "balance",
            "payer": "0x1111111111111111111111111111111111111111",
            "rpcUrl": "https://evil.example"
        }));
        assert!(injected.is_err());
    }

    #[test]
    fn authorization_scan_states_are_distinct() {
        let tx = B256::repeat_byte(0x42);
        assert_ne!(
            AuthorizationScan::NotUsed,
            AuthorizationScan::UsedNotInWindow
        );
        assert_eq!(AuthorizationScan::Found(tx), AuthorizationScan::Found(tx));
    }

    #[test]
    fn reader_rejects_unsupported_stream_type_cleanly() {
        let dummy: u32 = 42;
        let err = reader(&dummy).err().unwrap();
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
    }

    #[test]
    fn mainnet_profile_pins_primary_and_fallback_rpcs_and_classifies_errors() {
        assert_eq!(MAINNET.rpcs.first(), Some(&"https://mainnet.base.org"));
        assert!(MAINNET.rpcs.len() >= 3);
        assert!(MAINNET.rpcs.iter().all(|url| url.starts_with("https://")));
        assert!(matches!(
            classify_query_error(&Stop::failed(
                "The Base transaction does not match this payment"
            )),
            QueryErrorKind::Deterministic
        ));
        assert!(matches!(
            classify_query_error(&Stop::failed("Base finality unavailable")),
            QueryErrorKind::Retryable
        ));
    }
}
