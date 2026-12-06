//! RailOxide Phase 4A — Deterministic 5-Vector Shielded Wallet Chaos Harness.
//!
//! Strictly isolated to `CARGO_TARGET_TMPDIR` temp directories, the local Anvil
//! `cloak-wallet-testchain`, and ephemeral `127.0.0.1:0` local mock servers.
//! ZERO mainnet funds, ZERO live user profiles, ZERO external network calls.
//!
//! Vectors covered:
//! 1. Mid-proof / mid-save `SIGKILL` & `.state2` (`CSW2` AEAD) bit-flip / truncation corruption.
//! 2. Hostile RPC quorum divergence, hostile Chainlink oracle payloads, abusive / hung
//!    broadcasters, tampered `exactQuoteSha256`, and cross-restart replay protection.
//! 3. Stale, future-skewed, expired, and clock-rollback / unbounded-TTL quote attacks.
//! 4. Tor proxy socket drops & clearnet leak containment (`HTTPS_PROXY` enforcement).
//! 5. Ephemeral AI vault sweep containment (strictly `0zk` pool, never main EOA or arbitrary `to`).

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use alloy::{
    eips::BlockId,
    primitives::{Address, I256, U256, Uint, address},
    providers::{DynProvider, Provider, RootProvider},
    rpc::types::TransactionRequest,
    sol,
    sol_types::SolCall,
};
use cloak_wallet::{
    phase3_swap_ai::{
        compute_ai_fund_quote_sha256, compute_swap_quote_sha256, verify_ai_fund_execute,
        verify_oracle_reference, verify_swap_execute, verify_swap_quote,
    },
    protocol::{
        ChainlinkOracleReference, PrivateAIFundingExecuteRequest, PrivateAIFundingQuote,
        PrivateSwapQuote, PrivateSwapQuoteRequest,
    },
};
use serde_json::{Value, json};

sol! {
    function balanceOf(address owner) external view returns (uint256);
    function latestRoundData() external view returns (
        uint80 roundId,
        int256 answer,
        uint256 startedAt,
        uint256 updatedAt,
        uint80 answeredInRound
    );
}

const THIRD: Address = address!("0x1111111111111111111111111111111111111111");

fn binary(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_cloak-wallet")).with_file_name(name);
    assert!(
        path.exists(),
        "build the whole workspace first: {name} is missing"
    );
    path
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("chaos-{name}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Restores writable permissions on drop so temporary folders clean up even if a test fails.
struct ChmodGuard {
    paths: Vec<(PathBuf, u32)>,
}

impl ChmodGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn set_mode(&mut self, path: impl AsRef<Path>, new_mode: u32, restore_mode: u32) {
        let p = path.as_ref().to_path_buf();
        fs::set_permissions(&p, fs::Permissions::from_mode(new_mode)).unwrap();
        self.paths.push((p, restore_mode));
    }
}

impl Drop for ChmodGuard {
    fn drop(&mut self) {
        for (path, mode) in self.paths.iter().rev() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(*mode));
        }
    }
}

struct TestChain {
    child: Child,
    input: Option<ChildStdin>,
    file: PathBuf,
    description: Value,
}

