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
    signers::{SignerSync, local::PrivateKeySigner},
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
const UNREACHABLE: &str = "https://127.0.0.1:1";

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

    fn eth_balance(&self, owner: Address) -> U256 {
        self.runtime
            .block_on(async { self.provider.get_balance(owner).latest().await })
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
    fn start_with_env(extra_env: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(binary("cloak-wallet"));
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd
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

    fn start() -> Self {
        Self::start_with_env(&[])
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

    // 9. Opaque v2 state filename + one flipped byte rejected as state-unreadable.
    let legacy_path = format!(
        "{}/{}-31337-{}.state",
        folder.join("a"),
        opened["walletID"].as_str().unwrap(),
        test_chain.description["instance"].as_str().unwrap()
    );
    assert!(
        !Path::new(&legacy_path).exists(),
        "v2 state should not leave plaintext wallet-id filename behind"
    );
    let state = fs::read_dir(folder.join("a"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.extension().and_then(|ext| ext.to_str()) == Some("state2")
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("tc-"))
        })
        .expect("opaque tc-*.state2 file should exist");
    let mut sealed = fs::read(&state).unwrap();
    let middle = sealed.len() / 2;
    sealed[middle] ^= 0x01;
    fs::write(&state, sealed).unwrap();
    let mut damaged = Engine::start();
    let (code, _) = damaged.refused(json!({"op": "open", "secret": {"phrase": phrase}, "network": test_chain.network(), "stateDirectory": folder.join("a")}));
    assert_eq!(code, "state-unreadable");
    damaged.finish();
    println!("9. opaque v2 state + flipped byte: state-unreadable");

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

/// Phase 1 end-to-end: zero-ETH gasless `public_broadcaster` private send & withdrawal,
/// on-chain Chainlink oracle abusive-fee refusal, EIP-55 mixed-case checksum refusal,
/// broadcaster shielded fee receipt verification, and alternate-broadcaster shared-nullifier retry.
#[test]
fn gasless_broadcaster_zero_eth_oracle_and_retry_safety() {
    const TEST_BROADCASTER_MNEMONIC: &str =
        "test test test test test test test test test test test junk";

    let folder = Folder::new("phase1-gasless");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let broadcaster_url = test_chain.description["broadcasterUrl"]
        .as_str()
        .expect("test chain broadcasterUrl")
        .to_owned();
    let broadcaster_addr = test_chain.description["broadcasterAddress"]
        .as_str()
        .expect("test chain broadcasterAddress")
        .to_owned();

    // 1. Wallet A funds and sends 50 USDC privately to zero-ETH Wallet B.
    let mut wallet_a = Engine::start();
    let phrase_a = wallet_a.phrase();
    wallet_a.open(
        json!({"phrase": phrase_a}),
        test_chain.network(),
        &folder.join("a"),
    );
    wallet_a.ok(json!({"op": "faucet"}));
    quote_and_send(
        &mut wallet_a,
        json!({"kind": "deposit", "token": usdc, "amount": "100000000"}),
    );

    let mut wallet_b = Engine::start();
    let phrase_b = wallet_b.phrase();
    let opened_b = wallet_b.open(
        json!({"phrase": phrase_b}),
        test_chain.network(),
        &folder.join("b"),
    );
    let owner_b: Address = opened_b["publicAddress"].as_str().unwrap().parse().unwrap();
    let addr_b = opened_b["privateAddress"].as_str().unwrap().to_owned();

    let mut wallet_c = Engine::start();
    let phrase_c = wallet_c.phrase();
    let opened_c = wallet_c.open(
        json!({"phrase": phrase_c}),
        test_chain.network(),
        &folder.join("c"),
    );
    let addr_c = opened_c["privateAddress"].as_str().unwrap().to_owned();

    quote_and_send(
        &mut wallet_a,
        json!({"kind": "send", "token": usdc, "amount": "50000000", "to": addr_b}),
    );
    wallet_a.finish();

    let synced_b = wallet_b.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced_b, &usdc)["available"], "50000000");
    assert_eq!(public_eth(&synced_b), U256::ZERO);
    assert_eq!(chain.transaction_count(owner_b), 0);

    // 2. Abusive broadcaster fee (40 USDC) is rejected by Chainlink mock oracle BEFORE proving.
    let (code, _) = wallet_b.refused(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_c},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "40000000",
                "maxFeeCap": "45000000"
            }
        }
    }));
    assert_eq!(code, "rejected");

    // 3. Mixed-case bad EIP-55 checksum on withdraw is refused.
    let bad_checksum = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAEd"; // flipped last 'e' -> 'E'
    let (code, _) = wallet_b.refused(json!({
        "op": "quote",
        "action": {"kind": "withdraw", "token": usdc, "amount": "1000000", "to": bad_checksum}
    }));
    assert_eq!(code, "invalid-address");

    // 4. Real zero-ETH gasless private send (20 USDC + 0.20 USDC broadcaster fee).
    let gasless_quote = wallet_b.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "20000000", "to": addr_c},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    assert_eq!(gasless_quote["broadcastMode"], "public_broadcaster");
    assert_eq!(gasless_quote["oracleSanity"]["verified"], true);
    let sent = wallet_b.ok(json!({"op": "send", "quote": gasless_quote}));
    assert_eq!(sent["broadcastMode"], "public_broadcaster");
    assert_eq!(private(&sent["snapshot"], &usdc)["available"], "29800000");
    assert_eq!(
        chain.transaction_count(owner_b),
        0,
        "zero-ETH wallet EOA must never broadcast on-chain"
    );

    let synced_c = wallet_c.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced_c, &usdc)["available"], "20000000");

    // Verify the Test Broadcaster received the exact 0.20 USDC shielded fee note!
    let mut broadcaster_view = Engine::start();
    broadcaster_view.open(
        json!({"viewingKey": viewing_key(TEST_BROADCASTER_MNEMONIC)}),
        test_chain.network(),
        &folder.join("broadcaster-view"),
    );
    let broadcaster_snap = broadcaster_view.ok(json!({"op": "sync"}));
    assert_eq!(private(&broadcaster_snap, &usdc)["available"], "200000");

    // 5. Real zero-ETH gasless withdrawal (10 USDC -> THIRD, 0.20 USDC broadcaster fee).
    let withdraw_quote = wallet_b.ok(json!({
        "op": "quote",
        "action": {"kind": "withdraw", "token": usdc, "amount": "10000000", "to": THIRD.to_checksum(None)},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": broadcaster_url,
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    let withdrawn = wallet_b.ok(json!({"op": "send", "quote": withdraw_quote}));
    assert_eq!(
        private(&withdrawn["snapshot"], &usdc)["available"],
        "19600000"
    );
    assert_eq!(
        chain.token_balance(test_chain.usdc(), THIRD),
        U256::from(9_975_000u64)
    );
    assert_eq!(chain.transaction_count(owner_b), 0);
    let broadcaster_snap = broadcaster_view.ok(json!({"op": "sync"}));
    assert_eq!(private(&broadcaster_snap, &usdc)["available"], "400000");
    broadcaster_view.finish();

    // 6. Hung broadcaster failure persists encrypted RecoveryRow; alternate-broadcaster retry
    // enforces shared-nullifier mutual exclusion (zero double payment).
    let failing_quote = wallet_b.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_c},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": format!("{UNREACHABLE}/submit"),
                "railgunAddress": broadcaster_addr,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000"
            }
        }
    }));
    let (code, _) = wallet_b.refused(json!({"op": "send", "quote": failing_quote}));
    assert_eq!(code, "network");
    wallet_b.finish();

    // Reopen Wallet B and confirm encrypted RecoveryRow survived restart.
    let mut wallet_b_retry = Engine::start();
    let reopened_b = wallet_b_retry.open(
        json!({"phrase": phrase_b}),
        test_chain.network(),
        &folder.join("b"),
    );
    let recovery_keys = reopened_b["pendingRecoveryKeys"]
        .as_array()
        .expect("pendingRecoveryKeys should be present after ambiguous broadcaster error");
    assert_eq!(recovery_keys.len(), 1);
    let recovery_key = recovery_keys[0].as_str().unwrap().to_owned();

    // Retry through the healthy broadcaster with retryRecoveryKey -> shared nullifier succeeds once!
    let retry_quote = wallet_b_retry.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "5000000", "to": addr_c},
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
    let retried = wallet_b_retry.ok(json!({"op": "send", "quote": retry_quote}));
    assert_eq!(
        private(&retried["snapshot"], &usdc)["available"],
        "14400000"
    );
    let synced_c = wallet_c.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced_c, &usdc)["available"], "25000000");
    assert_eq!(chain.transaction_count(owner_b), 0);

    // 7. Automatic multi-broadcaster failover in a single `send()`:
    // Dead primary (`127.0.0.1:1/submit` with a DIFFERENT valid 0zk address) automatically checks
    // on-chain `nullifiers(tree, nf)`, re-proves to the healthy fallback broadcaster with
    // shared-nullifier mutual exclusion, and confirms in one call while main EOA stays nonce == 0!
    let alt_primary_0zk = addr_c.clone();
    assert_ne!(alt_primary_0zk, broadcaster_addr);
    let failover_quote = wallet_b_retry.ok(json!({
        "op": "quote",
        "action": {"kind": "send", "token": usdc, "amount": "4000000", "to": addr_c},
        "broadcast": {
            "mode": "public_broadcaster",
            "broadcaster": {
                "url": format!("{UNREACHABLE}/submit"),
                "railgunAddress": alt_primary_0zk,
                "feeToken": usdc,
                "feeAmount": "200000",
                "maxFeeCap": "250000",
                "fallbackBroadcasters": [
                    {
                        "url": broadcaster_url,
                        "railgunAddress": broadcaster_addr
                    }
                ]
            }
        }
    }));
    let failover_sent = wallet_b_retry.ok(json!({"op": "send", "quote": failover_quote}));
    assert_eq!(failover_sent["broadcasterFailoverAttempts"], 1);
    assert_eq!(failover_sent["broadcasterUsedUrl"], broadcaster_url);
    assert_eq!(
        private(&failover_sent["snapshot"], &usdc)["available"],
        "10200000"
    );
    let synced_c = wallet_c.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced_c, &usdc)["available"], "29000000");
    assert_eq!(
        chain.transaction_count(owner_b),
        0,
        "automatic multi-broadcaster failover must keep zero-ETH main EOA at nonce 0"
    );

    wallet_b_retry.finish();
    wallet_c.finish();
    drop(chain);
    test_chain.stop();
}

