//! Developer tool: a local chain with RAILGUN, test USDC, mock Chainlink
//! `AggregatorV3Interface` price feeds (`ETH/USD` and `USDC/USD`), and a local
//! gasless Test Broadcaster HTTP server for the Cloak wallet engine.
//!
//! `cloak-wallet-testchain --file <path>` starts anvil, deploys RAILGUN, test
//! USDC, and mock Chainlink feeds, starts the loopback Test Broadcaster, writes
//! the test-chain file, prints one ready line and runs until SIGINT, SIGTERM or
//! end of standard input. It then removes the file and stops anvil.

use std::{
    error::Error,
    ffi::OsString,
    fs::File,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::ExitCode,
};

use alloy::{
    hex,
    network::TransactionBuilder,
    primitives::{Address, B256, Bytes, U256, address},
    providers::{DynProvider, Provider, RootProvider},
    rpc::types::TransactionRequest,
    sol,
    sol_types::SolCall,
};

sol! {
    interface TestUsdc {
        function mint(address to, uint256 amount) external;
    }
}
use kohaku_fork_kit::Fork;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
};

type Failure = Box<dyn Error + Send + Sync>;

/// Creation code of `TestUsdc.sol`, compiled with solc 0.8.36 and `--optimize`.
const TEST_USDC: &str = include_str!("TestUsdc.bin");

/// Deterministic local mock Chainlink `AggregatorV3Interface` addresses.
const MOCK_ETH_USD_FEED: Address = address!("0x000000000000000000000000000000000000c1a1");
const MOCK_USDC_USD_FEED: Address = address!("0x000000000000000000000000000000000000c1a2");

/// Standard Anvil test mnemonic used solely for the local test broadcaster's
/// `0zk` fee-receiving address (zero real funds).
const TEST_BROADCASTER_MNEMONIC: &str =
    "test test test test test test test test test test test junk";

/// Anvil's pre-funded, unlocked account #1 (distinct from account #0 used by `Fork` and faucet).
const ANVIL_RELAYER: Address = address!("0x70997970C51812dc3A010C7d01b50e0d17dc79C8");
/// Deterministic mock CoW/Across settlement router address on the local test chain.
const MOCK_SWAP_ROUTER: Address = address!("0x0000000000000000000000000000000000005a01");
/// Deterministic mock Private AI provider deposit escrow on the local test chain (Hop 2 target).
const MOCK_AI_ESCROW: Address = address!("0x000000000000000000000000000000000000a101");

/// 70-byte EVM runtime implementing Chainlink `AggregatorV3Interface`:
/// - `decimals()` (`0x313ce567`) -> `8`
/// - `latestRoundData()` (`0xfeaf968c`) -> `(1, SLOAD(0), block.timestamp, block.timestamp, 1)`
const MOCK_CHAINLINK_RUNTIME_HEX: &str = "0x60003560e01c8063313ce56714601d5763feaf968c14602857600080fd5b600860005260206000f35b60016000526000546020524260405242606052600160805260a06000f3";

fn main() -> ExitCode {
    let Some(file) = file_argument() else {
        eprintln!("usage: cloak-wallet-testchain --file <path>");
        return ExitCode::from(2);
    };
    if let Err(error) = add_foundry_to_path() {
        eprintln!("cloak-wallet-testchain: {error}");
        return ExitCode::FAILURE;
    }
    // Standard output carries only the ready line, so logs go to standard error.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cloak-wallet-testchain: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(&file));
    // A read of standard input cannot be cancelled; do not wait for it.
    runtime.shutdown_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cloak-wallet-testchain: {error}");
            ExitCode::FAILURE
        }
    }
}

fn file_argument() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next(), args.next()) {
        (Some(flag), Some(path), None) if flag == "--file" => Some(PathBuf::from(path)),
        _ => None,
    }
}

