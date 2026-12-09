//! Shared integration test harness for `cloak-wallet` tests.
#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use alloy::{
    consensus::{SignableTransaction, TxEip1559, TxEnvelope},
    eips::{BlockId, BlockNumberOrTag, eip2718::Encodable2718},
    primitives::{Address, B256, Bytes, TxKind, U256, address, keccak256},
    providers::{DynProvider, Provider, RootProvider},
    rpc::types::TransactionRequest,
    signers::{SignerSync, local::PrivateKeySigner},
    sol,
    sol_types::SolCall,
};
use cloak_wallet::{
    keys::{pack_spending_public_key, railgun_keys},
    privacy_pools::{
        BrokerHttpRequest, BrokerPolicy, BrokerRole, PrivacyPoolsBroker, VerifiedCircuitFiles,
        base64_decode, base64_encode,
    },
};
use kohaku_railgun::crypto::keys::ByteKey;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

sol! {
    function balanceOf(address owner) external view returns (uint256);
}

pub const THIRD: Address = address!("0x1111111111111111111111111111111111111111");
pub const UNREACHABLE: &str = "https://127.0.0.1:1";
pub const TEST_PHRASE: &str = "test test test test test test test test test test test junk";
pub const SEPOLIA_PUBLIC_RPC: &str = "https://ethereum-sepolia-rpc.publicnode.com";
pub const BASE_PUBLIC_RPC: &str = "https://base-rpc.publicnode.com";