impl TestChain {
    fn start(folder: &Folder) -> Self {
        let file = PathBuf::from(folder.join("testchain.json"));
        let mut child = Command::new(binary("cloak-wallet-testchain"))
            .arg("--file")
            .arg(&file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert!(ready.contains("ready"), "the test chain did not start");
        let description = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        Self {
            input: child.stdin.take(),
            child,
            file,
            description,
        }
    }

    fn network(&self) -> Value {
        json!({"chainID": 31337, "rpc": self.description["rpc"], "testChain": self.description})
    }

    fn usdc(&self) -> Address {
        self.description["usdc"].as_str().unwrap().parse().unwrap()
    }

    fn anvil_port(&self) -> u16 {
        self.description["rpc"]
            .as_str()
            .unwrap()
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    fn stop(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
        assert!(!self.file.exists(), "the test chain left its file behind");
    }
}

impl Drop for TestChain {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

struct Chain {
    runtime: tokio::runtime::Runtime,
    provider: DynProvider,
}

impl Chain {
    fn new(test_chain: &TestChain) -> Self {
        let url = test_chain.description["rpc"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        Self {
            runtime: tokio::runtime::Runtime::new().unwrap(),
            provider: RootProvider::new_http(url).erased(),
        }
    }

    fn transaction_count(&self, owner: Address) -> u64 {
        self.runtime
            .block_on(async { self.provider.get_transaction_count(owner).latest().await })
            .unwrap()
    }

    fn token_balance(&self, token: Address, owner: Address) -> U256 {
        let call = TransactionRequest::default()
            .to(token)
            .input(balanceOfCall { owner }.abi_encode().into());
        let output = self
            .runtime
            .block_on(async { self.provider.call(call).block(BlockId::latest()).await })
            .unwrap();
        balanceOfCall::abi_decode_returns(&output).unwrap()
    }

    fn latest_block_timestamp(&self) -> u64 {
        self.runtime
            .block_on(async {
                self.provider
                    .get_block_by_number(alloy::eips::BlockNumberOrTag::Latest)
                    .await
            })
            .unwrap()
            .unwrap()
            .header
            .timestamp
    }
}

struct Engine {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

type Answer = (Vec<(Duration, Value)>, Result<Value, (String, String)>);

impl Engine {
    fn start() -> Self {
        Self::start_with_env(&[])
    }

    fn start_with_env(envs: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(binary("cloak-wallet"));
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    fn send_raw_line(&mut self, request: &Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
    }

    fn read_next_json(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = self.output.read_line(&mut line).unwrap();
        if n == 0 {
            return None;
        }
        Some(serde_json::from_str(&line).unwrap())
    }

    fn call(&mut self, request: &Value) -> Answer {
        self.send_raw_line(request);
        let sent = Instant::now();
        let mut progress = Vec::new();
        loop {
            let mut value = self.read_next_json().expect("the engine stopped");
            if let Some(step) = value.get_mut("progress") {
                progress.push((sent.elapsed(), step.take()));
            } else if let Some(ok) = value.get_mut("ok") {
                return (progress, Ok(ok.take()));
            } else {
                let error = &value["error"];
                let text = |field: &str| error[field].as_str().unwrap().to_owned();
                return (progress, Err((text("code"), text("message"))));
            }
        }
    }

    fn ok(&mut self, request: Value) -> Value {
        match self.call(&request).1 {
            Ok(value) => value,
            Err((code, message)) => panic!("{} failed: {code}: {message}", request["op"]),
        }
    }

    fn refused(&mut self, request: Value) -> (String, String) {
        match self.call(&request).1 {
            Ok(value) => panic!("{} was not refused: {value}", request["op"]),
            Err(error) => error,
        }
    }

    fn phrase(&mut self) -> String {
        self.ok(json!({"op": "phrase"}))["phrase"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn open(&mut self, secret: Value, network: Value, folder: &str) -> Value {
        self.ok(
            json!({"op": "open", "secret": secret, "network": network, "stateDirectory": folder}),
        )
    }

    fn finish(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }

    fn sigkill(mut self) {
        self.child.kill().unwrap();
        let _ = self.child.wait();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn amount(value: &Value) -> U256 {
    value.as_str().unwrap().parse().unwrap()
}

fn private<'a>(snapshot: &'a Value, token: &str) -> &'a Value {
    snapshot["private"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["token"] == token)
        .unwrap_or_else(|| panic!("no private row for {token}"))
}

fn quote_and_send(engine: &mut Engine, action: Value) -> (Value, Value) {
    let quote = engine.ok(json!({"op": "quote", "action": action}));
    let sent = engine.ok(json!({"op": "send", "quote": quote}));
    (quote, sent)
}

fn find_state2_file(dir: &str) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|e| e.to_str()) == Some("state2"))
        .expect("expected opaque .state2 file in state directory")
}

/// Seeds a zero-ETH shielded wallet (`Wallet B`) funded privately with `amount_usdc` from `Wallet A`.
fn seed_zero_eth_shielded_wallet(
    test_chain: &TestChain,
    folder: &Folder,
    tag: &str,
    amount_usdc: &str,
) -> (String, Address, String, String) {
    let usdc = test_chain.usdc().to_checksum(None);
    let mut wallet_a = Engine::start();
    let phrase_a = wallet_a.phrase();
    wallet_a.open(
        json!({"phrase": phrase_a}),
        test_chain.network(),
        &folder.join(&format!("{tag}-a")),
    );
    wallet_a.ok(json!({"op": "faucet"}));
    quote_and_send(
        &mut wallet_a,
        json!({"kind": "deposit", "token": usdc, "amount": "100000000"}),
    );

    let dir_b = folder.join(&format!("{tag}-b"));
    let mut wallet_b = Engine::start();
    let phrase_b = wallet_b.phrase();
    let opened_b = wallet_b.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let owner_b: Address = opened_b["publicAddress"].as_str().unwrap().parse().unwrap();
    let addr_b = opened_b["privateAddress"].as_str().unwrap().to_owned();

    quote_and_send(
        &mut wallet_a,
        json!({"kind": "send", "token": usdc, "amount": amount_usdc, "to": addr_b}),
    );
    wallet_a.finish();

    let synced = wallet_b.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced, &usdc)["available"], amount_usdc);
    wallet_b.finish();

    (phrase_b, owner_b, addr_b, dir_b)
}

// MARK: - Local Chaos Servers (Strictly 127.0.0.1:0)

#[derive(Clone, Default)]
struct ChaosRpcPolicy {
    block_number_delta: Option<i64>,
    spoof_block_timestamp_delta: Option<i64>,
    spoof_balance_hex: Option<String>,
    /// Per-feed `(feed_addr_lowercase, (round_id, answer, started_at, updated_at, answered_in_round))`
    /// overrides returned for Chainlink `latestRoundData()`.
    chainlink_round_overrides: Vec<(String, (u64, i128, u64, u64, u64))>,
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_len: usize = head
        .lines()
        .skip(1)
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[header_end..buf.len().min(header_end + content_len)].to_vec();
    Some((head, body))
}

fn write_http_json(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn forward_json_rpc(target_port: u16, body: &[u8]) -> Option<Value> {
    let mut upstream = TcpStream::connect(("127.0.0.1", target_port)).ok()?;
    let forward = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    upstream.write_all(forward.as_bytes()).ok()?;
    upstream.write_all(body).ok()?;
    let mut reply = Vec::new();
    upstream.read_to_end(&mut reply).ok()?;
    let pos = reply.windows(4).position(|w| w == b"\r\n\r\n")?;
    serde_json::from_slice(&reply[pos + 4..]).ok()
}

fn encode_chainlink_round(
    round_id: u64,
    answer: i128,
    started_at: u64,
    updated_at: u64,
    answered_in_round: u64,
) -> String {
    let encoded = latestRoundDataCall::abi_encode_returns(&latestRoundDataReturn {
        roundId: Uint::<80, 2>::from(round_id),
        answer: I256::try_from(answer).unwrap(),
        startedAt: U256::from(started_at),
        updatedAt: U256::from(updated_at),
        answeredInRound: Uint::<80, 2>::from(answered_in_round),
    });
    format!("0x{}", hex::encode(encoded))
}

fn spawn_chaos_rpc_proxy(target_port: u16, policy: ChaosRpcPolicy) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            let policy = policy.clone();
            std::thread::spawn(move || {
                let mut client = incoming;
                let Some((_head, body)) = read_http_request(&mut client) else {
                    return;
                };
                let Ok(req) = serde_json::from_slice::<Value>(&body) else {
                    return;
                };
                let method = req["method"].as_str().unwrap_or("");
                let id = req["id"].clone();

                if method == "eth_getBalance"
                    && let Some(bal) = &policy.spoof_balance_hex
                {
                    let out = json!({"jsonrpc": "2.0", "id": id, "result": bal}).to_string();
                    write_http_json(&mut client, "200 OK", &out);
                    return;
                }

                if method == "eth_call"
                    && !policy.chainlink_round_overrides.is_empty()
                    && let Some(call_obj) = req["params"].as_array().and_then(|a| a.first())
                {
                    let to_addr = call_obj["to"].as_str().unwrap_or("").to_ascii_lowercase();
                    let data = call_obj["input"]
                        .as_str()
                        .or_else(|| call_obj["data"].as_str())
                        .unwrap_or("");
                    if data.to_ascii_lowercase().starts_with("0xfeaf968c")
                        && let Some((_, (rid, ans, started, updated, answered))) = policy
                            .chainlink_round_overrides
                            .iter()
                            .find(|(target, _)| target == &to_addr)
                    {
                        let encoded =
                            encode_chainlink_round(*rid, *ans, *started, *updated, *answered);
                        let out =
                            json!({"jsonrpc": "2.0", "id": id, "result": encoded}).to_string();
                        write_http_json(&mut client, "200 OK", &out);
                        return;
                    }
                }

                let Some(mut upstream_json) = forward_json_rpc(target_port, &body) else {
                    return;
                };

                if method == "eth_blockNumber"
                    && let Some(delta) = policy.block_number_delta
                    && let Some(hex_num) = upstream_json["result"].as_str()
                    && let Ok(num) = u64::from_str_radix(hex_num.trim_start_matches("0x"), 16)
                {
                    let shifted = num.saturating_add_signed(delta);
                    upstream_json["result"] = json!(format!("0x{shifted:x}"));
                }

                if method == "eth_getBlockByNumber"
                    && let Some(delta) = policy.spoof_block_timestamp_delta
                    && let Some(ts_hex) = upstream_json["result"]["timestamp"].as_str()
                    && let Ok(ts) = u64::from_str_radix(ts_hex.trim_start_matches("0x"), 16)
                {
                    let shifted = ts.saturating_add_signed(delta);
                    upstream_json["result"]["timestamp"] = json!(format!("0x{shifted:x}"));
                }

                write_http_json(&mut client, "200 OK", &upstream_json.to_string());
            });
        }
    });
    (port, stop)
}

#[derive(Clone, Copy)]
enum HostileBroadcasterMode {
    Http500,
    TcpReset,
}

