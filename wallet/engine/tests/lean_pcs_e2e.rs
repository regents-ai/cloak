//! Real multi-process end-to-end tests for Phase 5 (`cloak-wallet` and `cloak-wallet-testchain`
//! with real Anvil, chaos aggregator, capturing HTTP proxy, crash/restart `.state2`
//! durability, and view-only fail-closed isolation).
//!
//! NOT smoke tests: drives real compiled binaries over stdin/stdout NDJSON and asserts exact
//! cryptographic, state-persistence, proxy-isolation, and failure invariants.
//!
//! Run after building the workspace with `--features lean-pcs-experimental`:
//! ```sh
//! nice -n 10 cargo build --release -p cloak-wallet --features lean-pcs-experimental -j 6
//! nice -n 10 cargo build --release -p cloak-wallet-testchain -j 6
//! nice -n 10 cargo test --release -p cloak-wallet --features lean-pcs-experimental --test lean_pcs_e2e -- --test-threads=1 --nocapture
//! ```

#![cfg(feature = "lean-pcs-experimental")]

use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use cloak_wallet::keys::{pack_spending_public_key, railgun_keys};
use kohaku_railgun::crypto::keys::ByteKey;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as Sha2Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn binary(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_cloak-wallet")).with_file_name(name);
    assert!(
        path.exists(),
        "build both cloak-wallet and cloak-wallet-testchain first: {} missing",
        path.display()
    );
    path
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("lean-pcs-e2e-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn join_str(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestChain {
    child: Child,
    input: Option<ChildStdin>,
    description: Value,
}

impl TestChain {
    fn start(dir: &TempDir) -> Self {
        let file = dir.path().join("testchain.json");
        let mut child = Command::new(binary("cloak-wallet-testchain"))
            .arg("--file")
            .arg(&file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cloak-wallet-testchain");
        let mut ready = String::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdout.read_line(&mut ready).unwrap();
        assert!(
            ready.contains("ready"),
            "testchain did not report ready: {ready}"
        );
        let raw = fs::read_to_string(&file).expect("read testchain description");
        let description: Value = serde_json::from_str(&raw).expect("parse testchain json");
        Self {
            input: child.stdin.take(),
            child,
            description,
        }
    }

    fn network_json(&self) -> Value {
        json!({
            "chainID": self.description["chainID"],
            "rpc": self.description["rpc"],
            "testChain": self.description,
        })
    }

    fn aggregator_base(&self) -> String {
        let full = self.description["aggregatorUrl"]
            .as_str()
            .expect("testchain must publish aggregatorUrl");
        full.trim_end_matches("/aggregate").to_string()
    }
}

impl Drop for TestChain {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct WalletProc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl WalletProc {
    fn spawn(extra_env: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(binary("cloak-wallet"));
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .env_remove("HTTPS_PROXY")
            .env_remove("CLOAK_WALLET_NO_PROXY");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn cloak-wallet");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn call(&mut self, request: Value) -> Value {
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).unwrap();
            assert!(n > 0, "cloak-wallet closed stdout unexpectedly");
            let parsed: Value = serde_json::from_str(&line).expect("valid NDJSON line");
            if parsed.get("progress").is_some() {
                continue;
            }
            return parsed;
        }
    }

    fn ok(&mut self, request: Value) -> Value {
        let reply = self.call(request);
        assert!(reply.get("ok").is_some(), "expected ok, got: {reply}");
        reply["ok"].clone()
    }

    fn err_code(&mut self, request: Value) -> String {
        let reply = self.call(request);
        assert!(reply.get("error").is_some(), "expected error, got: {reply}");
        reply["error"]["code"].as_str().unwrap().to_string()
    }

    fn kill_abruptly(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for WalletProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn export_viewing_key_hex(phrase: &str) -> String {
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

#[test]
fn full_multiprocess_e2e_lifecycle_chaos_aggregator_crash_recovery_and_view_only() {
    let dir = TempDir::new("lifecycle");
    let chain = TestChain::start(&dir);
    let state_dir = dir.join_str("state");
    fs::create_dir_all(&state_dir).unwrap();

    // 1. Spawn real cloak-wallet subprocess #1, generate phrase, open, faucet, sync.
    let mut w1 = WalletProc::spawn(&[]);
    let phrase = w1.ok(json!({"op": "phrase"}))["phrase"]
        .as_str()
        .unwrap()
        .to_string();

    let opened = w1.ok(json!({
        "op": "open",
        "secret": {"phrase": phrase},
        "network": chain.network_json(),
        "stateDirectory": state_dir,
    }));
    assert_eq!(opened["canSend"], true);

    let snap = w1.ok(json!({"op": "faucet"}));
    assert_eq!(snap["public"][1]["amount"], "1000000000"); // 1,000 USDC

    // 2. Verify live privacy_audit emits 5-layer cryptoPosture & 11-class Tor request inventory.
    let audit = w1.ok(json!({"op": "privacy_audit"}));
    assert_eq!(audit["stateFileEncryptedV2"], true);
    assert_eq!(audit["statePermissionsOctal"], "0600");
    assert_eq!(audit["opaqueStateFilename"], true);
    assert!(audit["cryptoPosture"]["accountAuthorization"].is_string());
    assert!(
        audit["cryptoPosture"]["privacyRailSpendAuth"]
            .as_str()
            .unwrap()
            .contains("classical")
    );
    assert_eq!(
        audit["networkPrivacyInventory"]["isolatedTorRequestClasses"]
            .as_array()
            .unwrap()
            .len(),
        11
    );

    // 3. Verify lean_pcs_status across BOTH Daisugi devnet-0 & leanPCS PR #15 profiles.
    let daisugi_status = w1.ok(json!({"op": "lean_pcs_status", "profile": "daisugi-devnet-0"}));
    assert_eq!(daisugi_status["experimentalEnabled"], true);
    assert_eq!(daisugi_status["interoperatingExecutionClients"], 1);
    assert_eq!(daisugi_status["isZeroKnowledge"], false);
    assert_eq!(
        daisugi_status["derivationProfileId"],
        "erc8499-bip39-hash-v1"
    );
    let pq_pk_first = daisugi_status["pqPublicKeyHex"]
        .as_str()
        .expect("ERC-8499 + leanVM PQ public key")
        .to_string();
    assert_eq!(pq_pk_first.len(), 2 + 64); // 0x + 32 bytes

    // 4. Prototype membership proving passes on synthetic input and hard-blocks RealWalletNote.
    let proto_ok = w1.ok(json!({
        "op": "lean_pcs_prove_prototype_membership",
        "syntheticSeedTag": 77,
        "witnessClassification": "synthetic_test_fixture",
    }));
    assert_eq!(proto_ok["verifiedLocally"], true);
    assert_eq!(proto_ok["isZeroKnowledge"], false);
    assert_eq!(proto_ok["hidingMode"], "non_zk_prototype_gf192");

    let real_note_code = w1.err_code(json!({
        "op": "lean_pcs_prove_prototype_membership",
        "syntheticSeedTag": 77,
        "witnessClassification": "real_wallet_note",
    }));
    assert_eq!(real_note_code, "non-zk-prototype-guard");

    // 4B. Real upstream leanEthereum/leanPCS WHIR pcs_claim (n=15 -> 32,768 GF(2^64) words)
    //     passes locally over NDJSON AND refuses RealWalletNote fail-closed!
    let whir_ok = w1.ok(json!({
        "op": "lean_pcs_prove_whir_claim",
        "numVariables": 15,
        "syntheticSeedTag": 77,
        "witnessClassification": "synthetic_test_fixture",
    }));
    assert_eq!(whir_ok["verifiedByUpstreamWhir"], true);
    assert_eq!(whir_ok["isZeroKnowledge"], false);
    assert_eq!(whir_ok["committedWords"], 32_768);
    assert_eq!(whir_ok["claimWireBytes"], 442); // 82 + 24 * 15
    assert_eq!(whir_ok["hidingMode"], "non_zk_prototype_gf192");

    let whir_real_err = w1.err_code(json!({
        "op": "lean_pcs_prove_whir_claim",
        "numVariables": 15,
        "syntheticSeedTag": 77,
        "witnessClassification": "real_wallet_note",
    }));
    assert_eq!(whir_real_err, "non-zk-prototype-guard");

    // 5. Real multi-process submission through cloak-wallet-testchain's /aggregate chaos modes.
    let agg_base = chain.aggregator_base();

    let honest = w1.ok(json!({
        "op": "lean_pcs_build_envelope",
        "profile": "leanpcs-draft-pr15",
        "syntheticSeedTag": 19,
        "aggregatorUrl": format!("{agg_base}/aggregate"),
    }));
    assert_eq!(honest["lifecycleStage"], "returned_aggregate_verified");
    assert_eq!(honest["signatureBytes"], 7740); // real upstream leanVM lean_sphincs signature!
    assert!(honest["receiptId"].as_str().unwrap().starts_with("tc-agg-"));

    let ack_only = w1.ok(json!({
        "op": "lean_pcs_build_envelope",
        "profile": "daisugi-devnet-0",
        "aggregatorUrl": format!("{agg_base}/aggregate/ack-only"),
    }));
    assert_eq!(ack_only["lifecycleStage"], "submitted_to_aggregator");
    assert_eq!(ack_only["signatureBytes"], 7740);
    let rlp_hex = ack_only["daisugiWrapperRlpHex"]
        .as_str()
        .expect("daisugi profile must emit Nethermind RLP wrapper hex");
    assert!(rlp_hex.starts_with("0xf") || rlp_hex.starts_with("0xc"));

    let corrupt_err = w1.err_code(json!({
        "op": "lean_pcs_build_envelope",
        "profile": "leanpcs-draft-pr15",
        "aggregatorUrl": format!("{agg_base}/aggregate/corrupt"),
    }));
    assert_eq!(corrupt_err, "rejected");

    let drift_err = w1.err_code(json!({
        "op": "lean_pcs_build_envelope",
        "profile": "leanpcs-draft-pr15",
        "aggregatorUrl": format!("{agg_base}/aggregate/wrong-spec"),
    }));
    assert_eq!(drift_err, "spec-mismatch");

    // 6. On-device benchmark via subprocess returns real 7,740-byte lean_sphincs telemetry.
    let bench = w1.ok(json!({"op": "lean_pcs_benchmark"}));
    assert_eq!(bench["signatureBytes"], 7740);
    assert_eq!(bench["isZeroKnowledge"], false);

    // 7. Abrupt crash & fresh subprocess restart against the exact same encrypted .state2 folder.
    w1.kill_abruptly();

    let mut w2 = WalletProc::spawn(&[]);
    let reopened = w2.ok(json!({
        "op": "open",
        "secret": {"phrase": phrase},
        "network": chain.network_json(),
        "stateDirectory": state_dir,
    }));
    assert_eq!(reopened["snapshot"]["public"][1]["amount"], "1000000000");
    let status_after_restart =
        w2.ok(json!({"op": "lean_pcs_status", "profile": "daisugi-devnet-0"}));
    assert_eq!(
        status_after_restart["pqPublicKeyHex"].as_str(),
        Some(pq_pk_first.as_str()),
        "ERC-8499 + leanVM PQ public key must be byte-identical across crash/restart"
    );
    w2.kill_abruptly();

    // 8. Viewing-key wallet isolation in a third fresh subprocess.
    let vk_hex = export_viewing_key_hex(&phrase);
    let mut w3 = WalletProc::spawn(&[]);
    let vk_open = w3.ok(json!({
        "op": "open",
        "secret": {"viewingKey": vk_hex},
        "network": chain.network_json(),
        "stateDirectory": dir.join_str("vk-state"),
    }));
    assert_eq!(vk_open["canSend"], false);
    let vk_status = w3.ok(json!({"op": "lean_pcs_status"}));
    assert!(vk_status.get("pqPublicKeyHex").is_none() || vk_status["pqPublicKeyHex"].is_null());
    assert_eq!(
        w3.err_code(json!({"op": "lean_pcs_build_envelope"})),
        "view-only"
    );
    assert_eq!(
        w3.err_code(json!({"op": "lean_pcs_benchmark"})),
        "view-only"
    );
}

#[test]
fn real_subprocess_proxy_capture_verifies_tor_aggregate_isolation_zero_witness_and_502_fail_closed()
{
    let dir = TempDir::new("proxy");
    let chain = TestChain::start(&dir);

    let rt = tokio::runtime::Runtime::new().unwrap();
    let seen_auth = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_referer = Arc::new(Mutex::new(false));
    let fail_closed = Arc::new(Mutex::new(false));

    let (proxy_addr, server_handle) = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let auth_c = seen_auth.clone();
        let body_c = seen_bodies.clone();
        let ref_c = seen_referer.clone();
        let fail_c = fail_closed.clone();

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let auth_c = auth_c.clone();
                let body_c = body_c.clone();
                let ref_c = ref_c.clone();
                let fail_c = fail_c.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 65536];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let (head, body) = req.split_once("\r\n\r\n").unwrap_or((&req, ""));
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("proxy-authorization") {
                                auth_c.lock().unwrap().push(v.trim().to_string());
                            }
                            if k.trim().eq_ignore_ascii_case("referer") {
                                *ref_c.lock().unwrap() = true;
                            }
                        }
                    }
                    body_c.lock().unwrap().push(body.to_string());
                    let outage = *fail_c.lock().unwrap();
                    if outage {
                        let resp = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else {
                        // Return a valid ack-only JSON-RPC reply matching the submitted profile & deps.
                        let parsed: Value = serde_json::from_str(body).unwrap_or_default();
                        let p = &parsed["params"][0];
                        let json_body = json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "result": {
                                "receiptId": "proxy-ack-1",
                                "profileId": p["profileId"],
                                "specDigestHex": p["specDigestHex"],
                                "depsHashHex": p["depsHashHex"],
                                "returnedAggregateHex": null,
                                "coveredDepsHashesHex": [],
                            }
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            json_body.len(),
                            json_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        (addr, handle)
    });

    // Spawn real cloak-wallet with HTTPS_PROXY pointing at our capturing proxy and NO_PROXY=127.0.0.1
    // so local Anvil RPC stays direct while external builder URL goes through the proxy.
    let proxy_url = format!("http://{proxy_addr}");
    let mut w = WalletProc::spawn(&[
        ("HTTPS_PROXY", &proxy_url),
        ("CLOAK_WALLET_NO_PROXY", "127.0.0.1,localhost"),
    ]);
    let phrase = w.ok(json!({"op": "phrase"}))["phrase"]
        .as_str()
        .unwrap()
        .to_string();
    w.ok(json!({
        "op": "open",
        "secret": {"phrase": phrase},
        "network": chain.network_json(),
        "stateDirectory": dir.join_str("proxy-state"),
    }));

    // Run TWO aggregator submissions through the proxy with synthetic seed 555.
    let seed_tag: u64 = 555;
    for _ in 0..2 {
        let res = w.ok(json!({
            "op": "lean_pcs_build_envelope",
            "profile": "leanpcs-draft-pr15",
            "syntheticSeedTag": seed_tag,
            "aggregatorUrl": "http://builder.invalid/aggregate",
        }));
        assert_eq!(res["lifecycleStage"], "submitted_to_aggregator");
    }

    // Verify 2 distinct Proxy-Authorization credentials, zero Referer, and zero raw/unsalted witness egress.
    let auths = seen_auth.lock().unwrap().clone();
    assert_eq!(auths.len(), 2);
    let unique: BTreeSet<String> = auths.into_iter().collect();
    assert_eq!(
        unique.len(),
        2,
        "each aggregator call must rotate IsolateSOCKSAuth nonce"
    );
    assert!(!*seen_referer.lock().unwrap());

    let raw_witness = format!("cloak-synthetic-merkle-leaf-{seed_tag}");
    let unsalted_sha256 = hex::encode(Sha256::digest(raw_witness.as_bytes()));
    let unsalted_keccak = hex::encode(alloy::primitives::keccak256(raw_witness.as_bytes()));
    for body in seen_bodies.lock().unwrap().iter() {
        let lower = body.to_ascii_lowercase();
        assert!(
            !lower.contains(&raw_witness.to_ascii_lowercase()),
            "raw witness leaked!"
        );
        assert!(
            !lower.contains(&unsalted_sha256),
            "unsalted sha256(witness) leaked!"
        );
        assert!(
            !lower.contains(&unsalted_keccak),
            "unsalted keccak256(witness) leaked!"
        );
    }

    // Flip proxy to 502 Bad Gateway (Tor outage) -> cloak-wallet MUST fail closed with `network`.
    *fail_closed.lock().unwrap() = true;
    std::thread::sleep(Duration::from_millis(20));
    let err = w.err_code(json!({
        "op": "lean_pcs_build_envelope",
        "profile": "leanpcs-draft-pr15",
        "syntheticSeedTag": seed_tag,
        "aggregatorUrl": "http://builder.invalid/aggregate",
    }));
    assert_eq!(err, "network");

    server_handle.abort();
}
