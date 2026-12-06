//! Drives the real `cloak-wallet` binary over its standard input and output against a test chain
//! started with the real `cloak-wallet-testchain` binary. Build the whole workspace first, then
//! run serially:
//!
//! ```sh
//! nice -n 10 cargo build --release --locked -j 6
//! nice -n 10 cargo test --release --locked -j 6 -- --test-threads=1 --nocapture
//! ```

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

use alloy::{
    eips::BlockId,
    primitives::{Address, U256, address},
    providers::{DynProvider, Provider, RootProvider},
    rpc::types::TransactionRequest,
    sol,
    sol_types::SolCall,
};
use cloak_wallet::keys::{pack_spending_public_key, railgun_keys};
use kohaku_railgun::crypto::keys::ByteKey;
use serde::Serialize;
use serde_json::{Value, json};

sol! {
    function balanceOf(address owner) external view returns (uint256);
}

/// Where the withdraw goes: an address no wallet in these checks holds.
const THIRD: Address = address!("0x1111111111111111111111111111111111111111");
/// Nothing listens here.
const UNREACHABLE: &str = "http://127.0.0.1:1";

fn binary(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_cloak-wallet")).with_file_name(name);
    assert!(
        path.exists(),
        "build the whole workspace first: {name} is missing"
    );
    path
}

/// A folder of its own under Cargo's temporary folder, removed when the check ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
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

    /// The test chain's description with an RPC address nothing listens on.
    fn unreachable(&self) -> Value {
        json!({"chainID": 31337, "rpc": UNREACHABLE, "testChain": self.description})
    }

    fn usdc(&self) -> Address {
        self.description["usdc"].as_str().unwrap().parse().unwrap()
    }

    /// End of file on its standard input stops it; it removes its file.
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

/// Direct reads of the test chain, independent of the engine.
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
}