fn spawn_hostile_broadcaster(mode: HostileBroadcasterMode) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut stream = incoming;
                match mode {
                    HostileBroadcasterMode::TcpReset => {
                        drop(stream);
                    }
                    HostileBroadcasterMode::Http500 => {
                        let _ = read_http_request(&mut stream);
                        write_http_json(
                            &mut stream,
                            "500 Internal Server Error",
                            r#"{"error":"broadcaster crashed mid-relay"}"#,
                        );
                    }
                }
            });
        }
    });
    (format!("http://127.0.0.1:{port}/submit"), hits)
}

fn spawn_canary_listener() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            drop(incoming);
        }
    });
    (port, hits)
}

/// Proxies `aiFundUrl` to the real testchain AI server EXCEPT `POST /credit`, where it returns
/// HTTP 500 to simulate a mid-flight Tor circuit drop AFTER the on-chain unshield has confirmed.
fn spawn_dropping_credit_proxy(real_ai_url: &str) -> String {
    let target_port: u16 = real_ai_url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut client = incoming;
                let Some((head, body)) = read_http_request(&mut client) else {
                    return;
                };
                let first_line = head.lines().next().unwrap_or("");
                if first_line.contains("/credit") {
                    write_http_json(
                        &mut client,
                        "500 Internal Server Error",
                        r#"{"ok":false,"error":"simulated Tor circuit drop on credit notice"}"#,
                    );
                    return;
                }
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                let method = first_line.split_whitespace().next().unwrap_or("POST");
                if let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", target_port)) {
                    let forward = format!(
                        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = upstream.write_all(forward.as_bytes());
                    let _ = upstream.write_all(&body);
                    let mut reply = Vec::new();
                    let _ = upstream.read_to_end(&mut reply);
                    let _ = client.write_all(&reply);
                }
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn sample_swap_quote_at(now: i64, expires_at: i64) -> (PrivateSwapQuoteRequest, PrivateSwapQuote) {
    let req = PrivateSwapQuoteRequest {
        source_chain_id: 1,
        destination_chain_id: 1,
        sell_token_symbol: "USDC".to_owned(),
        sell_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
        buy_token_symbol: "ETH".to_owned(),
        buy_token_address: None,
        sell_amount_decimal: "2500".to_owned(),
        max_slippage_bps: 50,
        preferred_rail: Some("cow".to_owned()),
        recipient_address: None,
    };
    let mut quote = PrivateSwapQuote {
        quote_id: "chaos-swap-q1".to_owned(),
        rail: "cow".to_owned(),
        source_chain_id: 1,
        destination_chain_id: 1,
        sell_token_symbol: "USDC".to_owned(),
        sell_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
        buy_token_symbol: "ETH".to_owned(),
        buy_token_address: None,
        sell_amount_decimal: "2500".to_owned(),
        expected_buy_amount_decimal: "0.995".to_owned(),
        min_buy_amount_decimal: "0.990025".to_owned(),
        fee_decimal: "12.5".to_owned(),
        slippage_bps: 50,
        price_impact_bps: 15,
        chainlink_oracle: ChainlinkOracleReference {
            feed_address: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419".to_owned(),
            pair_label: "USDC/ETH".to_owned(),
            reference_rate_decimal: "0.0004".to_owned(),
            updated_at_unix: now - 30,
            heartbeat_seconds: 3_600,
            round_id: Some("100".to_owned()),
        },
        isolated_tor_circuit_id: Some("cloak-swap-chaos".to_owned()),
        router_address: Some("0xC92E8bdf79f0507f65a392b0ab4667716BFE0110".to_owned()),
        recipient_address: Some("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed".to_owned()),
        expires_at_unix: expires_at,
        exact_quote_sha256: String::new(),
    };
    quote.exact_quote_sha256 = compute_swap_quote_sha256(&quote);
    (req, quote)
}

fn sample_ai_quote_at(
    now: i64,
    expires_at: i64,
) -> (PrivateAIFundingQuote, PrivateAIFundingExecuteRequest) {
    let fresh = "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359";
    let mut quote = PrivateAIFundingQuote {
        quote_id: "chaos-ai-q1".to_owned(),
        target: "veniceBaseUsdc".to_owned(),
        source_chain_id: 1,
        destination_chain_id: 8_453,
        source_token_symbol: "USDC".to_owned(),
        source_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
        source_amount_decimal: "25".to_owned(),
        destination_token_symbol: "USDC".to_owned(),
        fresh_ephemeral_address: fresh.to_owned(),
        address_index: 0,
        isolated_tor_circuit_id: "cloak-ai-chaos-1".to_owned(),
        route_summary: "Shielded USDC -> Across -> fresh Base ephemeral".to_owned(),
        estimated_ai_credits_usd: "24.75".to_owned(),
        min_received_decimal: "24.5".to_owned(),
        fee_decimal: "0.25".to_owned(),
        chainlink_reference_rate_decimal: "1".to_owned(),
        chainlink_oracle: ChainlinkOracleReference {
            feed_address: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6".to_owned(),
            pair_label: "USDC/USD".to_owned(),
            reference_rate_decimal: "1".to_owned(),
            updated_at_unix: now - 10,
            heartbeat_seconds: 3_600,
            round_id: Some("100".to_owned()),
        },
        expires_at_unix: expires_at,
        exact_quote_sha256: String::new(),
        privacy_guarantees: vec!["Fresh single-use ephemeral address".to_owned()],
        residual_risks: vec!["Timing correlation".to_owned()],
    };
    quote.exact_quote_sha256 = compute_ai_fund_quote_sha256(&quote);
    let exec_req = PrivateAIFundingExecuteRequest {
        quote_id: quote.quote_id.clone(),
        exact_quote_sha256: quote.exact_quote_sha256.clone(),
        fresh_ephemeral_address: fresh.to_owned(),
        isolated_tor_circuit_id: quote.isolated_tor_circuit_id.clone(),
    };
    (quote, exec_req)
}

// ============================================================================
// VECTOR 1: Mid-Proof / Mid-Save SIGKILL & .state2 Bit-Flip / Truncation Chaos
// ============================================================================

#[test]
fn chaos_v1_state2_bitflip_and_truncation_matrix_fail_closed() {
    let folder = Folder::new("v1-bitflip");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_addr = test_chain.description["broadcasterAddress"]
        .as_str()
        .unwrap()
        .to_owned();

    let (phrase_b, _owner_b, addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "v1", "50000000");

    // Seed BOTH a persisted RecoveryRow (from a TCP-reset broadcaster) AND a burned ephemeral AI vault.
    let (dead_broadcaster_url, _) = spawn_hostile_broadcaster(HostileBroadcasterMode::TcpReset);
    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);

    let ai_q = engine.ok(json!({
        "op": "private_ai_fund_quote",
        "target": "venice_base_usdc",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true
    }));
    engine.ok(json!({
        "op": "private_ai_fund_execute",
        "quoteId": ai_q["quoteId"],
        "exactQuoteSha256": ai_q["exactQuoteSha256"],
        "freshEphemeralAddress": ai_q["freshEphemeralAddress"],
        "isolatedTorCircuitId": ai_q["isolatedTorCircuitId"]
    }));

    let failing_quote = engine.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": dead_broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    let (code, _) = engine.refused(json!({"op": "send", "quote": failing_quote}));
    assert_eq!(code, "network");
    engine.finish();

    let state_path = find_state2_file(&dir_b);
    let golden_bytes = fs::read(&state_path).unwrap();
    assert!(
        golden_bytes.starts_with(b"CSW2"),
        "expected CSW2 AEAD header on .state2"
    );
    let mode = fs::metadata(&state_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, ".state2 must be owner-only 0600");

    // 1. Bit-flip across every structural offset: magic(0), magic(3), nonce(4), nonce(15),
    //    ciphertext start(16), midpoint, and GCM auth tag(len - 1).
    let flip_offsets = [
        0usize,
        3,
        4,
        15,
        16,
        golden_bytes.len() / 2,
        golden_bytes.len() - 16,
        golden_bytes.len() - 1,
    ];
    for offset in flip_offsets {
        let mut mutated = golden_bytes.clone();
        mutated[offset] ^= 0x80;
        let attack_dir = folder.join(&format!("flip-{offset}"));
        fs::create_dir_all(&attack_dir).unwrap();
        let target = Path::new(&attack_dir).join(state_path.file_name().unwrap());
        fs::write(&target, &mutated).unwrap();

        let mut victim = Engine::start();
        let (err_code, _) = victim.refused(json!({
            "op": "open",
            "secret": {"phrase": phrase_b},
            "network": test_chain.network(),
            "stateDirectory": attack_dir
        }));
        assert_eq!(
            err_code, "state-unreadable",
            "bit-flip at offset {offset} must fail closed with state-unreadable"
        );
        // Corrupt file MUST remain untouched (zero silent reset or overwrite).
        assert_eq!(
            fs::read(&target).unwrap(),
            mutated,
            "corrupted .state2 at offset {offset} must not be silently reset"
        );
        victim.finish();
    }

    // 2. Truncation chaos at 0, 3, 15, 16, len/2, and len - 1 bytes.
    let trunc_lens = [0usize, 3, 15, 16, golden_bytes.len() / 2, golden_bytes.len() - 1];
    for len in trunc_lens {
        let truncated = golden_bytes[..len].to_vec();
        let attack_dir = folder.join(&format!("trunc-{len}"));
        fs::create_dir_all(&attack_dir).unwrap();
        let target = Path::new(&attack_dir).join(state_path.file_name().unwrap());
        fs::write(&target, &truncated).unwrap();

        let mut victim = Engine::start();
        let (err_code, _) = victim.refused(json!({
            "op": "open",
            "secret": {"phrase": phrase_b},
            "network": test_chain.network(),
            "stateDirectory": attack_dir
        }));
        assert_eq!(
            err_code, "state-unreadable",
            "truncation to {len} bytes must fail closed with state-unreadable"
        );
        assert_eq!(fs::read(&target).unwrap(), truncated);
        victim.finish();
    }

    // 3. Unmodified golden state opens cleanly with RecoveryRow AND used ephemeral index intact!
    let mut intact = Engine::start();
    let reopened = intact.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    assert_eq!(
        reopened["pendingRecoveryKeys"].as_array().unwrap().len(),
        1,
        "persisted RecoveryRow must survive untouched"
    );
    let vaults = intact.ok(json!({"op": "ephemeral_vaults"}));
    assert_eq!(vaults["vaults"].as_array().unwrap().len(), 1);
    let next_q = intact.ok(json!({
        "op": "private_ai_fund_quote",
        "target": "boundless_tempo_usdce",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true
    }));
    assert_eq!(
        next_q["addressIndex"], 1,
        "used_ephemeral_addresses / next_ephemeral_index must stay monotonic"
    );
    intact.finish();

    test_chain.stop();
}