/// Phase 1 end-to-end: multi-RPC quorum agreement succeeds, mismatching RPC fails closed,
/// and tampered cached proving artifacts are rejected by SHA-256 verification.
#[test]
fn multi_rpc_quorum_and_tampered_artifact_rejection() {
    use std::io::{Read, Write as _};
    use std::net::TcpListener;

    fn spawn_rpc_proxy(target_port: u16, spoof_block_number: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for incoming in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut client = incoming;
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = client.read(&mut chunk) else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]);
                    let content_len: usize = head
                        .lines()
                        .skip(1)
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + content_len {
                        let Ok(n) = client.read(&mut chunk) else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = &buf[header_end..buf.len().min(header_end + content_len)];
                    if spoof_block_number
                        && let Ok(req) = serde_json::from_slice::<Value>(body)
                        && req["method"] == "eth_blockNumber"
                    {
                        let resp_body = json!({
                            "jsonrpc": "2.0",
                            "id": req["id"],
                            "result": "0xdeadbeef"
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = client.write_all(resp.as_bytes());
                        return;
                    }
                    // Forward faithfully to Anvil.
                    if let Ok(mut upstream) =
                        std::net::TcpStream::connect(("127.0.0.1", target_port))
                    {
                        let forward = format!(
                            "POST / HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = upstream.write_all(forward.as_bytes());
                        let _ = upstream.write_all(body);
                        let mut reply = Vec::new();
                        let _ = upstream.read_to_end(&mut reply);
                        let _ = client.write_all(&reply);
                    }
                });
            }
        });
        port
    }

    let folder = Folder::new("phase1-quorum");
    let test_chain = TestChain::start(&folder);
    let rpc_url = test_chain.description["rpc"].as_str().unwrap();
    let anvil_port: u16 = rpc_url.rsplit(':').next().unwrap().parse().unwrap();

    let honest_1 = spawn_rpc_proxy(anvil_port, false);
    let honest_2 = spawn_rpc_proxy(anvil_port, false);
    let lying = spawn_rpc_proxy(anvil_port, true);

    // 1. Agreeing 2-RPC quorum succeeds.
    let mut engine = Engine::start();
    let phrase = engine.phrase();
    let opened = engine.open(
        json!({"phrase": phrase}),
        json!({
            "chainID": 31337,
            "rpc": format!("http://127.0.0.1:{honest_1}"),
            "rpcs": [format!("http://127.0.0.1:{honest_2}")],
            "testChain": test_chain.description
        }),
        &folder.join("q1"),
    );
    assert_eq!(opened["rpcQuorumCount"], 2);
    engine.ok(json!({"op": "sync"}));
    engine.finish();

    // 2. Disagreeing RPC (honest + spoofed blockNumber) fails closed!
    let mut mismatched = Engine::start();
    mismatched.open(
        json!({"phrase": phrase}),
        json!({
            "chainID": 31337,
            "rpc": format!("http://127.0.0.1:{honest_1}"),
            "rpcs": [format!("http://127.0.0.1:{lying}")],
            "testChain": test_chain.description
        }),
        &folder.join("q2"),
    );
    let (code, _) = mismatched.refused(json!({"op": "sync"}));
    assert_eq!(code, "network");
    mismatched.finish();

    // 3. Tampered cached circuit artifact fails SHA-256 verification and is reported missing.
    let art_dir = folder.join("art");
    let tampered = Path::new(&art_dir).join("artifacts/railgun/01x01");
    fs::create_dir_all(&tampered).unwrap();
    fs::write(tampered.join("vkey.json.br"), b"tampered-bytes").unwrap();
    fs::write(tampered.join("proving_key.bin.br"), b"tampered-bytes").unwrap();
    fs::write(tampered.join("wasm.br"), b"tampered-bytes").unwrap();

    let mut strict = Engine::start();
    let opened_art = strict.ok(json!({
        "op": "open",
        "secret": {"phrase": phrase},
        "network": test_chain.network(),
        "stateDirectory": art_dir,
        "requirePrewarmedArtifacts": true
    }));
    assert_eq!(opened_art["artifacts"]["ready"], false);
    assert!(
        opened_art["artifacts"]["missingCircuits"]
            .as_array()
            .unwrap()
            .contains(&json!("railgun/01x01"))
    );
    strict.finish();

    test_chain.stop();
}