struct Engine {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

/// The progress lines of one request, each with the time it arrived after the request was
/// written, and the final answer: the `ok` value or the error's code and message.
type Answer = (Vec<(Duration, Value)>, Result<Value, (String, String)>);

impl Engine {
    fn start() -> Self {
        let mut child = Command::new(binary("cloak-wallet"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    fn call(&mut self, request: &Value) -> Answer {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let sent = Instant::now();
        let mut progress = Vec::new();
        loop {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "the engine stopped"
            );
            let mut value: Value = serde_json::from_str(&line).unwrap();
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

    /// The error code of a request that must be refused.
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

    /// End of file on standard input: the engine exits with status 0.
    fn finish(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }

    /// Kills the process, as the app may at any time.
    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A RAILGUN shareable viewing key for the phrase's wallet: hex of a MessagePack map with the
/// viewing private key and the packed spending public key.
fn viewing_key(phrase: &str) -> String {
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

fn amount(value: &Value) -> U256 {
    value.as_str().unwrap().parse().unwrap()
}

/// The private row of `token` in a snapshot.
fn private<'a>(snapshot: &'a Value, token: &str) -> &'a Value {
    snapshot["private"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["token"] == token)
        .unwrap_or_else(|| panic!("no private row for {token}"))
}

fn public_eth(snapshot: &Value) -> U256 {
    assert_eq!(snapshot["public"][0]["symbol"], "ETH");
    amount(&snapshot["public"][0]["amount"])
}

fn public_usdc(snapshot: &Value) -> U256 {
    assert_eq!(snapshot["public"][1]["symbol"], "USDC");
    amount(&snapshot["public"][1]["amount"])
}

fn quote_and_send(engine: &mut Engine, action: Value) -> (Value, Value, Vec<(Duration, Value)>) {
    let quote = engine.ok(json!({"op": "quote", "action": action}));
    let (progress, answer) = engine.call(&json!({"op": "send", "quote": quote}));
    let sent = answer.unwrap_or_else(|(code, message)| panic!("send failed: {code}: {message}"));
    (quote, sent, progress)
}

/// Seconds from the `from` step's progress line to the `to` step's.
fn between(progress: &[(Duration, Value)], from: &str, to: &str) -> f64 {
    let at = |step: &str| {
        progress
            .iter()
            .find(|(_, line)| line["step"] == step)
            .unwrap_or_else(|| panic!("no {step} step"))
            .0
    };
    (at(to) - at(from)).as_secs_f64()
}

/// Checks 1 to 7 and 9 of the brief, in order, on one test chain.
#[test]
fn deposit_send_withdraw_restart_view_and_damage() {
    let folder = Folder::new("flows");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let weth = test_chain.description["weth"].as_str().unwrap().to_owned();
    let mut engine = Engine::start();

    // 1. New phrase, open, faucet.
    let phrase = engine.phrase();
    assert_eq!(phrase.split(' ').count(), 12);
    let opened = engine.open(
        json!({"phrase": phrase}),
        test_chain.network(),
        &folder.join("a"),
    );
    assert_eq!(opened["canSend"], true);
    assert_eq!(opened["snapshot"], Value::Null);
    let (progress, answer) = engine.call(&json!({"op": "sync"}));
    answer.unwrap();
    assert!(!progress.is_empty() && progress.iter().all(|(_, line)| line["target"].is_u64()));
    let funded = engine.ok(json!({"op": "faucet"}));
    assert_eq!(
        public_eth(&funded),
        U256::from(10_000_000_000_000_000_000u128)
    );
    assert_eq!(public_usdc(&funded), U256::from(1_000_000_000u64));
    assert_eq!(funded["public"][1]["token"], usdc);
    assert_eq!(
        funded["private"],
        json!([{"token": usdc, "symbol": "USDC", "decimals": 6, "available": "0", "pending": "0"}])
    );
    println!("1. faucet: 10 ETH and 1,000 USDC public, nothing private");

    // 2. Deposit 100 USDC: an approval and the shield.
    let (quote, sent, progress) = quote_and_send(
        &mut engine,
        json!({"kind": "deposit", "token": usdc, "amount": "100000000"}),
    );
    assert_eq!(quote["protocolFee"], "250000");
    assert_eq!(quote["arrives"], "99750000");
    assert_eq!(quote["transactions"].as_array().unwrap().len(), 2);
    assert_eq!(sent["transactions"].as_array().unwrap().len(), 2);
    let steps: Vec<_> = progress
        .iter()
        .map(|(_, line)| line["step"].clone())
        .collect();
    assert_eq!(steps, [json!("sending"), json!("confirming")]);
    let deposited = &sent["snapshot"];
    assert_eq!(private(deposited, &usdc)["available"], "99750000");
    assert_eq!(public_usdc(deposited), U256::from(900_000_000u64));
    let spent_eth = public_eth(&funded) - public_eth(deposited);
    assert!(spent_eth <= amount(&quote["networkFee"]));
    println!(
        "2. deposit 100 USDC: 99.75 private, 900 public; network fee {spent_eth} wei, quoted at most {}",
        amount(&quote["networkFee"])
    );

    // 3. Deposit 1 ETH: it arrives as WETH.
    let (quote, sent, _) = quote_and_send(
        &mut engine,
        json!({"kind": "deposit", "token": null, "amount": "1000000000000000000"}),
    );
    assert_eq!(quote["arrives"], "997500000000000000");
    assert_eq!(quote["transactions"].as_array().unwrap().len(), 1);
    let wrapped = &sent["snapshot"];
    assert_eq!(private(wrapped, &weth)["available"], "997500000000000000");
    assert_eq!(private(wrapped, &weth)["symbol"], "WETH");
    assert_eq!(wrapped["private"][0]["token"], usdc);
    let spent_eth = public_eth(deposited) - public_eth(wrapped);
    assert!(spent_eth >= U256::from(10u128.pow(18)));
    assert!(spent_eth <= U256::from(10u128.pow(18)) + amount(&quote["networkFee"]));
    println!("3. deposit 1 ETH: 0.9975 WETH private");

    // 4. Send 40 USDC to a second wallet in its own process and folder.
    let mut second = Engine::start();
    let second_phrase = second.phrase();
    let second_opened = second.open(
        json!({"phrase": second_phrase}),
        test_chain.network(),
        &folder.join("b"),
    );
    let (quote, sent, progress) = quote_and_send(
        &mut engine,
        json!({"kind": "send", "token": usdc, "amount": "40000000", "to": second_opened["privateAddress"]}),
    );
    assert_eq!(quote["protocolFee"], "0");
    assert_eq!(quote["arrives"], "40000000");
    let steps: Vec<_> = progress
        .iter()
        .map(|(_, line)| line["step"].clone())
        .collect();
    assert_eq!(
        steps,
        [json!("proving"), json!("sending"), json!("confirming")]
    );
    let send_proving = between(&progress, "proving", "sending");
    let after_send = &sent["snapshot"];
    assert_eq!(private(after_send, &usdc)["available"], "59750000");
    assert!(public_eth(wrapped) - public_eth(after_send) <= amount(&quote["networkFee"]));
    let received = second.ok(json!({"op": "sync"}));
    assert_eq!(private(&received, &usdc)["available"], "40000000");
    assert_eq!(private(&received, &usdc)["pending"], "0");
    second.finish();
    println!(
        "4. send 40 USDC: sender 59.75 private, receiver 40 available; proving and checks took {send_proving:.1} s"
    );

    // 5. Withdraw 20 USDC to a third, public address.
    let (quote, sent, progress) = quote_and_send(
        &mut engine,
        json!({"kind": "withdraw", "token": usdc, "amount": "20000000", "to": THIRD.to_checksum(None)}),
    );
    assert_eq!(quote["protocolFee"], "50000");
    assert_eq!(quote["arrives"], "19950000");
    let withdraw_proving = between(&progress, "proving", "sending");
    let withdrawn = sent["snapshot"].clone();
    assert_eq!(private(&withdrawn, &usdc)["available"], "39750000");
    assert_eq!(
        chain.token_balance(test_chain.usdc(), THIRD),
        U256::from(19_950_000u64)
    );
    println!(
        "5. withdraw 20 USDC: third address got 19.95, sender 39.75 private; proving and checks took {withdraw_proving:.1} s"
    );

    // 6. Kill, then restart with the chain unreachable.
    engine.kill();
    let mut restarted = Engine::start();
    let reopened = restarted.open(
        json!({"phrase": phrase}),
        test_chain.unreachable(),
        &folder.join("a"),
    );
    assert_eq!(reopened["snapshot"], withdrawn);
    assert_eq!(
        private(&reopened["snapshot"], &usdc)["available"],
        "39750000"
    );
    let (code, _) = restarted.refused(json!({"op": "sync"}));
    assert_eq!(code, "network");
    restarted.finish();
    println!("6. restart offline: open returned the saved snapshot, sync answered network");

    // 7. The same wallet from its viewing key.
    let mut viewer = Engine::start();
    let viewed = viewer.open(
        json!({"viewingKey": viewing_key(&phrase)}),
        test_chain.network(),
        &folder.join("view"),
    );
    assert_eq!(viewed["walletID"], opened["walletID"]);
    assert_eq!(viewed["privateAddress"], opened["privateAddress"]);
    assert_eq!(viewed["publicAddress"], Value::Null);
    assert_eq!(viewed["canSend"], false);
    let seen = viewer.ok(json!({"op": "sync"}));
    assert_eq!(seen["private"], withdrawn["private"]);
    assert_eq!(seen["public"], json!([]));
    let (code, _) = viewer.refused(json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "1", "to": opened["privateAddress"]}}));
    assert_eq!(code, "view-only");
    viewer.finish();
    println!(
        "7. viewing key: same wallet ID, address and private balances; quote answered view-only"
    );

    // 9. One flipped byte in the state file.
    let state = format!(
        "{}/{}-31337-{}.state",
        folder.join("a"),
        opened["walletID"].as_str().unwrap(),
        test_chain.description["instance"].as_str().unwrap()
    );
    let mut sealed = fs::read(&state).unwrap();
    let middle = sealed.len() / 2;
    sealed[middle] ^= 0x01;
    fs::write(&state, sealed).unwrap();
    let mut damaged = Engine::start();
    let (code, _) = damaged.refused(json!({"op": "open", "secret": {"phrase": phrase}, "network": test_chain.network(), "stateDirectory": folder.join("a")}));
    assert_eq!(code, "state-unreadable");
    damaged.finish();
    println!("9. flipped byte: state-unreadable");

    drop(chain);
    test_chain.stop();
}

/// Check 8 of the brief: refusals that send nothing.
#[test]
fn refusals_send_nothing() {
    let folder = Folder::new("refusals");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let mut engine = Engine::start();
    let phrase = engine.phrase();
    let opened = engine.open(
        json!({"phrase": phrase}),
        test_chain.network(),
        &folder.join("a"),
    );
    let owner: Address = opened["publicAddress"].as_str().unwrap().parse().unwrap();
    let own_address = opened["privateAddress"].clone();
    engine.ok(json!({"op": "faucet"}));
    let (deposited_quote, deposited, _) = quote_and_send(
        &mut engine,
        json!({"kind": "deposit", "token": usdc, "amount": "10000000"}),
    );
    let all_eth = public_eth(&deposited["snapshot"]).to_string();
    let before = chain.transaction_count(owner);

    // Replaying an already-sent quote must be refused without broadcasting a second transaction.
    let (code, message) = engine.refused(json!({"op": "send", "quote": deposited_quote}));
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("rejected", "This quote is out of date. Get a new quote.")
    );

