//! Developer tool: local Anvil chain with RAILGUN, test USDC, mock Chainlink
//! `AggregatorV3Interface` feeds, and a loopback Test Broadcaster / Swap / AI / Aggregator server.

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
use cloak_wallet::phase3_swap_ai::{format_units_decimal, parse_decimal_to_units};
use kohaku_fork_kit::Fork;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
};

sol! {
    interface TestUsdc {
        function mint(address to, uint256 amount) external;
    }
}

type Failure = Box<dyn Error + Send + Sync>;

const TEST_USDC: &str = include_str!("TestUsdc.bin");
const MOCK_ETH_USD_FEED: Address = address!("0x000000000000000000000000000000000000c1a1");
const MOCK_USDC_USD_FEED: Address = address!("0x000000000000000000000000000000000000c1a2");
const TEST_BROADCASTER_MNEMONIC: &str =
    "test test test test test test test test test test test junk";
const ANVIL_RELAYER: Address = address!("0x70997970C51812dc3A010C7d01b50e0d17dc79C8");
const MOCK_SWAP_ROUTER: Address = address!("0x0000000000000000000000000000000000005a01");
const MOCK_AI_ESCROW: Address = address!("0x000000000000000000000000000000000000a101");
const MOCK_CHAINLINK_RUNTIME_HEX: &str = "0x60003560e01c8063313ce56714601d5763feaf968c14602857600080fd5b600860005260206000f35b60016000526000546020524260405242606052600160805260a06000f3";

fn main() -> ExitCode {
    let Some(file) = file_argument() else {
        eprintln!("usage: cloak-wallet-testchain --file <path>");
        return ExitCode::from(2);
    };
    if let Err(err) = add_foundry_to_path() {
        eprintln!("cloak-wallet-testchain: {err}");
        return ExitCode::FAILURE;
    }
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();

    let Ok(runtime) = tokio::runtime::Runtime::new() else {
        eprintln!("cloak-wallet-testchain: failed to start runtime");
        return ExitCode::FAILURE;
    };
    let result = runtime.block_on(run(&file));
    runtime.shutdown_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("cloak-wallet-testchain: {err}");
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

fn add_foundry_to_path() -> Result<(), std::env::JoinPathsError> {
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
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
    let stdin_closed = async { while matches!(stdin.read(&mut buffer).await, Ok(n) if n > 0) {} };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
        () = stdin_closed => {}
    }

    broadcaster_task.abort();
    std::fs::remove_file(file)?;
    drop(fork);
    Ok(())
}

async fn install_mock_chainlink_feed(provider: &DynProvider, feed: Address, answer_8dec: u64) -> Result<(), Failure> {
    let _: serde_json::Value = provider.raw_request("anvil_setCode".into(), (feed, MOCK_CHAINLINK_RUNTIME_HEX)).await?;
    let _: serde_json::Value = provider
        .raw_request("anvil_setStorageAt".into(), (feed, B256::ZERO, B256::from(U256::from(answer_8dec))))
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
        while let Ok((stream, _)) = listener.accept().await {
            let provider = provider.clone();
            tokio::spawn(async move {
                let _ = handle_broadcaster_conn(stream, provider, expected_chain_id, pool, relay_adapt, usdc).await;
            });
        }
    });
    Ok((port, task))
}

fn mock_swap_output_e8(sell_token: &str, buy_token: &str, sell_e8: u128) -> (u128, u128) {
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
    (fee_e8, buy_e8)
}