#[test]
fn chaos_v1_real_sigkill_mid_proof_preserves_state_and_recovery_rows() {
    let folder = Folder::new("v1-sigkill");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_addr = test_chain.description["broadcasterAddress"]
        .as_str()
        .unwrap()
        .to_owned();

    let (phrase_b, _owner_b, addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "kill", "50000000");

    // Seed an existing RecoveryRow and a leftover partial `.state2.tmp` file (simulating mid-save SIGKILL).
    let (dead_broadcaster_url, _) = spawn_hostile_broadcaster(HostileBroadcasterMode::Http500);
    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let first_quote = engine.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": dead_broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    let (code, _) = engine.refused(json!({"op": "send", "quote": first_quote}));
    assert_eq!(code, "network");

    // Plant a truncated `.state2.tmp` sibling to simulate an earlier SIGKILL mid-atomic-write.
    let state_path = find_state2_file(&dir_b);
    let tmp_path = state_path.with_extension("state2.tmp");
    fs::write(&tmp_path, b"CSW2\x00\x01truncated-mid-save").unwrap();

    // Start a real Groth16 proving send and SIGKILL the engine the moment `proving` starts!
    let live_quote = engine.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": test_chain.description["broadcasterUrl"],
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    engine.send_raw_line(&json!({"op": "send", "quote": live_quote}));
    let mut saw_proving = false;
    for _ in 0..8 {
        if let Some(msg) = engine.read_next_json()
            && msg["progress"]["step"] == "proving"
        {
            saw_proving = true;
            break;
        }
    }
    assert!(saw_proving, "expected proving progress line before SIGKILL");
    engine.sigkill();

    // Reopen wallet after real SIGKILL: .state2 must be intact and RecoveryRow preserved!
    let mut recovered = Engine::start();
    let reopened = recovered.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    assert_eq!(
        private(&reopened["snapshot"], &usdc)["available"],
        "50000000",
        "balance must not be silently reset after mid-proof SIGKILL"
    );
    assert_eq!(
        reopened["pendingRecoveryKeys"].as_array().unwrap().len(),
        1,
        "prior RecoveryRow must survive mid-proof SIGKILL"
    );
    recovered.finish();
    test_chain.stop();
}

// ============================================================================
// VECTOR 2: Hostile RPC Quorum, Chainlink Oracle, Broadcaster & Replay Chaos
// ============================================================================