    let refusals = [
        (
            json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "10000000", "to": own_address}}),
            "insufficient-funds",
            "Not enough USDC in the private wallet.",
        ),
        (
            json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "1000000", "to": "0zk1qyk9nn28x0u3rwn5pknglda68wrn7gw6"}}),
            "invalid-address",
            "That address is not a private address.",
        ),
        (
            json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": "0x12345"}}),
            "invalid-address",
            "That address is not a public address.",
        ),
        (
            json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "0", "to": own_address}}),
            "invalid-amount",
            "The amount must be more than zero.",
        ),
        (
            json!({"op": "quote", "action": {"kind": "deposit", "token": null, "amount": all_eth}}),
            "insufficient-funds",
            "Leave some ETH for the network fee.",
        ),
    ];
    for (request, expected_code, expected_message) in refusals {
        let (code, message) = engine.refused(request);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (expected_code, expected_message)
        );
    }

    // A real quote whose action is then raised past the balance.
    let mut quote = engine.ok(json!({"op": "quote", "action": {"kind": "send", "token": usdc, "amount": "1000000", "to": own_address}}));
    quote["action"]["amount"] = json!("50000000");
    let (code, _) = engine.refused(json!({"op": "send", "quote": quote}));
    assert_eq!(code, "insufficient-funds");

    // A withdraw quote whose fee no longer matches the pool's.
    let mut quote = engine.ok(json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": THIRD.to_checksum(None)}}));
    assert_eq!(
        (quote["protocolFee"].as_str(), quote["arrives"].as_str()),
        (Some("2500"), Some("997500"))
    );
    quote["protocolFee"] = json!("0");
    quote["arrives"] = json!("1000000");
    let (code, message) = engine.refused(json!({"op": "send", "quote": quote}));
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("rejected", "This quote is out of date. Get a new quote.")
    );

    // A withdraw quote whose recipient was tampered after quoting is refused without broadcast.
    let mut tampered = engine.ok(json!({"op": "quote", "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": THIRD.to_checksum(None)}}));
    tampered["action"]["to"] = json!(owner.to_checksum(None));
    let (code, message) = engine.refused(json!({"op": "send", "quote": tampered}));
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("rejected", "This quote is out of date. Get a new quote.")
    );

    assert_eq!(
        chain.transaction_count(owner),
        before,
        "a refusal sent a transaction"
    );
    engine.finish();

    // The faucet on Ethereum is refused before any network is used.
    let mut on_ethereum = Engine::start();
    on_ethereum.open(
        json!({"phrase": phrase}),
        json!({"chainID": 1, "rpc": UNREACHABLE}),
        &folder.join("ethereum"),
    );
    let (code, _) = on_ethereum.refused(json!({"op": "faucet"}));
    assert_eq!(code, "not-test-chain");
    on_ethereum.finish();
    println!("8. refusals: nothing sent");

    drop(chain);
    test_chain.stop();
}