/// The app starts helpers with an empty environment, so anvil is also looked for where
/// foundryup installs it.
fn add_foundry_to_path() -> Result<(), std::env::JoinPathsError> {
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::home_dir() {
        paths.push(home.join(".foundry").join("bin"));
    }
    let path: OsString = std::env::join_paths(paths)?;
    // SAFETY: runs before the runtime or any other thread exists.
    unsafe { std::env::set_var("PATH", path) };
    Ok(())
}

async fn run(file: &Path) -> Result<(), Failure> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    let fork = Fork::spawn().await?;
    let provider = fork.provider();
    let deployment_block = provider.get_block_number().await? + 1;
    let railgun = fork.railgun().await?;
    let usdc = deploy_test_usdc(&provider).await?;
    // Install mock Chainlink ETH/USD ($2,500.00) and USDC/USD ($1.00) feeds.
    install_mock_chainlink_feed(&provider, MOCK_ETH_USD_FEED, 250_000_000_000u64).await?;
    install_mock_chainlink_feed(&provider, MOCK_USDC_USD_FEED, 100_000_000u64).await?;

    let broadcaster_keys = cloak_wallet::keys::from_phrase(TEST_BROADCASTER_MNEMONIC)
        .map_err(|_| "failed to derive test broadcaster keys")?;
    let broadcaster_address = broadcaster_keys.railgun.address().to_string();
    let broadcaster_provider = RootProvider::new_http(fork.rpc_url().clone()).erased();
    let (broadcaster_port, broadcaster_task) = spawn_test_broadcaster(
        broadcaster_provider,
        fork.chain_id(),
        railgun.smart_wallet,
        railgun.relay_adapt,
        usdc,
    )
    .await?;

    let port = fork.rpc_url().port().ok_or("anvil reported no port")?;

    let description = serde_json::json!({
        "chainID": fork.chain_id(),
        "rpc": format!("http://127.0.0.1:{port}"),
        "instance": hex::encode(rand::random::<[u8; 8]>()),
        "pool": railgun.smart_wallet.to_checksum(None),
        "relayAdapt": railgun.relay_adapt.to_checksum(None),
        "weth": railgun.weth.to_checksum(None),
        "usdc": usdc.to_checksum(None),
        "deploymentBlock": deployment_block,
        "ethUsdFeed": MOCK_ETH_USD_FEED.to_checksum(None),
        "usdcUsdFeed": MOCK_USDC_USD_FEED.to_checksum(None),
        "broadcasterUrl": format!("http://127.0.0.1:{broadcaster_port}/submit"),
        "broadcasterAddress": broadcaster_address,
        "swapUrl": format!("http://127.0.0.1:{broadcaster_port}"),
        "swapRouter": MOCK_SWAP_ROUTER.to_checksum(None),
        "aiFundUrl": format!("http://127.0.0.1:{broadcaster_port}"),
        "aiEscrow": MOCK_AI_ESCROW.to_checksum(None),
        "aggregatorUrl": format!("http://127.0.0.1:{broadcaster_port}/aggregate"),
    });
    write_atomically(file, &format!("{description}\n"))?;
    println!("Test chain ready on port {port}.");

    let mut stdin = tokio::io::stdin();
    let mut buffer = [0u8; 256];
    let stdin_closed =
        async { while matches!(stdin.read(&mut buffer).await, Ok(read) if read > 0) {} };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
        () = stdin_closed => {}
    }

    broadcaster_task.abort();
    std::fs::remove_file(file)?;
    // Dropping the fork stops anvil.
    drop(fork);
    Ok(())
}

async fn install_mock_chainlink_feed(
    provider: &DynProvider,
    feed: Address,
    answer_8dec: u64,
) -> Result<(), Failure> {
    let _: serde_json::Value = provider
        .raw_request("anvil_setCode".into(), (feed, MOCK_CHAINLINK_RUNTIME_HEX))
        .await?;
    let slot_value = B256::from(U256::from(answer_8dec));
    let _: serde_json::Value = provider
        .raw_request("anvil_setStorageAt".into(), (feed, B256::ZERO, slot_value))
        .await?;
    Ok(())
}