#[test]
fn chaos_v2_hostile_rpc_quorum_chainlink_broadcaster_and_replay() {
    let folder = Folder::new("v2-hostile");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let anvil_port = test_chain.anvil_port();
    let real_ts = chain.latest_block_timestamp();
    let broadcaster_url = test_chain.description["broadcasterUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    let broadcaster_addr = test_chain.description["broadcasterAddress"]
        .as_str()
        .unwrap()
        .to_owned();

    let (phrase_b, owner_b, addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "v2", "60000000");

    // 2A. RPC quorum tip divergence (+33 blocks > MAX_QUORUM_BLOCK_DRIFT = 32) fails closed.
    let (honest_rpc, _s1) = spawn_chaos_rpc_proxy(anvil_port, ChaosRpcPolicy::default());
    let (drift_rpc, _s2) = spawn_chaos_rpc_proxy(
        anvil_port,
        ChaosRpcPolicy {
            block_number_delta: Some(33),
            ..Default::default()
        },
    );
    let mut e_drift = Engine::start();
    e_drift.open(
        json!({"phrase": phrase_b}),
        json!({
            "chainID": 31337,
            "rpc": format!("http://127.0.0.1:{honest_rpc}"),
            "rpcs": [format!("http://127.0.0.1:{drift_rpc}")],
            "testChain": test_chain.description
        }),
        &folder.join("drift"),
    );
    let (code, _) = e_drift.refused(json!({"op": "sync"}));
    assert_eq!(code, "network", "tip drift > 32 blocks must fail quorum");
    e_drift.finish();

    // 2B. Balance disagreement across quorum RPCs fails closed during snapshot.
    let (lying_bal_rpc, _s3) = spawn_chaos_rpc_proxy(
        anvil_port,
        ChaosRpcPolicy {
            spoof_balance_hex: Some("0x56bc75e2d63100000".to_owned()), // 100 ETH lie
            ..Default::default()
        },
    );
    let mut e_bal = Engine::start();
    e_bal.open(
        json!({"phrase": phrase_b}),
        json!({
            "chainID": 31337,
            "rpc": format!("http://127.0.0.1:{honest_rpc}"),
            "rpcs": [format!("http://127.0.0.1:{lying_bal_rpc}")],
            "testChain": test_chain.description
        }),
        &folder.join("bal-lie"),
    );
    let (code, _) = e_bal.refused(json!({"op": "sync"}));
    assert_eq!(code, "network", "eth_getBalance quorum mismatch must fail closed");
    e_bal.finish();

    // 2C. Hostile Chainlink oracle payloads (zero, negative, incomplete round, stale, future-skewed)
    //     targeting the ETH/USD feed specifically so USDC/USD stays $1 and rejection proves oracle checks.
    let eth_usd_feed = test_chain.description["ethUsdFeed"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    let hostile_rounds: [(&str, (u64, i128, u64, u64, u64)); 5] = [
        ("zero-price", (10, 0, real_ts, real_ts, 10)),
        ("negative-price", (10, -100_000_000, real_ts, real_ts, 10)),
        ("incomplete-round", (10, 250_000_000_000, real_ts, real_ts, 9)),
        (
            "stale-round",
            (10, 250_000_000_000, real_ts - 90_000, real_ts - 90_000, 10),
        ),
        (
            "future-skewed-round",
            (10, 250_000_000_000, real_ts + 300, real_ts + 300, 10),
        ),
    ];
    for (label, round_tuple) in hostile_rounds {
        let (bad_oracle_rpc, _s) = spawn_chaos_rpc_proxy(
            anvil_port,
            ChaosRpcPolicy {
                chainlink_round_overrides: vec![(eth_usd_feed.clone(), round_tuple)],
                ..Default::default()
            },
        );
        let mut e_oracle = Engine::start();
        e_oracle.open(
            json!({"phrase": phrase_b}),
            json!({
                "chainID": 31337,
                "rpc": format!("http://127.0.0.1:{bad_oracle_rpc}"),
                "testChain": test_chain.description
            }),
            &folder.join(&format!("oracle-{label}")),
        );
        let (code, _) = e_oracle.refused(json!({
            "op": "private_swap_quote",
            "sourceChainId": 31337,
            "destinationChainId": 31337,
            "sellTokenSymbol": "USDC",
            "sellTokenAddress": usdc,
            "buyTokenSymbol": "ETH",
            "sellAmountDecimal": "10",
            "maxSlippageBps": 50,
            "preferredRail": "cow"
        }));
        assert_eq!(
            code, "rejected",
            "hostile Chainlink oracle ({label}) must be rejected"
        );
        e_oracle.finish();
    }

    // 2D. Hung / HTTP-500 broadcaster -> RecoveryRow persisted -> alternate broadcaster succeeds ONCE
    //     -> replaying the SAME retryRecoveryKey after on-chain nullifier spend is hard-refused!
    let (http500_broadcaster, _) = spawn_hostile_broadcaster(HostileBroadcasterMode::Http500);
    let mut e_bc = Engine::start();
    e_bc.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);

    // Fee exceeding maxFeeCap must fail closed.
    let (code, _) = e_bc.refused(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "300000",
                "maxFeeCap": "250000"
            }
        }
    }));
    assert_eq!(code, "rejected", "broadcaster fee above maxFeeCap must fail closed");

    // Hung broadcaster #1 leaves encrypted RecoveryRow on disk.
    let q_fail = e_bc.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": http500_broadcaster,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    let (code, _) = e_bc.refused(json!({"op": "send", "quote": q_fail}));
    assert_eq!(code, "network");
    e_bc.sigkill();

    let mut e_retry = Engine::start();
    let reopened = e_retry.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let recovery_key = reopened["pendingRecoveryKeys"][0]
        .as_str()
        .expect("RecoveryRow must survive crash after hung broadcaster")
        .to_owned();

    // Retry on healthy alternate broadcaster succeeds once (shared nullifier).
    let q_retry = e_retry.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            },
            "retryRecoveryKey": recovery_key
        }
    }));
    e_retry.ok(json!({"op": "send", "quote": q_retry}));
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Reusing the already-settled recovery key MUST fail closed (zero double-pay).
    let (code, _) = e_retry.refused(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            },
            "retryRecoveryKey": recovery_key
        }
    }));
    assert_eq!(
        code, "invalid-request",
        "reusing a settled retryRecoveryKey must be hard-refused"
    );

    // 2E. Tampered exactQuoteSha256 & consumed swap quote replay across process restart.
    let swap_q = e_retry.ok(json!({
        "op": "private_swap_quote",
        "sourceChainId": 31337,
        "destinationChainId": 31337,
        "sellTokenSymbol": "USDC",
        "sellTokenAddress": usdc,
        "buyTokenSymbol": "ETH",
        "sellAmountDecimal": "10",
        "maxSlippageBps": 50,
        "preferredRail": "cow",
        "recipientAddress": THIRD.to_checksum(None)
    }));
    let swap_qid = swap_q["quoteId"].as_str().unwrap().to_owned();
    let swap_sha = swap_q["exactQuoteSha256"].as_str().unwrap().to_owned();
    let mut flipped_sha = swap_sha.clone();
    let replacement = if flipped_sha.starts_with('a') { "b" } else { "a" };
    flipped_sha.replace_range(0..1, replacement);

    let (code, _) = e_retry.refused(json!({
        "op": "private_swap_execute",
        "quoteId": swap_qid,
        "exactQuoteSha256": flipped_sha
    }));
    assert_eq!(code, "rejected", "single-nibble tampered exactQuoteSha256 must fail closed");

    e_retry.ok(json!({
        "op": "private_swap_execute",
        "quoteId": swap_qid,
        "exactQuoteSha256": swap_sha
    }));
    e_retry.finish();

    // Cross-restart replay MUST fail closed.
    let mut e_restart = Engine::start();
    e_restart.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let (code, _) = e_restart.refused(json!({
        "op": "private_swap_execute",
        "quoteId": swap_qid,
        "exactQuoteSha256": swap_sha
    }));
    assert_eq!(code, "rejected", "replaying consumed quote after restart must fail closed");
    e_restart.finish();

    drop(chain);
    test_chain.stop();
}