/// Phase 2 + Phase 3 end-to-end on local Anvil testchain:
/// - `supported_chains` (all 8 chains)
/// - `pool_stats`, `notes_and_utxos`, `activity_history` (encrypted at rest, both casings)
/// - Verified Private Swap (`private_swap_quote` + `private_swap_execute`, tampered SHA-256
///   refusal, replay refusal, zero-ETH sender EOA nonce == 0)
/// - 1-Click "Fund Private AI From Shielded Pool" (`fund_private_ai_quote/execute` &
///   `private_ai_fund_quote/execute`, monotonic fresh ephemeral HD addresses surviving restart,
///   disjoint from main EOA, real on-chain unshield receipts, zero replay/reuse).
#[test]
fn phase2_views_and_phase3_swap_ai_fund_e2e() {
    let folder = Folder::new("phase3-e2e");
    let test_chain = TestChain::start(&folder);
    let chain = Chain::new(&test_chain);
    let usdc = test_chain.usdc().to_checksum(None);
    let swap_router: Address = test_chain.description["swapRouter"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let ai_escrow_str = test_chain.description["aiEscrow"]
        .as_str()
        .unwrap()
        .to_owned();
    let ai_escrow: Address = ai_escrow_str.parse().unwrap();

    // 1. supported_chains works even before opening a wallet.
    let mut wallet_a = Engine::start();
    let chains_resp = wallet_a.ok(json!({"op": "supported_chains"}));
    let chain_ids: Vec<u64> = chains_resp["chains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["chainId"].as_u64().unwrap())
        .collect();
    assert_eq!(
        chain_ids,
        vec![1, 42161, 137, 8453, 4217, 5042, 11155111, 31337]
    );

    // 2. Fund Wallet A, deposit 100 USDC, send 60 USDC privately to zero-ETH Wallet B.
    let phrase_a = wallet_a.phrase();
    wallet_a.open(
        json!({"phrase": phrase_a}),
        test_chain.network(),
        &folder.join("a"),
    );
    wallet_a.ok(json!({"op": "faucet"}));
    quote_and_send(
        &mut wallet_a,
        json!({"kind": "deposit", "token": usdc, "amount": "100000000"}),
    );

    let mut wallet_b = Engine::start();
    let phrase_b = wallet_b.phrase();
    let opened_b = wallet_b.open(
        json!({"phrase": phrase_b}),
        test_chain.network(),
        &folder.join("b"),
    );
    let owner_b: Address = opened_b["publicAddress"].as_str().unwrap().parse().unwrap();
    let addr_b = opened_b["privateAddress"].as_str().unwrap().to_owned();

    quote_and_send(
        &mut wallet_a,
        json!({"kind": "send", "token": usdc, "amount": "60000000", "to": addr_b}),
    );

    // Phase 2 activity_history on Wallet A (encrypted at rest, records shield + privateTransfer).
    let act_a = wallet_a.ok(json!({"op": "activity_history"}));
    assert_eq!(act_a["isEncryptedAtRest"], true);
    assert_eq!(act_a["entries"].as_array().unwrap().len(), 2);
    wallet_a.finish();

    // Sync zero-ETH Wallet B and check Phase 2 pool_stats + notes_and_utxos (both casings).
    let snap_b = wallet_b.ok(json!({"op": "sync"}));
    assert_eq!(private(&snap_b, &usdc)["available"], "60000000");
    assert_eq!(chain.transaction_count(owner_b), 0);

    let pool_stats = wallet_b.ok(json!({"op": "pool_stats"}));
    assert_eq!(pool_stats["isDistinctDepositorEstimate"], false);
    let buckets = pool_stats["buckets"].as_array().unwrap();
    assert!(buckets.len() >= 7);
    // Live on-chain `eth_getLogs` RAILGUN Shield scanner MUST observe Wallet A's 100 USDC deposit
    // even though Wallet B has zero local activity!
    let usdc_100 = buckets
        .iter()
        .find(|b| b["tokenSymbol"] == "USDC" && b["bucketAmountDecimal"] == "100")
        .expect("100 USDC bucket present");
    assert!(
        usdc_100["depositCount"].as_i64().unwrap() >= 1,
        "live on-chain RAILGUN Shield scanner must see Wallet A's 100 USDC deposit: {usdc_100}"
    );
    let pool_stats_camel = wallet_b.ok(json!({"op": "poolStats"}));
    assert_eq!(pool_stats_camel["chainId"], 31337);

    let notes_b = wallet_b.ok(json!({"op": "notes_and_utxos"}));
    let notes_arr = notes_b["notes"].as_array().unwrap();
    assert_eq!(notes_arr.len(), 1);
    assert!(
        notes_arr[0]["id"].as_str().unwrap().starts_with("utxo-t"),
        "notes_and_utxos must surface real Kohaku per-UTXO notes: {}",
        notes_arr[0]
    );
    assert_eq!(notes_arr[0]["amountDecimal"], "60");
    assert_eq!(notes_arr[0]["lockReason"]["kind"], "spendable");

    // 3. Phase 3 Verified Private Swap (20 USDC -> ETH via CoW mock over isolated circuit)
    // with REAL on-chain Anvil ETH settlement to an independent recipient!
    let swap_recipient_str = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
    let swap_recipient: Address = swap_recipient_str.parse().unwrap();
    let recipient_eth_before = chain.eth_balance(swap_recipient);
    let swap_quote = wallet_b.ok(json!({
        "op": "private_swap_quote",
        "sourceChainId": 31337,
        "destinationChainId": 31337,
        "sellTokenSymbol": "USDC",
        "sellTokenAddress": usdc,
        "buyTokenSymbol": "ETH",
        "sellAmountDecimal": "20",
        "maxSlippageBps": 50,
        "preferredRail": "cow",
        "recipientAddress": swap_recipient_str
    }));
    let swap_qid = swap_quote["quoteId"].as_str().unwrap().to_owned();
    let swap_sha = swap_quote["exactQuoteSha256"].as_str().unwrap().to_owned();
    assert_eq!(swap_sha.len(), 64);
    assert!(swap_quote["isolatedTorCircuitId"].as_str().is_some());

    // Tampered SHA-256 must be refused with zero broadcast.
    let (code, _) = wallet_b.refused(json!({
        "op": "private_swap_execute",
        "quoteId": swap_qid,
        "exactQuoteSha256": "0000000000000000000000000000000000000000000000000000000000000000"
    }));
    assert_eq!(code, "rejected");

    // Exact bound swap executes gaslessly (EOA nonce == 0), delivers USDC to swapRouter,
    // AND settles REAL ETH on Anvil to swap_recipient (>= minBuyAmount)!
    let swap_exec = wallet_b.ok(json!({
        "op": "private_swap_execute",
        "quoteId": swap_qid,
        "exactQuoteSha256": swap_sha
    }));
    assert_eq!(swap_exec["status"], "confirmed");
    assert_eq!(
        chain.token_balance(test_chain.usdc(), swap_router),
        U256::from(19_950_000u64)
    );
    let recipient_eth_after = chain.eth_balance(swap_recipient);
    let min_buy_e8 = cloak_wallet::phase3_swap_ai::parse_decimal_to_units(
        swap_quote["minBuyAmountDecimal"].as_str().unwrap(),
        8,
    )
    .unwrap();
    let min_buy_wei = U256::from(min_buy_e8) * U256::from(10_000_000_000u64);
    assert!(
        recipient_eth_after.saturating_sub(recipient_eth_before) >= min_buy_wei,
        "real Anvil swap settlement must deliver >= minBuyAmount ETH on-chain"
    );
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Replaying the consumed swap quote must fail closed.
    let (code, _) = wallet_b.refused(json!({
        "op": "private_swap_execute",
        "quoteId": swap_qid,
        "exactQuoteSha256": swap_sha
    }));
    assert_eq!(code, "rejected");

    // 4. Phase 3 1-Click "Fund Private AI From Shielded Pool" (#1: Venice Base USDC).
    let ai_q1 = wallet_b.ok(json!({
        "op": "fund_private_ai_quote",
        "target": "venice_base_usdc",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true
    }));
    assert_eq!(ai_q1["target"], "veniceBaseUsdc");
    assert_eq!(ai_q1["addressIndex"], 0);
    let eph0_str = ai_q1["freshEphemeralAddress"].as_str().unwrap().to_owned();
    let eph0: Address = eph0_str.parse().unwrap();
    assert_ne!(eph0, owner_b, "ephemeral address must never equal main EOA");

    let ai_exec1 = wallet_b.ok(json!({
        "op": "fund_private_ai_execute",
        "quoteId": ai_q1["quoteId"],
        "exactQuoteSha256": ai_q1["exactQuoteSha256"],
        "freshEphemeralAddress": eph0_str,
        "isolatedTorCircuitId": ai_q1["isolatedTorCircuitId"]
    }));
    assert_eq!(ai_exec1["status"], "confirmed");
    assert_eq!(
        chain.token_balance(test_chain.usdc(), eph0),
        U256::from(9_975_000u64)
    );
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Replaying AI funding quote #1 must fail closed.
    let (code, _) = wallet_b.refused(json!({
        "op": "private_ai_fund_execute",
        "quoteId": ai_q1["quoteId"],
        "exactQuoteSha256": ai_q1["exactQuoteSha256"],
        "freshEphemeralAddress": eph0_str,
        "isolatedTorCircuitId": ai_q1["isolatedTorCircuitId"]
    }));
    assert_eq!(code, "rejected");
    wallet_b.finish();

    // 5. Restart Wallet B: verify monotonic ephemeral index persisted in encrypted .state2,
    // and execute 2-hop AI funding #2 (Boundless Tempo USDC.e) to fresh index #1 -> MOCK_AI_ESCROW!
    let mut wallet_b2 = Engine::start();
    wallet_b2.open(
        json!({"phrase": phrase_b}),
        test_chain.network(),
        &folder.join("b"),
    );
    let ai_q2 = wallet_b2.ok(json!({
        "op": "private_ai_fund_quote",
        "target": "boundless_tempo_usdce",
        "sourceChainId": 31337,
        "sourceTokenSymbol": "USDC",
        "sourceTokenAddress": usdc,
        "sourceAmountDecimal": "10",
        "maxSlippageBps": 50,
        "requireIsolatedTorCircuit": true,
        "destinationDepositAddress": ai_escrow_str
    }));
    assert_eq!(ai_q2["target"], "boundlessTempoUsdce");
    assert_eq!(
        ai_q2["addressIndex"], 1,
        "monotonic ephemeral index must survive restart"
    );
    assert_eq!(ai_q2["destinationDepositAddress"], ai_escrow_str);
    let eph1_str = ai_q2["freshEphemeralAddress"].as_str().unwrap().to_owned();
    let eph1: Address = eph1_str.parse().unwrap();
    assert_ne!(eph1, eph0, "ephemeral addresses must never be reused");
    assert_ne!(eph1, owner_b, "ephemeral address must never equal main EOA");

    let ai_exec2 = wallet_b2.ok(json!({
        "op": "private_ai_fund_execute",
        "quoteId": ai_q2["quoteId"],
        "exactQuoteSha256": ai_q2["exactQuoteSha256"],
        "freshEphemeralAddress": eph1_str,
        "isolatedTorCircuitId": ai_q2["isolatedTorCircuitId"]
    }));
    assert_eq!(ai_exec2["status"], "confirmed");
    assert_eq!(ai_exec2["activationStatus"], "activated");
    assert!(
        ai_exec2["activationTxHash"]
            .as_str()
            .is_some_and(|h| h.starts_with("0x")),
        "2-hop activation must return confirmed Hop 2 txHash: {ai_exec2}"
    );
    // Hop 2 drained eph1 -> MOCK_AI_ESCROW with exact 9.975 USDC while main EOA stays nonce == 0!
    assert_eq!(chain.token_balance(test_chain.usdc(), eph1), U256::ZERO);
    assert_eq!(
        chain.token_balance(test_chain.usdc(), ai_escrow),
        U256::from(9_975_000u64)
    );
    assert_eq!(chain.transaction_count(owner_b), 0);

    // Check encrypted activity_history persisted across restart and includes swap + both AI funds!
    let act_b = wallet_b2.ok(json!({"op": "activity_history"}));
    assert_eq!(act_b["isEncryptedAtRest"], true);
    assert_eq!(act_b["entries"].as_array().unwrap().len(), 3);

    // 6. Stranded-funds-proof Ephemeral AI Vault inspection & re-shield sweep back into 0zk pool!
    let vaults_before = wallet_b2.ok(json!({"op": "ephemeral_vaults"}));
    let v_list = vaults_before["vaults"].as_array().unwrap();
    assert_eq!(v_list.len(), 2);
    assert_eq!(v_list[0]["addressIndex"], 0);
    assert_eq!(v_list[0]["liveUsdcDecimal"], "9.975");
    assert_eq!(v_list[0]["status"], "funded");
    assert_eq!(v_list[0]["activationStatus"], "funded_ephemeral_only");
    assert_eq!(v_list[1]["addressIndex"], 1);
    assert_eq!(v_list[1]["liveUsdcDecimal"], "0");
    assert_eq!(v_list[1]["status"], "activated");
    assert_eq!(v_list[1]["activationStatus"], "activated");
    assert_eq!(v_list[1]["destinationDepositAddress"], ai_escrow_str);
    assert!(v_list[1]["activationTxHash"].as_str().is_some());

    let snap_before_sweep = wallet_b2.ok(json!({"op": "sync"}));
    let priv_before_sweep = amount(&private(&snap_before_sweep, &usdc)["available"]);

    let swept = wallet_b2.ok(json!({"op": "sweep_ephemeral", "addressIndex": 0}));
    assert_eq!(swept["status"], "swept");
    assert_eq!(swept["sweptTokenSymbol"], "USDC");
    assert_eq!(swept["sweptAmountDecimal"], "9.975");
    assert_eq!(swept["destinationPrivateAddress"], addr_b);
    assert_eq!(chain.token_balance(test_chain.usdc(), eph0), U256::ZERO);
    // Main public EOA STILL has nonce == 0 and 0 USDC (zero linkage to main EOA!).
    assert_eq!(chain.transaction_count(owner_b), 0);
    assert_eq!(chain.token_balance(test_chain.usdc(), owner_b), U256::ZERO);

    let snap_after_sweep = wallet_b2.ok(json!({"op": "sync"}));
    let priv_after_sweep = amount(&private(&snap_after_sweep, &usdc)["available"]);
    assert!(
        priv_after_sweep > priv_before_sweep + U256::from(9_900_000u64),
        "swept ephemeral USDC must return directly into shielded 0zk pool"
    );

    let vaults_after = wallet_b2.ok(json!({"op": "ephemeralVaults"}));
    assert_eq!(vaults_after["vaults"][0]["status"], "swept");
    assert_eq!(vaults_after["vaults"][0]["liveUsdcDecimal"], "0");
    assert!(vaults_after["vaults"][0]["sweepTxHash"].as_str().is_some());
    assert_eq!(vaults_after["vaults"][1]["status"], "activated");

    // 7. Real per-UTXO notes_and_utxos MUST now surface both spendable and real spent UTXOs!
    let notes_after = wallet_b2.ok(json!({"op": "notesAndUtxos"}));
    let notes_after_arr = notes_after["notes"].as_array().unwrap();
    assert!(
        notes_after_arr
            .iter()
            .any(|n| n["lockReason"]["kind"] == "spent"
                && n["id"].as_str().unwrap().starts_with("spent-t")),
        "notes_and_utxos must surface real Kohaku spent UTXO notes"
    );

    // 8. Live cryptographic self-audit (`privacy_audit`) proves disk, artifact, oracle & ephemeral hygiene!
    let audit = wallet_b2.ok(json!({"op": "privacy_audit"}));
    assert_eq!(audit["stateFileEncryptedV2"], true);
    assert_eq!(audit["statePermissionsOctal"], "0600");
    assert_eq!(audit["opaqueStateFilename"], true);
    assert!(
        audit["tamperedArtifactPaths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(audit["rpcQuorumAgreed"], true);
    assert_eq!(audit["chainlinkLive"], true);
    assert_eq!(audit["ethUsdPrice"], "2500");
    assert_eq!(audit["usdcUsdPrice"], "1");
    assert_eq!(audit["tlsResumptionDisabled"], true);
    assert_eq!(audit["ephemeralVaultCount"], 2);
    assert_eq!(audit["ephemeralReuseCount"], 0);
    assert_eq!(audit["mainEoaCollisionCount"], 0);
    assert_eq!(audit["consumedQuoteCount"], 3);

    wallet_b2.finish();

    drop(chain);
    test_chain.stop();
}

/// Phase 4B end-to-end: USB-only Ledger & Trezor hardware-derived custody with local
/// mock-HID enumeration, fail-closed unsafe firmware/app/Bluetooth/disclosure/ecrecover
/// refusal, real deterministic 0zk wallet derivation, live Anvil deposit, and cross-model
/// deterministic recovery on a fresh state directory.
#[test]
fn hardware_derived_custody_usb_mock_hid_e2e() {
    let folder = Folder::new("phase4b-hw");
    let test_chain = TestChain::start(&folder);
    let usdc = test_chain.usdc().to_checksum(None);

    let mock_devices = json!([
        {
            "deviceId": "usb-ledger-safe-01",
            "vendor": "ledger",
            "model": "nano_x",
            "transport": "usb_hid",
            "firmwareVersion": "2.2.4",
            "appVersion": "1.12.0"
        },
        {
            "deviceId": "usb-ledger-unsafe-app",
            "vendor": "ledger",
            "model": "nano_x",
            "transport": "usb_hid",
            "firmwareVersion": "2.2.4",
            "appVersion": "1.10.4"
        },
        {
            "deviceId": "ble-ledger-blocked",
            "vendor": "ledger",
            "model": "nano_x",
            "transport": "bluetooth",
            "firmwareVersion": "2.2.4",
            "appVersion": "1.12.0"
        }
    ])
    .to_string();

    let mut engine = Engine::start_with_env(&[("CLOAK_WALLET_MOCK_HID_DEVICES", &mock_devices)]);

    // 1. Enumerate mock USB devices and verify policy metadata (both snake_case & camelCase).
    let hw = engine.ok(json!({"op": "hardware_devices", "accountIndex": 0}));
    assert_eq!(hw["usbOnly"], true);
    assert_eq!(hw["bluetoothBlocked"], true);
    assert_eq!(hw["custodyModel"], "hardware_derived_software");
    assert_eq!(hw["minimumVersions"]["ledgerEthereumApp"], "1.11.0");
    let devices = hw["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 3);
    assert_eq!(devices[0]["versionAllowed"], true);
    assert_eq!(devices[1]["versionAllowed"], false);
    assert!(
        devices[1]["blockReason"]
            .as_str()
            .unwrap()
            .contains("1.11.0")
    );
    assert_eq!(devices[2]["versionAllowed"], false);
    assert!(
        devices[2]["blockReason"]
            .as_str()
            .unwrap()
            .contains("Bluetooth")
    );
    let challenge = hw["challengeMessage"].as_str().unwrap().to_owned();
    assert_eq!(challenge, cloak_wallet::hardware::challenge_message(0));

    // Sign the canonical EIP-191 challenge with a simulated hardware secp256k1 key.
    let hw_signer = PrivateKeySigner::random();
    let hw_addr = hw_signer.address().to_checksum(None);
    let digest = cloak_wallet::hardware::eip191_hash(&challenge);
    let mut sig_bytes = hw_signer.sign_hash_sync(&digest).unwrap().as_bytes();
    if sig_bytes[64] < 27 {
        sig_bytes[64] += 27;
    }
    let sig_hex = format!("0x{}", hex::encode(sig_bytes));

    // 2. Fail-closed refusals on unsafe transport, unsafe app/fw, EOL model, missing disclosure, bad sig.
    let refusals = [
        json!({"op": "hardware_derive_wallet", "vendor": "ledger", "model": "nano_x", "transport": "bluetooth", "firmwareVersion": "2.2.4", "appVersion": "1.12.0", "accountIndex": 0, "deviceAddress": hw_addr, "signatureHex": sig_hex, "disclosureAcknowledged": true}),
        json!({"op": "hardware_derive_wallet", "vendor": "ledger", "model": "nano_x", "transport": "usb_hid", "firmwareVersion": "2.2.4", "appVersion": "1.10.4", "accountIndex": 0, "deviceAddress": hw_addr, "signatureHex": sig_hex, "disclosureAcknowledged": true}),
        json!({"op": "hardware_derive_wallet", "vendor": "ledger", "model": "nano_s", "transport": "usb_hid", "firmwareVersion": "2.1.0", "appVersion": "1.12.0", "accountIndex": 0, "deviceAddress": hw_addr, "signatureHex": sig_hex, "disclosureAcknowledged": true}),
        json!({"op": "hardware_derive_wallet", "vendor": "trezor", "model": "trezor_safe_3", "transport": "usb_hid", "firmwareVersion": "2.6.9", "accountIndex": 0, "deviceAddress": hw_addr, "signatureHex": sig_hex, "disclosureAcknowledged": true}),
        json!({"op": "hardware_derive_wallet", "vendor": "ledger", "model": "nano_x", "transport": "usb_hid", "firmwareVersion": "2.2.4", "appVersion": "1.12.0", "accountIndex": 0, "deviceAddress": hw_addr, "signatureHex": sig_hex, "disclosureAcknowledged": false}),
        json!({"op": "hardware_derive_wallet", "vendor": "ledger", "model": "nano_x", "transport": "usb_hid", "firmwareVersion": "2.2.4", "appVersion": "1.12.0", "accountIndex": 0, "deviceAddress": THIRD.to_checksum(None), "signatureHex": sig_hex, "disclosureAcknowledged": true}),
    ];
    for req in refusals {
        let (code, _) = engine.refused(req);
        assert_eq!(code, "rejected");
    }

    // 3. Valid USB Ledger Nano X derives deterministic RAILGUN 0zk wallet & shields 50 USDC live on Anvil!
    let derived = engine.ok(json!({
        "op": "hardwareDeriveWallet",
        "vendor": "ledger",
        "model": "nano_x",
        "transport": "usb_hid",
        "firmwareVersion": "2.2.4",
        "appVersion": "1.12.0",
        "accountIndex": 0,
        "deviceAddress": hw_addr,
        "signatureHex": sig_hex,
        "disclosureAcknowledged": true
    }));
    let derived_phrase = derived["phrase"].as_str().unwrap().to_owned();
    let derived_id = derived["walletID"].as_str().unwrap().to_owned();
    let derived_0zk = derived["privateAddress"].as_str().unwrap().to_owned();
    assert_eq!(derived["custodyModel"], "hardware_derived_software");
    assert!(derived_0zk.starts_with("0zk"));

    let opened = engine.open(
        json!({"phrase": derived_phrase}),
        test_chain.network(),
        &folder.join("hw-a"),
    );
    assert_eq!(opened["walletID"], derived_id);
    assert_eq!(opened["privateAddress"], derived_0zk);
    engine.ok(json!({"op": "faucet"}));
    let (_, sent, _) = quote_and_send(
        &mut engine,
        json!({"kind": "deposit", "token": usdc, "amount": "50000000"}),
    );
    assert_eq!(private(&sent["snapshot"], &usdc)["available"], "49875000");
    engine.finish();

    // 4. Cross-model deterministic recovery: same hardware seed on a Ledger Stax into a brand-new folder
    // recovers the EXACT same 0zk wallet and live 49.875 USDC balance from chain!
    let mut recovered_engine = Engine::start();
    let rederived = recovered_engine.ok(json!({
        "op": "hardware_derive_seed",
        "vendor": "ledger",
        "model": "stax",
        "transport": "usb_hid",
        "firmware_version": "1.4.0",
        "app_version": "1.12.0",
        "account_index": 0,
        "device_address": hw_addr,
        "signature_hex": sig_hex,
        "disclosure_acknowledged": true
    }));
    assert_eq!(rederived["walletID"], derived_id);
    assert_eq!(rederived["privateAddress"], derived_0zk);
    recovered_engine.open(
        json!({"phrase": rederived["phrase"]}),
        test_chain.network(),
        &folder.join("hw-recovered"),
    );
    let synced = recovered_engine.ok(json!({"op": "sync"}));
    assert_eq!(private(&synced, &usdc)["available"], "49875000");
    recovered_engine.finish();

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