async fn bad_req(stream: &mut TcpStream, msg: &str) -> Result<(), Failure> {
    write_json(stream, "400 Bad Request", &serde_json::json!({ "error": msg }).to_string()).await?;
    Ok(())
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
            return bad_req(&mut stream, "headers too large").await;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut req_parts = head.lines().next().unwrap_or("").split_whitespace();
    let route = match (req_parts.next(), req_parts.next()) {
        (Some("POST"), Some("/submit")) => "submit",
        (Some("POST"), Some("/quote")) => "quote",
        (Some("POST"), Some("/execute")) => "execute",
        (Some("POST"), Some("/credit")) => "credit",
        (Some("POST"), Some("/sponsor-sweep")) => "sponsor-sweep",
        (Some("POST"), Some("/aggregate/ack-only")) => "aggregate-ack-only",
        (Some("POST"), Some("/aggregate/corrupt")) => "aggregate-corrupt",
        (Some("POST"), Some("/aggregate/wrong-spec")) => "aggregate-wrong-spec",
        (Some("POST"), Some("/aggregate")) => "aggregate",
        _ => {
            write_json(&mut stream, "404 Not Found", r#"{"error":"not found"}"#).await?;
            return Ok(());
        }
    };
    let content_length: usize = head
        .lines()
        .skip(1)
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok())?
        })
        .unwrap_or(0);
    if content_length == 0 || content_length > 1024 * 1024 {
        return bad_req(&mut stream, "invalid content-length").await;
    }
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&buf[header_end..header_end + content_length]) else {
        return bad_req(&mut stream, "invalid json").await;
    };

    match route {
        "aggregate" | "aggregate-ack-only" | "aggregate-corrupt" | "aggregate-wrong-spec" => {
            let p = &payload["params"][0];
            let (profile_id, spec_digest, deps_hash) = (
                p["profileId"].as_str().unwrap_or(""),
                p["specDigestHex"].as_str().unwrap_or(""),
                p["depsHashHex"].as_str().unwrap_or(""),
            );
            if profile_id.is_empty() || spec_digest.is_empty() || deps_hash.is_empty() {
                write_json(&mut stream, "400 Bad Request", r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"missing proof wrapper fields"}}"#).await?;
                return Ok(());
            }
            let spec = if profile_id.starts_with("daisugi") {
                cloak_lean_interop::spec_profile::SpecFingerprint::daisugi_devnet_0()
            } else if profile_id.starts_with("ethrex") {
                cloak_lean_interop::spec_profile::SpecFingerprint::ethrex_eip8288_candidate(expected_chain_id)
            } else {
                cloak_lean_interop::spec_profile::SpecFingerprint::leanpcs_draft_pr15(expected_chain_id)
            };
            let (ack_profile, ack_spec, returned_agg, covered) = match route {
                "aggregate-ack-only" => (profile_id.to_string(), spec_digest.to_string(), serde_json::Value::Null, serde_json::json!([])),
                "aggregate-corrupt" => (profile_id.to_string(), spec_digest.to_string(), serde_json::json!(format!("0x{}", hex::encode([0xeeu8; 64]))), serde_json::json!([deps_hash])),
                "aggregate-wrong-spec" => ("wrong-spec-drift-9999".to_string(), format!("0x{}", hex::encode([0x99u8; 32])), serde_json::Value::Null, serde_json::json!([])),
                _ => {
                    let agg = cloak_lean_interop::aggregator::build_mock_aggregate_proof_hex(&spec, &[deps_hash.to_string()], b"testchain-honest-aggregate");
                    (profile_id.to_string(), spec_digest.to_string(), serde_json::Value::String(agg), serde_json::json!([deps_hash]))
                }
            };
            let resp = serde_json::json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "receiptId": format!("tc-agg-{}", hex::encode(rand::random::<[u8; 6]>())),
                    "profileId": ack_profile, "specDigestHex": ack_spec, "depsHashHex": deps_hash,
                    "returnedAggregateHex": returned_agg, "coveredDepsHashesHex": covered,
                }
            }).to_string();
            write_json(&mut stream, "200 OK", &resp).await?;
        }
        "quote" => {
            let sell_e8 = parse_decimal_to_units(payload["sellAmountDecimal"].as_str().unwrap_or("0"), 8).unwrap_or(0);
            if sell_e8 == 0 {
                return bad_req(&mut stream, "zero amount").await;
            }
            let (fee_e8, buy_e8) = mock_swap_output_e8(
                payload["sellToken"].as_str().unwrap_or("USDC"),
                payload["buyToken"].as_str().unwrap_or("ETH"),
                sell_e8,
            );
            let resp = serde_json::json!({
                "expectedBuyAmountDecimal": format_units_decimal(buy_e8, 8),
                "feeDecimal": format_units_decimal(fee_e8, 8),
                "priceImpactBps": 12,
                "routerAddress": MOCK_SWAP_ROUTER.to_checksum(None),
            }).to_string();
            write_json(&mut stream, "200 OK", &resp).await?;
        }
        "sponsor-sweep" => {
            let Some(ephemeral) = payload["ephemeralAddress"].as_str().and_then(|s| s.parse::<Address>().ok()) else {
                return bad_req(&mut stream, "invalid ephemeral address").await;
            };
            let tx = TransactionRequest::default().from(ANVIL_RELAYER).to(ephemeral).value(U256::from(20_000_000_000_000_000u128));
            match provider.send_transaction(tx).await {
                Ok(pending) => {
                    let _ = pending.get_receipt().await;
                    write_json(&mut stream, "200 OK", r#"{"ok":true}"#).await?;
                }
                Err(err) => write_json(&mut stream, "502 Bad Gateway", &serde_json::json!({ "error": format!("sponsor failed: {err}") }).to_string()).await?,
            }
        }
        "execute" => {
            let valid = payload["quoteId"].as_str().is_some_and(|s| !s.is_empty())
                && payload["exactQuoteSha256"].as_str().is_some_and(|s| s.len() == 64)
                && payload["isolatedTorCircuitId"].as_str().is_some_and(|s| !s.is_empty());
            let Some(tx_hash) = payload["txHash"].as_str().and_then(|s| s.parse::<B256>().ok()) else {
                return bad_req(&mut stream, "invalid txHash").await;
            };
            let Some(recipient) = payload["recipient"].as_str().and_then(|s| s.parse::<Address>().ok()) else {
                return bad_req(&mut stream, "invalid recipient").await;
            };
            if !valid {
                return bad_req(&mut stream, "missing execution fields").await;
            }
            let Ok(Some(receipt)) = provider.get_transaction_receipt(tx_hash).await else {
                return bad_req(&mut stream, "unshield tx receipt not found on chain").await;
            };
            if !receipt.status() {
                return bad_req(&mut stream, "unshield tx reverted").await;
            }
            let buy_token = payload["buyToken"].as_str().unwrap_or("ETH");
            let sell_e8 = parse_decimal_to_units(payload["sellAmountDecimal"].as_str().unwrap_or("0"), 8).unwrap_or(0);
            let min_buy_e8 = parse_decimal_to_units(payload["minBuyAmountDecimal"].as_str().unwrap_or("0"), 8).unwrap_or(0);
            let (_, buy_e8) = mock_swap_output_e8(payload["sellToken"].as_str().unwrap_or("USDC"), buy_token, sell_e8);
            if buy_e8 == 0 || buy_e8 < min_buy_e8 {
                return bad_req(&mut stream, "settlement output below minBuyAmount").await;
            }
            let settle_tx = if matches!(buy_token.to_ascii_uppercase().as_str(), "ETH" | "WETH") {
                TransactionRequest::default().from(ANVIL_RELAYER).to(recipient).value(U256::from(buy_e8) * U256::from(10_000_000_000u64))
            } else {
                let call = TestUsdc::mintCall { to: recipient, amount: U256::from(buy_e8 / 100) }.abi_encode();
                TransactionRequest::default().from(ANVIL_RELAYER).to(usdc).input(call.into())
            };
            match provider.send_transaction(settle_tx).await {
                Ok(pending) => {
                    let hash = format!("{:#x}", pending.tx_hash());
                    let _ = pending.get_receipt().await;
                    let resp = serde_json::json!({
                        "ok": true, "settlementTxHash": hash,
                        "deliveredAmountDecimal": format_units_decimal(buy_e8, 8),
                    }).to_string();
                    write_json(&mut stream, "200 OK", &resp).await?;
                }
                Err(err) => write_json(&mut stream, "502 Bad Gateway", &serde_json::json!({ "error": format!("settlement failed: {err}") }).to_string()).await?,
            }
        }
        "credit" => {
            let valid = payload["quoteId"].as_str().is_some_and(|s| !s.is_empty())
                && payload["exactQuoteSha256"].as_str().is_some_and(|s| s.len() == 64)
                && payload["txHash"].as_str().is_some_and(|s| s.starts_with("0x"))
                && payload["isolatedTorCircuitId"].as_str().is_some_and(|s| !s.is_empty());
            if !valid {
                return bad_req(&mut stream, "missing execution fields").await;
            }
            write_json(&mut stream, "200 OK", r#"{"ok":true}"#).await?;
        }
        _ => {
            let chain_id = payload["chainId"].as_u64().unwrap_or(0);
            let Some(to) = payload["to"].as_str().and_then(|s| s.parse::<Address>().ok()) else {
                return bad_req(&mut stream, "invalid to").await;
            };
            let Some(data) = payload["data"].as_str().and_then(|s| s.parse::<Bytes>().ok()).filter(|b| !b.is_empty()) else {
                return bad_req(&mut stream, "invalid data").await;
            };
            if chain_id != expected_chain_id || (to != pool && to != relay_adapt) {
                return bad_req(&mut stream, "wrong chain or contract").await;
            }
            let tx = TransactionRequest::default().from(ANVIL_RELAYER).to(to).input(data.into());
            let estimated_gas = match provider.estimate_gas(tx.clone()).await {
                Ok(gas) => gas.saturating_add(gas / 4),
                Err(err) => return bad_req(&mut stream, &format!("estimate_gas failed: {err}")).await,
            };
            match provider.send_transaction(tx.with_gas_limit(estimated_gas)).await {
                Ok(pending) => {
                    write_json(&mut stream, "200 OK", &serde_json::json!({ "txHash": format!("{:#x}", pending.tx_hash()) }).to_string()).await?;
                }
                Err(err) => {
                    write_json(&mut stream, "502 Bad Gateway", &serde_json::json!({ "error": format!("broadcast failed: {err}") }).to_string()).await?;
                }
            }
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

fn write_atomically(file: &Path, contents: &str) -> std::io::Result<()> {
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut out = File::create(&tmp)?;
    out.write_all(contents.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(&tmp, file)
}

async fn deploy_test_usdc(provider: &DynProvider) -> Result<Address, Failure> {
    let code: Bytes = TEST_USDC.trim().parse()?;
    let receipt = provider
        .send_transaction(TransactionRequest::default().with_deploy_code(code))
        .await?
        .get_receipt()
        .await?;
    Ok(receipt.contract_address.ok_or("the test USDC deployment returned no address")?)
}