// ============================================================================
// VECTOR 3: Stale / Future-Skewed / Expired Quote Boundary Chaos
// ============================================================================

#[test]
fn chaos_v3_expired_stale_and_future_skewed_boundaries_rejected() {
    let now = 1_800_000_000i64;
    let main_eoa = address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");
    let (req, valid_swap) = sample_swap_quote_at(now, now + 180);

    // Baseline valid quote succeeds.
    assert!(verify_swap_quote(&req, &valid_swap, now, &[]).is_ok());

    // Exact expiry boundary (`expires_at_unix == now`) and past expiry (`now + 1`).
    assert!(verify_swap_quote(&req, &valid_swap, valid_swap.expires_at_unix, &[]).is_err());
    assert!(verify_swap_quote(&req, &valid_swap, valid_swap.expires_at_unix + 1, &[]).is_err());

    let exec_swap = cloak_wallet::protocol::PrivateSwapExecuteRequest {
        quote_id: valid_swap.quote_id.clone(),
        exact_quote_sha256: valid_swap.exact_quote_sha256.clone(),
        isolated_tor_circuit_id: valid_swap.isolated_tor_circuit_id.clone(),
    };
    assert!(verify_swap_execute(&exec_swap, &valid_swap, valid_swap.expires_at_unix, &[]).is_err());

    // Exact Chainlink staleness boundary (`age == heartbeat + 1`) and future skew (`+121s`).
    let mut stale_oracle = valid_swap.chainlink_oracle.clone();
    stale_oracle.updated_at_unix = now - stale_oracle.heartbeat_seconds - 1;
    assert!(verify_oracle_reference(&stale_oracle, now).is_err());

    let mut future_oracle = valid_swap.chainlink_oracle.clone();
    future_oracle.updated_at_unix = now + 121;
    assert!(verify_oracle_reference(&future_oracle, now).is_err());

    let mut zero_hb = valid_swap.chainlink_oracle.clone();
    zero_hb.heartbeat_seconds = 0;
    assert!(verify_oracle_reference(&zero_hb, now).is_err());

    // AI funding execute rejects expired, stale oracle, future oracle, empty circuit, and EOA link.
    let (ai_quote, ai_exec) = sample_ai_quote_at(now, now + 180);
    assert!(verify_ai_fund_execute(&ai_exec, &ai_quote, Some(main_eoa), &[], &[], now).is_ok());
    assert!(
        verify_ai_fund_execute(
            &ai_exec,
            &ai_quote,
            Some(main_eoa),
            &[],
            &[],
            ai_quote.expires_at_unix
        )
        .is_err()
    );

    let mut stale_ai = ai_quote.clone();
    stale_ai.chainlink_oracle.updated_at_unix = now - 3601;
    stale_ai.exact_quote_sha256 = compute_ai_fund_quote_sha256(&stale_ai);
    let mut stale_ai_req = ai_exec.clone();
    stale_ai_req.exact_quote_sha256 = stale_ai.exact_quote_sha256.clone();
    assert!(
        verify_ai_fund_execute(&stale_ai_req, &stale_ai, Some(main_eoa), &[], &[], now).is_err()
    );

    let mut future_ai = ai_quote.clone();
    future_ai.chainlink_oracle.updated_at_unix = now + 121;
    future_ai.exact_quote_sha256 = compute_ai_fund_quote_sha256(&future_ai);
    let mut future_ai_req = ai_exec.clone();
    future_ai_req.exact_quote_sha256 = future_ai.exact_quote_sha256.clone();
    assert!(
        verify_ai_fund_execute(&future_ai_req, &future_ai, Some(main_eoa), &[], &[], now).is_err()
    );

    let mut no_circuit_req = ai_exec;
    no_circuit_req.isolated_tor_circuit_id = "   ".to_owned();
    assert!(
        verify_ai_fund_execute(&no_circuit_req, &ai_quote, Some(main_eoa), &[], &[], now).is_err()
    );
}

// ============================================================================
// VECTOR 4: Tor Proxy Circuit Drop -> Fail Closed, Zero Clearnet Bytes Leaked
// ============================================================================

#[test]
fn chaos_v4_https_proxy_circuit_drop_fails_closed_with_zero_clearnet_leak() {
    let folder = Folder::new("v4-proxy-drop");
    let (proxy_port, proxy_hits) = spawn_canary_listener(); // drops every TCP connection immediately
    let (canary_port, canary_hits) = spawn_canary_listener();

    let proxy_url = format!("http://127.0.0.1:{proxy_port}");
    let mut engine = Engine::start_with_env(&[("HTTPS_PROXY", &proxy_url)]);
    let phrase = engine.phrase();
    engine.open(
        json!({"phrase": phrase}),
        json!({
            "chainID": 1,
            "rpc": format!("https://127.0.0.1:{canary_port}")
        }),
        &folder.join("tor-drop"),
    );

    let (code, _) = engine.refused(json!({"op": "sync"}));
    assert_eq!(code, "network", "dropped Tor proxy must fail closed");
    assert!(
        proxy_hits.load(Ordering::SeqCst) >= 1,
        "engine must route HTTPS traffic through HTTPS_PROXY"
    );
    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "ZERO clearnet bytes may leak directly to target host when HTTPS_PROXY drops!"
    );
    engine.finish();
}

// ============================================================================
// VECTOR 5: Ephemeral AI Vault Sweep Containment (Strictly 0zk Pool Only)
// ============================================================================

#[test]
fn chaos_v5_ephemeral_sweep_containment_only_0zk_pool_zero_main_eoa_linkage() {
    let folder = Folder::new("v5-sweep");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);

    let (phrase_b, owner_b, addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "v5", "40000000");

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);

    let ai_q = engine.ok(json!({
        "op": "private_ai_fund_quote",
        "target": "venice_base_usdc",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true
    }));
    let eph_addr: Address = ai_q["freshEphemeralAddress"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(eph_addr, owner_b);

    engine.ok(json!({
        "op": "private_ai_fund_execute",
        "quoteId": ai_q["quoteId"],
        "exactQuoteSha256": ai_q["exactQuoteSha256"],
        "freshEphemeralAddress": ai_q["freshEphemeralAddress"],
        "isolatedTorCircuitId": ai_q["isolatedTorCircuitId"]
    }));
    assert_eq!(chain.token_balance(test_chain.usdc(), eph_addr), U256::from(9_975_000u64));
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Sweep index 0 -> strictly returns to 0zk shielded pool, NEVER main EOA!
    let before = engine.ok(json!({"op": "sync"}));
    let priv_before = amount(&private(&before, &usdc)["available"]);
    let swept = engine.ok(json!({"op": "sweepEphemeral", "addressIndex": 0}));
    assert_eq!(swept["destinationPrivateAddress"], addr_b);
    assert!(
        swept["destinationPrivateAddress"]
            .as_str()
            .unwrap()
            .starts_with("0zk")
    );
    assert_eq!(chain.token_balance(test_chain.usdc(), eph_addr), U256::ZERO);
    assert_eq!(chain.token_balance(test_chain.usdc(), owner_b), U256::ZERO);
    assert_eq!(chain.transaction_count(owner_b), 0);

    let after = engine.ok(json!({"op": "sync"}));
    assert!(amount(&private(&after, &usdc)["available"]) > priv_before + U256::from(9_900_000u64));

    // Second sweep recovers any leftover relayer gas stipend STRICTLY into 0zk WETH (never main EOA!).
    let swept_eth = engine.ok(json!({"op": "sweepEphemeral", "addressIndex": 0}));
    assert_eq!(swept_eth["destinationPrivateAddress"], addr_b);
    assert_eq!(swept_eth["sweptTokenSymbol"], "ETH");
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(chain.token_balance(test_chain.usdc(), owner_b), U256::ZERO);

    // Re-sweeping fully drained index 0 fails closed with insufficient-funds without touching main EOA.
    let (code, _) = engine.refused(json!({"op": "sweepEphemeral", "addressIndex": 0}));
    assert_eq!(code, "insufficient-funds");
    assert_eq!(chain.transaction_count(owner_b), 0);

    let audit = engine.ok(json!({"op": "privacy_audit"}));
    assert_eq!(audit["mainEoaCollisionCount"], 0);
    assert_eq!(audit["ephemeralReuseCount"], 0);
    assert_eq!(audit["stateFileEncryptedV2"], true);
    assert_eq!(audit["statePermissionsOctal"], "0600");

    engine.finish();
    drop(chain);
    test_chain.stop();
}