/// Live and read-only: the public demo viewing key on Ethereum mainnet, synced twice.
#[test]
#[ignore = "reads Ethereum mainnet through public services"]
fn mainnet_viewing_key_sync() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/mainnet-demo-wallet.json")).unwrap();
    let folder = Folder::new("mainnet");
    let network =
        json!({"chainID": fixture["chainID"], "rpc": "https://ethereum-rpc.publicnode.com"});
    let secret = json!({"viewingKey": fixture["viewingKey"]});
    let mut engine = Engine::start();
    let began = Instant::now();
    let opened = engine.open(secret.clone(), network.clone(), &folder.join("state"));
    println!("open: {:.1} s", began.elapsed().as_secs_f64());
    let mut snapshot = Value::Null;
    for round in 1..=2 {
        let began = Instant::now();
        let (progress, answer) = engine.call(&json!({"op": "sync"}));
        let took = began.elapsed();
        // The longest time without a line, from the request to the answer.
        let times: Vec<Duration> = std::iter::once(Duration::ZERO)
            .chain(progress.iter().map(|(at, _)| *at))
            .chain(std::iter::once(took))
            .collect();
        let silence = times
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).as_secs_f64())
            .fold(0.0, f64::max);
        println!(
            "sync {round}: {:.1} s, {} progress lines, longest silence {silence:.1} s",
            took.as_secs_f64(),
            progress.len(),
        );
        // Each new line once; the repeats in between only keep the line alive.
        let mut last = &Value::Null;
        for (at, line) in &progress {
            if line != last {
                println!("  {:7.1} s {line}", at.as_secs_f64());
                last = line;
            }
        }
        snapshot =
            answer.unwrap_or_else(|(code, message)| panic!("sync {round}: {code}: {message}"));
        println!("  snapshot: {snapshot}");
    }
    let state = folder.join(&format!(
        "state/{}-1.state",
        opened["walletID"].as_str().unwrap()
    ));
    println!("state file: {} bytes", fs::metadata(state).unwrap().len());
    engine.finish();

    // Opening again reads the saved state and uses no network.
    let mut again = Engine::start();
    let began = Instant::now();
    let reopened = again.open(secret, network, &folder.join("state"));
    println!(
        "open with saved state: {:.1} s",
        began.elapsed().as_secs_f64()
    );
    assert_eq!(reopened["snapshot"], snapshot);
    again.finish();
}