pub fn base_fork_rpc_url() -> String {
    std::env::var("CLOAK_BASE_FORK_RPC_URL")
        .or_else(|_| std::env::var("REGENT_BASE_RPC_URL"))
        .unwrap_or_else(|_| "https://base.gateway.tenderly.co".to_owned())
}
pub const PP_PURPOSE: &str = "This signature is used to deterministically derive application-specific secrets from your master seed. It is not a transaction and will not cost any gas.";
pub const ALL_PP_ROLES: [BrokerRole; 4] = [
    BrokerRole::PpRpc,
    BrokerRole::PpAsp,
    BrokerRole::PpRelayer,
    BrokerRole::PpArtifact,
];

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Serializes process-wide env var mutation (`HTTPS_PROXY`, `CLOAK_WALLET_NO_PROXY`) and restores
/// prior values automatically on drop.
pub struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    pub fn set(vars: &[(&'static str, Option<&str>)]) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut guard = Self {
            _lock: lock,
            saved: Vec::new(),
        };
        guard.apply(vars);
        guard
    }

    pub fn with_proxy(proxy_port: u16) -> Self {
        let url = format!("http://127.0.0.1:{proxy_port}");
        Self::set(&[("HTTPS_PROXY", Some(&url)), ("CLOAK_WALLET_NO_PROXY", None)])
    }

    pub fn clear_proxy() -> Self {
        Self::set(&[("HTTPS_PROXY", None), ("CLOAK_WALLET_NO_PROXY", None)])
    }

    pub fn apply(&mut self, vars: &[(&'static str, Option<&str>)]) {
        for &(k, v) in vars {
            if !self.saved.iter().any(|(sk, _)| *sk == k) {
                self.saved.push((k, std::env::var_os(k)));
            }
            // SAFETY: serialized under ENV_LOCK.
            unsafe {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, prev) in self.saved.iter().rev() {
            // SAFETY: serialized under ENV_LOCK.
            unsafe {
                match prev {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

pub fn binary(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_cloak-wallet")).with_file_name(name);
    assert!(
        path.exists(),
        "build the whole workspace first: {name} is missing"
    );
    path
}

pub fn unique_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

pub fn temp_dir(prefix: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        unique_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn temp_stderr_log(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(dir).unwrap();
    dir.join(format!(
        "ppv2-{tag}-{}-{}.stderr.log",
        std::process::id(),
        unique_nanos()
    ))
}

pub fn default_pp_cache_dir(fallback_name: &str) -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/cloak-ppv2-verified-cache"))
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join(fallback_name))
}

pub fn worker_script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/src/worker.mjs")
        .canonicalize()
        .expect("wallet/privacy-pools-worker/src/worker.mjs must exist")
}

pub fn find_bin(name: &str, extra_rel: Option<&str>) -> PathBuf {
    if let Some(home) = std::env::var_os("HOME")
        && let Some(rel) = extra_rel
    {
        let p = PathBuf::from(home).join(rel);
        if p.is_file() {
            return p;
        }
    }
    let out = Command::new("which").arg(name).output().expect("which");
    assert!(out.status.success(), "{name} must be installed");
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
}

pub fn find_node_bin() -> PathBuf {
    for candidate in ["/opt/homebrew/bin/node", "/usr/local/bin/node"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    find_bin("node", Some(".local/bin/node"))
}

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        Self(temp_dir(name))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn join(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct ChmodGuard {
    paths: Vec<(PathBuf, u32)>,
}

impl ChmodGuard {
    pub fn new() -> Self {
        Self { paths: Vec::new() }
    }
    pub fn set_mode(&mut self, path: impl AsRef<Path>, new_mode: u32, restore_mode: u32) {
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

pub struct TestChain {
    child: Child,
    input: Option<ChildStdin>,
    file: PathBuf,
    pub description: Value,
}

impl TestChain {
    pub fn start(folder: &Folder) -> Self {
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
        assert!(
            ready.contains("ready"),
            "the test chain did not start: {ready}"
        );
        let description = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        Self {
            input: child.stdin.take(),
            child,
            file,
            description,
        }
    }

    pub fn network(&self) -> Value {
        json!({"chainID": 31337, "rpc": self.description["rpc"], "testChain": self.description})
    }

    pub fn unreachable(&self) -> Value {
        json!({"chainID": 31337, "rpc": UNREACHABLE, "testChain": self.description})
    }

    pub fn usdc(&self) -> Address {
        self.description["usdc"].as_str().unwrap().parse().unwrap()
    }

    pub fn anvil_port(&self) -> u16 {
        self.description["rpc"]
            .as_str()
            .unwrap()
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    pub fn aggregator_base(&self) -> String {
        self.description["aggregatorUrl"]
            .as_str()
            .expect("testchain must publish aggregatorUrl")
            .trim_end_matches("/aggregate")
            .to_owned()
    }

    pub fn stop(mut self) {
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

pub struct Chain {
    runtime: tokio::runtime::Runtime,
    provider: DynProvider,
}

impl Chain {
    pub fn new(test_chain: &TestChain) -> Self {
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

    pub fn transaction_count(&self, owner: Address) -> u64 {
        self.runtime
            .block_on(async { self.provider.get_transaction_count(owner).latest().await })
            .unwrap()
    }

    pub fn eth_balance(&self, owner: Address) -> U256 {
        self.runtime
            .block_on(async { self.provider.get_balance(owner).latest().await })
            .unwrap()
    }

    pub fn token_balance(&self, token: Address, owner: Address) -> U256 {
        let call = TransactionRequest::default()
            .to(token)
            .input(balanceOfCall { owner }.abi_encode().into());
        let out = self
            .runtime
            .block_on(async { self.provider.call(call).block(BlockId::latest()).await })
            .unwrap();
        balanceOfCall::abi_decode_returns(&out).unwrap()
    }

    pub fn latest_block_timestamp(&self) -> u64 {
        self.runtime
            .block_on(async {
                self.provider
                    .get_block_by_number(BlockNumberOrTag::Latest)
                    .await
            })
            .unwrap()
            .unwrap()
            .header
            .timestamp
    }
}

pub type Answer = (Vec<(Duration, Value)>, Result<Value, (String, String)>);

pub struct Engine {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Engine {
    pub fn start() -> Self {
        Self::start_with_env(&[])
    }

    pub fn start_with_env(envs: &[(&str, &str)]) -> Self {
        Self::spawn_inner(envs, false)
    }

    pub fn start_clean_env(envs: &[(&str, &str)]) -> Self {
        Self::spawn_inner(envs, true)
    }

    fn spawn_inner(envs: &[(&str, &str)], clear_proxy: bool) -> Self {
        let mut cmd = Command::new(binary("cloak-wallet"));
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if clear_proxy {
            cmd.env_remove("HTTPS_PROXY")
                .env_remove("CLOAK_WALLET_NO_PROXY");
        }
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

    pub fn send_raw_line(&mut self, request: &Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
    }

    pub fn read_next_json(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = self.output.read_line(&mut line).unwrap();
        if n == 0 {
            None
        } else {
            Some(serde_json::from_str(&line).unwrap())
        }
    }

    pub fn call(&mut self, request: &Value) -> Answer {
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
                let err = &value["error"];
                let text = |f: &str| err[f].as_str().unwrap().to_owned();
                return (progress, Err((text("code"), text("message"))));
            }
        }
    }

    pub fn ok(&mut self, request: Value) -> Value {
        match self.call(&request).1 {
            Ok(v) => v,
            Err((c, m)) => panic!("{} failed: {c}: {m}", request["op"]),
        }
    }

    pub fn refused(&mut self, request: Value) -> (String, String) {
        match self.call(&request).1 {
            Ok(v) => panic!("{} was not refused: {v}", request["op"]),
            Err(e) => e,
        }
    }

    pub fn err_code(&mut self, request: Value) -> String {
        self.refused(request).0
    }

    pub fn phrase(&mut self) -> String {
        self.ok(json!({"op": "phrase"}))["phrase"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub fn open(&mut self, secret: Value, network: Value, folder: &str) -> Value {
        self.ok(
            json!({"op": "open", "secret": secret, "network": network, "stateDirectory": folder}),
        )
    }

    pub fn finish(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }

    pub fn kill(mut self) {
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

pub fn viewing_key(phrase: &str) -> String {
    #[derive(Serialize)]
    struct Shared {
        vpriv: String,
        spub: String,
    }
    let (spending, viewing) = railgun_keys(phrase).unwrap();
    let shared = Shared {
        vpriv: hex::encode(viewing.as_bytes()),
        spub: hex::encode(pack_spending_public_key(&spending.public_key())),
    };
    hex::encode(rmp_serde::to_vec_named(&shared).unwrap())
}

pub fn amount(value: &Value) -> U256 {
    value.as_str().unwrap().parse().unwrap()
}

pub fn private<'a>(snapshot: &'a Value, token: &str) -> &'a Value {
    snapshot["private"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["token"] == token)
        .unwrap_or_else(|| panic!("no private row for {token}"))
}

pub fn public_eth(snapshot: &Value) -> U256 {
    assert_eq!(snapshot["public"][0]["symbol"], "ETH");
    amount(&snapshot["public"][0]["amount"])
}

pub fn public_usdc(snapshot: &Value) -> U256 {
    assert_eq!(snapshot["public"][1]["symbol"], "USDC");
    amount(&snapshot["public"][1]["amount"])
}

pub fn quote_and_send(
    engine: &mut Engine,
    action: Value,
) -> (Value, Value, Vec<(Duration, Value)>) {
    let quote = engine.ok(json!({"op": "quote", "action": action}));
    let (progress, answer) = engine.call(&json!({"op": "send", "quote": quote}));
    let sent = answer.unwrap_or_else(|(c, m)| panic!("send failed: {c}: {m}"));
    (quote, sent, progress)
}

pub fn find_state2_file(dir: &str) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("state2"))
        .expect("expected opaque .state2 file in state directory")
}

/// Seeds a zero-ETH shielded wallet (`Wallet B`) funded privately with `amount_usdc` from `Wallet A`.
pub fn seed_zero_eth_shielded_wallet(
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

pub fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_content_length(head: &str) -> usize {
    head.lines()
        .skip(1)
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0)
}

pub fn read_http_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_len = parse_content_length(&head);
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

pub fn write_http_json(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

pub async fn read_http_request_async(
    stream: &mut tokio::net::TcpStream,
) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_len = parse_content_length(&head);
    while buf.len() < header_end + content_len {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[header_end..buf.len().min(header_end + content_len)].to_vec();
    Some((head, body))
}

pub async fn write_http_json_async(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

pub fn spawn_canary_listener() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            drop(incoming);
        }
    });
    (port, hits)
}

pub fn spawn_dropping_proxy_recorder() -> (u16, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let auth_tags = Arc::new(Mutex::new(Vec::<String>::new()));
    let (hits_bg, tags_bg) = (Arc::clone(&hits), Arc::clone(&auth_tags));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = [0u8; 4096];
            if let Ok(n) = stream.read(&mut buf) {
                for line in String::from_utf8_lossy(&buf[..n]).lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("proxy-authorization")
                    {
                        tags_bg.lock().unwrap().push(v.trim().to_owned());
                    }
                }
            }
            drop(stream);
        }
    });
    (port, hits, auth_tags)
}

pub fn spawn_connect_proxy() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let auth_tags = Arc::new(Mutex::new(Vec::<String>::new()));
    let tags_bg = Arc::clone(&auth_tags);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let tags_conn = Arc::clone(&tags_bg);
            std::thread::spawn(move || {
                let mut client = incoming;
                let _ = client.set_read_timeout(Some(Duration::from_secs(45)));
                let mut req_buf = Vec::new();
                let mut tmp = [0u8; 1024];
                while find_subslice(&req_buf, b"\r\n\r\n").is_none() {
                    let Ok(n) = client.read(&mut tmp) else { return };
                    if n == 0 || req_buf.len() > 16_384 {
                        return;
                    }
                    req_buf.extend_from_slice(&tmp[..n]);
                }
                let head = String::from_utf8_lossy(&req_buf);
                let mut lines = head.lines();
                let mut parts = lines.next().unwrap_or("").split_whitespace();
                let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                for line in lines {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("proxy-authorization")
                    {
                        tags_conn.lock().unwrap().push(v.trim().to_owned());
                    }
                }
                if method != "CONNECT" || target.is_empty() {
                    let _ = client.write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n");
                    return;
                }
                let Ok(mut upstream) = TcpStream::connect(target) else {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    return;
                };
                let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                let (mut c_read, mut u_write) =
                    (client.try_clone().unwrap(), upstream.try_clone().unwrap());
                let t1 = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut c_read, &mut u_write);
                    let _ = u_write.shutdown(Shutdown::Write);
                });
                let _ = std::io::copy(&mut upstream, &mut client);
                let _ = client.shutdown(Shutdown::Write);
                let _ = t1.join();
            });
        }
    });
    (port, auth_tags)
}

pub fn eip712_secret_derivation_hash(purpose: &str, address_hash: B256, salt: B256) -> B256 {
    let mut dom = [0u8; 32 * 5];
    dom[0..32].copy_from_slice(
        keccak256(
            b"EIP712Domain(string name,string version,address verifyingContract,bytes32 salt)",
        )
        .as_slice(),
    );
    dom[32..64].copy_from_slice(keccak256(b"Standardized Secret Derivation").as_slice());
    dom[64..96].copy_from_slice(keccak256(b"1").as_slice());
    dom[128..160].copy_from_slice(salt.as_slice());
    let domain_sep = keccak256(dom);

    let mut st = [0u8; 32 * 3];
    st[0..32].copy_from_slice(
        keccak256(b"SecretDerivation(string purpose,bytes32 addressHash)").as_slice(),
    );
    st[32..64].copy_from_slice(keccak256(purpose.as_bytes()).as_slice());
    st[64..96].copy_from_slice(address_hash.as_slice());
    let struct_hash = keccak256(st);

    let mut digest = [0u8; 66];
    digest[0] = 0x19;
    digest[1] = 0x01;
    digest[2..34].copy_from_slice(domain_sep.as_slice());
    digest[34..66].copy_from_slice(struct_hash.as_slice());
    keccak256(digest)
}

pub fn sign_pp_derivation(signer: &PrivateKeySigner) -> (String, String, String) {
    let addr = signer.address().to_checksum(None);
    let address_hash = keccak256(signer.address().as_slice());
    let salt = keccak256(b"TODO-privacy-pools-v2");
    let sig = signer
        .sign_hash_sync(&eip712_secret_derivation_hash(
            PP_PURPOSE,
            address_hash,
            salt,
        ))
        .unwrap();
    (
        format!("0x{}", hex::encode(sig.as_bytes())),
        addr,
        format!("0x{}", hex::encode(address_hash.as_slice())),
    )
}

pub fn allow_all_pp_roles(policy: &mut BrokerPolicy, url: &str) {
    for role in ALL_PP_ROLES {
        policy.allow_url(role, url).unwrap();
    }
}

pub fn build_rpc_broker(
    rpc_url: &str,
    allow_loopback: bool,
    timeout_secs: u64,
) -> PrivacyPoolsBroker {
    let mut policy = BrokerPolicy::new(Duration::from_secs(timeout_secs));
    policy.allow_loopback_http_for_tests = allow_loopback;
    policy.allow_url(BrokerRole::PpRpc, rpc_url).unwrap();
    PrivacyPoolsBroker::new(policy)
}

pub fn circuit_files_json(f: &VerifiedCircuitFiles) -> Value {
    json!({
        "wasmPath": f.wasm_path,
        "wasmSha256": f.wasm_sha256,
        "provingKeyPath": f.proving_key_path,
        "provingKeySha256": f.proving_key_sha256,
        "verificationKeyPath": f.verification_key_path,
        "verificationKeySha256": f.verification_key_sha256,
    })
}

pub async fn broker_rpc_raw(
    broker: &mut PrivacyPoolsBroker,
    rpc_url: &str,
    op_id: &str,
    method: &str,
    params: Value,
) -> Value {
    let payload =
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .unwrap();
    let headers = BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]);
    let resp = broker
        .execute(&BrokerHttpRequest {
            role: BrokerRole::PpRpc,
            op_id: op_id.to_owned(),
            method: "POST".to_owned(),
            url: rpc_url.to_owned(),
            headers,
            body_base64: Some(base64_encode(&payload)),
        })
        .await
        .unwrap_or_else(|e| {
            panic!(
                "broker RPC {method} ({op_id}) failed: {e:?}, trace={:?}",
                broker.trace().last()
            )
        });
    assert_eq!(resp.status, 200, "unexpected HTTP status on {method}");
    let body = base64_decode(&resp.body_base64).expect("base64 decode");
    serde_json::from_slice(&body).expect("json decode")
}