async fn spawn_test_broadcaster(
    provider: DynProvider,
    expected_chain_id: u64,
    pool: Address,
    relay_adapt: Address,
    usdc: Address,
) -> Result<(u16, tokio::task::JoinHandle<()>), Failure> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
    let port = listener.local_addr()?.port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let provider = provider.clone();
            tokio::spawn(async move {
                let _ = handle_broadcaster_conn(
                    stream,
                    provider,
                    expected_chain_id,
                    pool,
                    relay_adapt,
                    usdc,
                )
                .await;
            });
        }
    });
    Ok((port, task))
}

async fn handle_broadcaster_conn(
    mut stream: TcpStream,
    provider: DynProvider,
    expected_chain_id: u64,
    pool: Address,
    relay_adapt: Address,
    usdc: Address,
) -> Result<(), Failure> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 16 * 1024 {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"headers too large"}"#,
            )
            .await?;
            return Ok(());
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let request_line = head.lines().next().unwrap_or("");
    let route = if request_line.starts_with("POST /submit ") {
        "submit"
    } else if request_line.starts_with("POST /quote ") {
        "quote"
    } else if request_line.starts_with("POST /execute ") {
        "execute"
    } else if request_line.starts_with("POST /credit ") {
        "credit"
    } else if request_line.starts_with("POST /sponsor-sweep ") {
        "sponsor-sweep"
    } else if request_line.starts_with("POST /aggregate/ack-only ") {
        "aggregate-ack-only"
    } else if request_line.starts_with("POST /aggregate/corrupt ") {
        "aggregate-corrupt"
    } else if request_line.starts_with("POST /aggregate/wrong-spec ") {
        "aggregate-wrong-spec"
    } else if request_line.starts_with("POST /aggregate ") {
        "aggregate"
    } else {
        write_json(&mut stream, "404 Not Found", r#"{"error":"not found"}"#).await?;
        return Ok(());
    };
    let content_length: usize = head
        .lines()
        .skip(1)
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("content-length") {
                v.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    if content_length == 0 || content_length > 1024 * 1024 {
        write_json(
            &mut stream,
            "400 Bad Request",
            r#"{"error":"invalid content-length"}"#,
        )
        .await?;
        return Ok(());
    }
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = &buf[header_end..header_end + content_length];
    let payload: serde_json::Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(_) => {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"invalid json"}"#,
            )
            .await?;
            return Ok(());
        }
    };
    if matches!(
        route,
        "aggregate" | "aggregate-ack-only" | "aggregate-corrupt" | "aggregate-wrong-spec"
    ) {
        let param = &payload["params"][0];
        let profile_id = param["profileId"].as_str().unwrap_or("");
        let spec_digest_hex = param["specDigestHex"].as_str().unwrap_or("");
        let deps_hash_hex = param["depsHashHex"].as_str().unwrap_or("");
        if profile_id.is_empty() || spec_digest_hex.is_empty() || deps_hash_hex.is_empty() {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"missing proof wrapper fields"}}"#,
            )
            .await?;
            return Ok(());
        }
        let spec = if profile_id.starts_with("daisugi") {
            cloak_lean_interop::spec_profile::SpecFingerprint::daisugi_devnet_0()
        } else if profile_id.starts_with("ethrex") {
            cloak_lean_interop::spec_profile::SpecFingerprint::ethrex_eip8288_candidate(
                expected_chain_id,
            )
        } else {
            cloak_lean_interop::spec_profile::SpecFingerprint::leanpcs_draft_pr15(
                expected_chain_id,
            )
        };
        let (ack_profile, ack_spec_hex, returned_agg, covered) = match route {
            "aggregate-ack-only" => (
                profile_id.to_string(),
                spec_digest_hex.to_string(),
                serde_json::Value::Null,
                serde_json::json!([]),
            ),
            "aggregate-corrupt" => (
                profile_id.to_string(),
                spec_digest_hex.to_string(),
                serde_json::Value::String(format!("0x{}", hex::encode([0xeeu8; 64]))),
                serde_json::json!([deps_hash_hex]),
            ),
            "aggregate-wrong-spec" => (
                "wrong-spec-drift-9999".to_string(),
                format!("0x{}", hex::encode([0x99u8; 32])),
                serde_json::Value::Null,
                serde_json::json!([]),
            ),
            _ => {
                let agg_hex = cloak_lean_interop::aggregator::build_mock_aggregate_proof_hex(
                    &spec,
                    &[deps_hash_hex.to_string()],
                    b"testchain-honest-aggregate",
                );
                (
                    profile_id.to_string(),
                    spec_digest_hex.to_string(),
                    serde_json::Value::String(agg_hex),
                    serde_json::json!([deps_hash_hex]),
                )
            }
        };
        let resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "receiptId": format!("tc-agg-{}", hex::encode(rand::random::<[u8; 6]>())),
                "profileId": ack_profile,
                "specDigestHex": ack_spec_hex,
                "depsHashHex": deps_hash_hex,
                "returnedAggregateHex": returned_agg,
                "coveredDepsHashesHex": covered,
            }
        })
        .to_string();
        write_json(&mut stream, "200 OK", &resp).await?;
        return Ok(());
    }
    if route == "quote" {
        let sell_token = payload["sellToken"].as_str().unwrap_or("USDC");
        let buy_token = payload["buyToken"].as_str().unwrap_or("ETH");
        let sell_dec = payload["sellAmountDecimal"].as_str().unwrap_or("0");
        let sell_e8 =
            cloak_wallet::phase3_swap_ai::parse_decimal_to_units(sell_dec, 8).unwrap_or(0);
        if sell_e8 == 0 {
            write_json(&mut stream, "400 Bad Request", r#"{"error":"zero amount"}"#).await?;
            return Ok(());
        }
        // Mock Chainlink-aligned rate: ETH = $2,500, USDC = $1, 0.30% fee.
        let fee_e8 = sell_e8.saturating_mul(30).div_ceil(10_000);
        let net_e8 = sell_e8.saturating_sub(fee_e8);
        let buy_e8 = match (
            sell_token.to_ascii_uppercase().as_str(),
            buy_token.to_ascii_uppercase().as_str(),
        ) {
            ("USDC", "ETH" | "WETH") => net_e8 / 2_500,
            ("ETH" | "WETH", "USDC") => net_e8.saturating_mul(2_500),
            _ => net_e8,
        };
        let resp = serde_json::json!({
            "expectedBuyAmountDecimal": cloak_wallet::phase3_swap_ai::format_units_decimal(buy_e8, 8),
            "feeDecimal": cloak_wallet::phase3_swap_ai::format_units_decimal(fee_e8, 8),
            "priceImpactBps": 12,
            "routerAddress": MOCK_SWAP_ROUTER.to_checksum(None),
        })
        .to_string();
        write_json(&mut stream, "200 OK", &resp).await?;
        return Ok(());
    }
    if route == "sponsor-sweep" {
        let Some(ephemeral) = payload["ephemeralAddress"]
            .as_str()
            .and_then(|s| s.parse::<Address>().ok())
        else {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"invalid ephemeral address"}"#,
            )
            .await?;
            return Ok(());
        };
        let tx = TransactionRequest::default()
            .from(ANVIL_RELAYER)
            .to(ephemeral)
            .value(U256::from(20_000_000_000_000_000u128));
        match provider.send_transaction(tx).await {
            Ok(pending) => {
                let _ = pending.get_receipt().await;
                write_json(&mut stream, "200 OK", r#"{"ok":true}"#).await?;
            }
            Err(err) => {
                let resp =
                    serde_json::json!({ "error": format!("sponsor failed: {err}") }).to_string();
                write_json(&mut stream, "502 Bad Gateway", &resp).await?;
            }
        }
        return Ok(());
    }
    if route == "execute" {
        let valid = payload["quoteId"].as_str().is_some_and(|s| !s.is_empty())
            && payload["exactQuoteSha256"]
                .as_str()
                .is_some_and(|s| s.len() == 64)
            && payload["isolatedTorCircuitId"]
                .as_str()
                .is_some_and(|s| !s.is_empty());
        let Some(tx_hash) = payload["txHash"]
            .as_str()
            .and_then(|s| s.parse::<B256>().ok())
        else {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"invalid txHash"}"#,
            )
            .await?;
            return Ok(());
        };
        let Some(recipient) = payload["recipient"]
            .as_str()
            .and_then(|s| s.parse::<Address>().ok())
        else {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"invalid recipient"}"#,
            )
            .await?;
            return Ok(());
        };
        if !valid {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"missing execution fields"}"#,
            )
            .await?;
            return Ok(());
        }
        // Independently verify the real on-chain unshield receipt on Anvil before settling!
        let Ok(Some(receipt)) = provider.get_transaction_receipt(tx_hash).await else {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"unshield tx receipt not found on chain"}"#,
            )
            .await?;
            return Ok(());
        };
        if !receipt.status() {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"unshield tx reverted"}"#,
            )
            .await?;
            return Ok(());
        }
        let sell_token = payload["sellToken"].as_str().unwrap_or("USDC");
        let buy_token = payload["buyToken"].as_str().unwrap_or("ETH");
        let sell_dec = payload["sellAmountDecimal"].as_str().unwrap_or("0");
        let min_buy_dec = payload["minBuyAmountDecimal"].as_str().unwrap_or("0");
        let sell_e8 =
            cloak_wallet::phase3_swap_ai::parse_decimal_to_units(sell_dec, 8).unwrap_or(0);
        let min_buy_e8 =
            cloak_wallet::phase3_swap_ai::parse_decimal_to_units(min_buy_dec, 8).unwrap_or(0);
        let fee_e8 = sell_e8.saturating_mul(30).div_ceil(10_000);
        let net_e8 = sell_e8.saturating_sub(fee_e8);
        let buy_e8 = match (
            sell_token.to_ascii_uppercase().as_str(),
            buy_token.to_ascii_uppercase().as_str(),
        ) {
            ("USDC", "ETH" | "WETH") => net_e8 / 2_500,
            ("ETH" | "WETH", "USDC") => net_e8.saturating_mul(2_500),
            _ => net_e8,
        };
        if buy_e8 == 0 || buy_e8 < min_buy_e8 {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"settlement output below minBuyAmount"}"#,
            )
            .await?;
            return Ok(());
        }
        // Deliver REAL buy token on-chain on Anvil to the recipient!
        let settle_tx = if matches!(buy_token.to_ascii_uppercase().as_str(), "ETH" | "WETH") {
            let buy_wei = U256::from(buy_e8) * U256::from(10_000_000_000u64);
            TransactionRequest::default()
                .from(ANVIL_RELAYER)
                .to(recipient)
                .value(buy_wei)
        } else {
            let buy_usdc = U256::from(buy_e8 / 100);
            let call = TestUsdc::mintCall {
                to: recipient,
                amount: buy_usdc,
            }
            .abi_encode();
            TransactionRequest::default()
                .from(ANVIL_RELAYER)
                .to(usdc)
                .input(call.into())
        };
        match provider.send_transaction(settle_tx).await {
            Ok(pending) => {
                let hash = format!("{:#x}", pending.tx_hash());
                let _ = pending.get_receipt().await;
                let resp = serde_json::json!({
                    "ok": true,
                    "settlementTxHash": hash,
                    "deliveredAmountDecimal": cloak_wallet::phase3_swap_ai::format_units_decimal(buy_e8, 8),
                })
                .to_string();
                write_json(&mut stream, "200 OK", &resp).await?;
            }
            Err(err) => {
                let resp =
                    serde_json::json!({ "error": format!("settlement failed: {err}") }).to_string();
                write_json(&mut stream, "502 Bad Gateway", &resp).await?;
            }
        }
        return Ok(());
    }
    if route == "credit" {
        let valid = payload["quoteId"].as_str().is_some_and(|s| !s.is_empty())
            && payload["exactQuoteSha256"]
                .as_str()
                .is_some_and(|s| s.len() == 64)
            && payload["txHash"]
                .as_str()
                .is_some_and(|s| s.starts_with("0x"))
            && payload["isolatedTorCircuitId"]
                .as_str()
                .is_some_and(|s| !s.is_empty());
        if !valid {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"missing execution fields"}"#,
            )
            .await?;
            return Ok(());
        }
        write_json(&mut stream, "200 OK", r#"{"ok":true}"#).await?;
        return Ok(());
    }
    let chain_id = payload["chainId"].as_u64().unwrap_or(0);
    let to: Address = match payload["to"].as_str().and_then(|s| s.parse().ok()) {
        Some(addr) => addr,
        None => {
            write_json(&mut stream, "400 Bad Request", r#"{"error":"invalid to"}"#).await?;
            return Ok(());
        }
    };
    let data: Bytes = match payload["data"]
        .as_str()
        .and_then(|s| s.parse::<Bytes>().ok())
    {
        Some(bytes) if !bytes.is_empty() => bytes,
        _ => {
            write_json(
                &mut stream,
                "400 Bad Request",
                r#"{"error":"invalid data"}"#,
            )
            .await?;
            return Ok(());
        }
    };
    if chain_id != expected_chain_id || (to != pool && to != relay_adapt) {
        write_json(
            &mut stream,
            "400 Bad Request",
            r#"{"error":"wrong chain or contract"}"#,
        )
        .await?;
        return Ok(());
    }
    let tx = TransactionRequest::default()
        .from(ANVIL_RELAYER)
        .to(to)
        .input(data.into());
    let estimated_gas = match provider.estimate_gas(tx.clone()).await {
        Ok(gas) => gas.saturating_add(gas / 4),
        Err(err) => {
            let resp =
                serde_json::json!({ "error": format!("estimate_gas failed: {err}") }).to_string();
            write_json(&mut stream, "400 Bad Request", &resp).await?;
            return Ok(());
        }
    };
    let tx = tx.with_gas_limit(estimated_gas);
    match provider.send_transaction(tx).await {
        Ok(pending) => {
            let hash = format!("{:#x}", pending.tx_hash());
            let resp = serde_json::json!({ "txHash": hash }).to_string();
            write_json(&mut stream, "200 OK", &resp).await?;
        }
        Err(err) => {
            let resp =
                serde_json::json!({ "error": format!("broadcast failed: {err}") }).to_string();
            write_json(&mut stream, "502 Bad Gateway", &resp).await?;
        }
    }
    Ok(())
}

async fn write_json(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

/// The app watches the folder for adds, removes and renames, so the file appears complete: it is
/// written to a temporary file in the same folder, flushed to disk and renamed into place.
fn write_atomically(file: &Path, contents: &str) -> std::io::Result<()> {
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let mut out = File::create(&temporary)?;
    out.write_all(contents.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(&temporary, file)
}

async fn deploy_test_usdc(provider: &DynProvider) -> Result<Address, Failure> {
    let code: Bytes = TEST_USDC.trim().parse()?;
    let receipt = provider
        .send_transaction(TransactionRequest::default().with_deploy_code(code))
        .await?
        .get_receipt()
        .await?;
    Ok(receipt
        .contract_address
        .ok_or("the test USDC deployment returned no address")?)
}