// ============================================================================
// LIVE RED-FINDING REPRO SUITE (6 Genuine Security Gaps Found by Phase 4A!)
// ============================================================================

/// RED-1: `http://` non-testchain URLs bypass `HTTPS_PROXY` (`http.rs:40` uses `Proxy::https`
/// instead of `Proxy::all`, and `network.rs:216` accepts `http://` on `chainID != 31337`).
#[test]
#[ignore = "RED-1: http:// RPC bypasses HTTPS_PROXY clearnet leak (http.rs:40, network.rs:216) — tracked for Phase 4B"]
fn chaos_red1_http_url_must_not_bypass_https_proxy_clearnet_leak() {
    let folder = Folder::new("red1-http-leak");
    let (proxy_port, _proxy_hits) = spawn_canary_listener(); // dead/dropping Tor proxy
    let (canary_port, canary_hits) = spawn_canary_listener(); // clearnet canary

    let proxy_url = format!("http://127.0.0.1:{proxy_port}");
    let mut engine = Engine::start_with_env(&[("HTTPS_PROXY", &proxy_url)]);
    let phrase = engine.phrase();

    // Open on Ethereum mainnet (chainID: 1) with an `http://` URL while HTTPS_PROXY is active.
    let open_res = engine.call(&json!({
        "op": "open",
        "secret": {"phrase": phrase},
        "network": {"chainID": 1, "rpc": format!("http://127.0.0.1:{canary_port}")},
        "stateDirectory": folder.join("leak")
    }));
    if open_res.1.is_ok() {
        let _ = engine.call(&json!({"op": "sync"}));
    }
    engine.finish();

    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "RED-1 CLEARNET LEAK: http:// RPC bypassed HTTPS_PROXY and directly dialed clearnet canary!"
    );
}

/// RED-2: `QuorumRpc::block_timestamp` (`chain.rs:165-173`) queries ONLY `self.primary()`!
/// A single compromised primary RPC in a 2-RPC quorum can spoof `eth_getBlockByNumber.timestamp`
/// backward to disguise a stale Chainlink oracle round as fresh.
#[test]
#[ignore = "RED-2: QuorumRpc::block_timestamp bypasses RPC quorum (chain.rs:165-173) — tracked for Phase 4B"]
fn chaos_red2_quorum_block_timestamp_spoof_must_fail_closed() {
    let folder = Folder::new("red2-ts-spoof");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let anvil_port = test_chain.anvil_port();
    let real_ts = chain.latest_block_timestamp();

    // Both RPCs return the exact same 25-hour-STALE Chainlink rounds (updated 90_000s ago > 86_400s
    // testchain max_age) for ETH/USD ($2500) and USDC/USD ($1.00).
    // Compromised primary ALSO rewinds `eth_getBlockByNumber.timestamp` by -90_000s so age == 0!
    // Honest secondary returns the TRUE `eth_getBlockByNumber.timestamp`, proving staleness.
    let eth_usd_feed = test_chain.description["ethUsdFeed"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    let usdc_usd_feed = test_chain.description["usdcUsdFeed"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    let stale_ts = real_ts - 90_000;
    let stale_overrides = vec![
        (eth_usd_feed, (10, 250_000_000_000, stale_ts, stale_ts, 10)),
        (usdc_usd_feed, (10, 100_000_000, stale_ts, stale_ts, 10)),
    ];
    let (lying_primary, _s1) = spawn_chaos_rpc_proxy(
        anvil_port,
        ChaosRpcPolicy {
            spoof_block_timestamp_delta: Some(-90_000),
            chainlink_round_overrides: stale_overrides.clone(),
            ..Default::default()
        },
    );
    let (honest_secondary, _s2) = spawn_chaos_rpc_proxy(
        anvil_port,
        ChaosRpcPolicy {
            chainlink_round_overrides: stale_overrides,
            ..Default::default()
        },
    );

    let mut engine = Engine::start();
    let phrase = engine.phrase();
    engine.open(
        json!({"phrase": phrase}),
        json!({
            "chainID": 31337,
            "rpc": format!("http://127.0.0.1:{lying_primary}"),
            "rpcs": [format!("http://127.0.0.1:{honest_secondary}")],
            "testChain": test_chain.description
        }),
        &folder.join("q-ts"),
    );

    let (_progress, answer) = engine.call(&json!({
        "op": "private_swap_quote",
        "sourceChainId": 31337,
        "destinationChainId": 31337,
        "sellTokenSymbol": "USDC",
        "sellTokenAddress": usdc,
        "buyTokenSymbol": "ETH",
        "sellAmountDecimal": "10",
        "maxSlippageBps": 50,
        "preferredRail": "cow"
    }));
    engine.finish();
    drop(chain);
    test_chain.stop();

    assert!(
        answer.is_err(),
        "RED-2 QUORUM BYPASS: lying primary spoofed eth_getBlockByNumber.timestamp backward and bypassed stale Chainlink rejection despite honest secondary RPC! Got: {answer:?}"
    );
}

/// RED-3: `session.rs:702-705` silently swallows `self.state.save(&saved)` errors (`let _ = ...`)
/// before broadcasting to a public broadcaster — allowing broadcast with ZERO durable `RecoveryRow`!
#[test]
#[ignore = "RED-3: silent RecoveryRow save error drop before broadcaster submit (session.rs:702-705) — tracked for Phase 4B"]
fn chaos_red3_unwritable_state_must_block_broadcaster_submit() {
    let folder = Folder::new("red3-recovery-drop");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_addr = test_chain.description["broadcasterAddress"]
        .as_str()
        .unwrap()
        .to_owned();

    let (phrase_b, _owner_b, addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "red3", "30000000");

    let (counting_broadcaster_url, broadcaster_hits) =
        spawn_hostile_broadcaster(HostileBroadcasterMode::Http500);

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);
    let quote = engine.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_b},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": counting_broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));

    // Lock state file + directory read-only so RecoveryRow persistence MUST fail.
    let state_path = find_state2_file(&dir_b);
    let mut guard = ChmodGuard::new();
    guard.set_mode(&state_path, 0o400, 0o600);
    guard.set_mode(&dir_b, 0o500, 0o700);

    let _ = engine.call(&json!({"op": "send", "quote": quote}));
    drop(guard);
    engine.finish();
    test_chain.stop();

    assert_eq!(
        broadcaster_hits.load(Ordering::SeqCst),
        0,
        "RED-3 DURABILITY BUG: engine ignored failed RecoveryRow save and submitted to broadcaster anyway!"
    );
}