pub async fn broker_rpc(
    broker: &mut PrivacyPoolsBroker,
    rpc_url: &str,
    op_id: &str,
    method: &str,
    params: Value,
) -> Value {
    let parsed = broker_rpc_raw(broker, rpc_url, op_id, method, params).await;
    assert!(
        parsed.get("error").is_none() || parsed["error"].is_null(),
        "RPC error on {method}: {parsed}"
    );
    parsed["result"].clone()
}

pub async fn wait_for_live_receipt(
    broker: &mut PrivacyPoolsBroker,
    rpc_url: &str,
    op_prefix: &str,
    tx_hash: &str,
    max_polls: usize,
) -> Value {
    for attempt in 0..max_polls {
        let rcpt = broker_rpc(
            broker,
            rpc_url,
            &format!("{op_prefix}_poll_{attempt}"),
            "eth_getTransactionReceipt",
            json!([tx_hash]),
        )
        .await;
        if !rcpt.is_null() {
            return rcpt;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    panic!("Timed out waiting for live receipt for {tx_hash}");
}

pub fn parse_u256_hex(hex_str: &str) -> U256 {
    let trimmed = hex_str.trim().trim_start_matches("0x");
    if trimmed.is_empty() {
        U256::ZERO
    } else {
        U256::from_str_radix(trimmed, 16).unwrap()
    }
}

pub fn parse_u64_hex(hex_str: &str) -> u64 {
    let trimmed = hex_str.trim().trim_start_matches("0x");
    if trimmed.is_empty() {
        0
    } else {
        u64::from_str_radix(trimmed, 16).unwrap()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn sign_eip1559_raw(
    signer: &PrivateKeySigner,
    chain_id: u64,
    nonce: u64,
    to: TxKind,
    value: U256,
    input: Vec<u8>,
    gas_limit: u64,
    max_fee_per_gas: u128,
    max_priority_fee_per_gas: u128,
) -> (String, String) {
    let tx = TxEip1559 {
        chain_id,
        nonce,
        gas_limit,
        max_fee_per_gas,
        max_priority_fee_per_gas,
        to,
        value,
        input: Bytes::from(input),
        access_list: Default::default(),
    };
    let sig = signer.sign_hash_sync(&tx.signature_hash()).unwrap();
    let raw = TxEnvelope::Eip1559(tx.into_signed(sig)).encoded_2718();
    (
        format!("{:#x}", keccak256(&raw)),
        format!("0x{}", hex::encode(raw)),
    )
}

pub struct AnvilGuard {
    pub child: Child,
    pub rpc_url: String,
}

impl Drop for AnvilGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn curl_rpc(url: &str, method: &str, params: Value) -> Result<Value, String> {
    let body = serde_json::to_string(
        &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
    )
    .unwrap();
    let out = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "30",
            "--noproxy",
            "*",
            "-H",
            "content-type: application/json",
            "-d",
            &body,
            url,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

pub fn spawn_anvil_fork(fork_url: &str, chain_id: u64) -> AnvilGuard {
    let anvil = find_bin("anvil", Some(".foundry/bin/anvil"));
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rpc_url = format!("http://127.0.0.1:{port}");
    let child = Command::new(anvil)
        .args([
            "--fork-url",
            fork_url,
            "--chain-id",
            &chain_id.to_string(),
            "--port",
            &port.to_string(),
            "--host",
            "127.0.0.1",
            "--silent",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn anvil fork");
    let guard = AnvilGuard { child, rpc_url };
    for _ in 0..80 {
        if curl_rpc(&guard.rpc_url, "eth_chainId", json!([]))
            .ok()
            .and_then(|v| v.get("result").cloned())
            .is_some()
        {
            return guard;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("anvil fork for {fork_url} did not become ready");
}

pub fn fork_max_fee(rpc_url: &str) -> u128 {
    let block =
        curl_rpc(rpc_url, "eth_getBlockByNumber", json!(["latest", false])).unwrap()["result"]
            .clone();
    let base_fee = block
        .get("baseFeePerGas")
        .and_then(Value::as_str)
        .map(parse_u256_hex)
        .unwrap_or(U256::from(1_000_000_000u64));
    base_fee
        .saturating_mul(U256::from(4u64))
        .saturating_add(U256::from(20_000_000_000u64))
        .try_into()
        .unwrap()
}

pub fn wait_for_mined_receipt(rpc_url: &str, tx_hash: &str) -> Value {
    for _ in 0..30 {
        let rcpt =
            curl_rpc(rpc_url, "eth_getTransactionReceipt", json!([tx_hash])).unwrap()["result"]
                .clone();
        if !rcpt.is_null() {
            return rcpt;
        }
        let _ = curl_rpc(rpc_url, "evm_mine", json!([]));
        std::thread::sleep(Duration::from_millis(100));
    }
    Value::Null
}

pub fn encode_erc20_word_call(selector: [u8; 4], arg1: Address, arg2: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(if arg2.is_some() { 68 } else { 36 });
    out.extend_from_slice(&selector);
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(arg1.as_slice());
    if let Some(word2) = arg2 {
        out.extend_from_slice(&vec![0u8; 32 - word2.len()]);
        out.extend_from_slice(word2);
    }
    out
}