/// RED-4: `phase3_swap_ai.rs` enforces no maximum quote lifetime ceiling (`expires_at_unix - now`),
/// accepting hostile 1-year-valid quotes on both `verify_swap_quote` and `verify_ai_fund_execute`.
#[test]
#[ignore = "RED-4: unbounded far-future quote TTL accepted (phase3_swap_ai.rs) — tracked for Phase 4B"]
fn chaos_red4_far_future_quote_ttl_must_fail_closed() {
    let now = 1_800_000_000i64;
    let one_year_later = now + 365 * 86_400;
    let main_eoa = address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");

    let (swap_req, swap_quote) = sample_swap_quote_at(now, one_year_later);
    assert!(
        verify_swap_quote(&swap_req, &swap_quote, now, &[]).is_err(),
        "RED-4 UNBOUNDED TTL: verify_swap_quote accepted a 1-year expiresAtUnix!"
    );

    let (ai_quote, ai_exec) = sample_ai_quote_at(now, one_year_later);
    assert!(
        verify_ai_fund_execute(&ai_exec, &ai_quote, Some(main_eoa), &[], &[], now).is_err(),
        "RED-4 UNBOUNDED TTL: verify_ai_fund_execute accepted a 1-year expiresAtUnix!"
    );
}

/// RED-5: `SweepEphemeralRequest` (`protocol.rs:588-593`) omits `#[serde(deny_unknown_fields)]`,
/// silently ignoring adversarial `"destination"` / `"to"` overrides targeting main EOA or external
/// addresses instead of hard-refusing with `invalid-request`.
#[test]
#[ignore = "RED-5: SweepEphemeralRequest missing deny_unknown_fields (protocol.rs:588-593) — tracked for Phase 4B"]
fn chaos_red5_sweep_ephemeral_must_reject_injected_destination_fields() {
    let folder = Folder::new("red5-sweep-inject");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);

    let (phrase_b, owner_b, _addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "red5", "30000000");

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), test_chain.network(), &dir_b);

    let ai_q = engine.ok(json!({
        "op": "private_ai_fund_quote",
        "target": "venice_base_usdc",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true
    }));
    engine.ok(json!({
        "op": "private_ai_fund_execute",
        "quoteId": ai_q["quoteId"],
        "exactQuoteSha256": ai_q["exactQuoteSha256"],
        "freshEphemeralAddress": ai_q["freshEphemeralAddress"],
        "isolatedTorCircuitId": ai_q["isolatedTorCircuitId"]
    }));

    // Adversarial payload attempting to redirect sweepEphemeral to main EOA.
    let (_progress, res) = engine.call(&json!({
        "op": "sweepEphemeral",
        "addressIndex": 0,
        "destination": owner_b.to_checksum(None),
        "to": THIRD.to_checksum(None)
    }));
    engine.finish();
    test_chain.stop();

    match res {
        Err((code, _)) => assert_eq!(
            code, "invalid-request",
            "adversarial sweep destination override must fail closed as invalid-request"
        ),
        Ok(val) => panic!(
            "RED-5 SILENT OVERRIDE ACCEPTANCE: sweepEphemeral accepted injected destination/to fields instead of hard-refusing! Response: {val}"
        ),
    }
}

/// RED-6: In `private_ai_fund_execute` (`session.rs:1691-1735`), if the external `/credit` notice
/// fails (e.g., Tor circuit drop / HTTP 500) AFTER the real on-chain unshield already landed at
/// `ephemeral_addr`, `session.rs` returns early BEFORE pushing `EphemeralVaultRecord` — stranding
/// the funded ephemeral address out of `ephemeral_vaults`!
#[test]
#[ignore = "RED-6: mid-flight /credit drop strands funded ephemeral vault out of ephemeral_vaults (session.rs:1691-1735) — tracked for Phase 4B"]
fn chaos_red6_ai_fund_midflight_credit_drop_must_not_strand_ephemeral_vault() {
    let folder = Folder::new("red6-stranded-vault");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);

    let (phrase_b, _owner_b, _addr_b, dir_b) =
        seed_zero_eth_shielded_wallet(&test_chain, &folder, "red6", "30000000");

    let real_ai_url = test_chain.description["aiFundUrl"].as_str().unwrap();
    let dropping_ai_url = spawn_dropping_credit_proxy(real_ai_url);

    let mut custom_desc = test_chain.description.clone();
    custom_desc["aiFundUrl"] = json!(dropping_ai_url);
    let custom_net = json!({
        "chainID": 31337,
        "rpc": custom_desc["rpc"],
        "testChain": custom_desc
    });

    let mut engine = Engine::start();
    engine.open(json!({"phrase": phrase_b}), custom_net.clone(), &dir_b);

    let ai_q = engine.ok(json!({
        "op": "private_ai_fund_quote",
        "target": "venice_base_usdc",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true
    }));
    let eph_addr: Address = ai_q["freshEphemeralAddress"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Execute fails on `/credit` HTTP 500 AFTER on-chain unshield has already funded `eph_addr`!
    let (_progress, exec_res) = engine.call(&json!({
        "op": "private_ai_fund_execute",
        "quoteId": ai_q["quoteId"],
        "exactQuoteSha256": ai_q["exactQuoteSha256"],
        "freshEphemeralAddress": ai_q["freshEphemeralAddress"],
        "isolatedTorCircuitId": ai_q["isolatedTorCircuitId"]
    }));
    assert!(exec_res.is_err(), "expected /credit drop to return error");
    assert_eq!(
        chain.token_balance(test_chain.usdc(), eph_addr),
        U256::from(9_975_000u64),
        "real USDC already arrived on-chain at ephemeral vault #0"
    );

    // Restart engine and check `ephemeral_vaults`: funded vault #0 MUST be tracked so user can sweep!
    engine.finish();
    let mut restarted = Engine::start();
    restarted.open(json!({"phrase": phrase_b}), custom_net, &dir_b);
    let vaults = restarted.ok(json!({"op": "ephemeral_vaults"}));
    restarted.finish();
    drop(chain);
    test_chain.stop();

    let count = vaults["vaults"].as_array().unwrap().len();
    assert_eq!(
        count, 1,
        "RED-6 STRANDED FUNDS BUG: ephemeral vault #0 holds 9.975 real USDC on-chain after mid-flight /credit drop, yet ephemeral_vaults returned {count} entries!"
    );
}
