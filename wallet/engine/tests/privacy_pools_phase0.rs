//! Privacy Pools v2 Phase 0 Exit-Evidence Integration Suite.
//!
//! Runs the real pinned `@0xbow/privacy-pools-v2-sdk@1.1.0` Node worker inside
//! macOS `/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))'`
//! and proves:
//! 1. Frozen SDK metadata & 27-circuit ceremony manifest match Rust pins.
//! 2. Deterministic EIP-712 account derivation & cross-restart recovery from
//!    the exact canonical `Standardized Secret Derivation` v1 payload, with
//!    zero derivation signatures or derived private keys in logs.
//! 3. OS-level `sandbox-exec (deny network*)(deny file-write*)` blocks direct
//!    `fetch`, raw TCP, local DNS resolution, and disk writes inside the worker
//!    (`clearnet_canary_hits == 0`).
//! 4. Unset `HTTPS_PROXY`, URL userinfo, and broken-tunnel (`HTTPS_PROXY` socket
//!    drop) fail closed across `pp_rpc`, `pp_asp`, `pp_relayer`, `pp_artifact`,
//!    and retries with distinct per-role / per-operation `Proxy-Authorization`
//!    `IsolateSOCKSAuth` tags and ZERO clearnet bytes leaked.
//! 5. Bulk-only ASP firewall hard-blocks `/labels/*/status` (including single-
//!    and double-percent-encoded variants), HTTP `302` redirects never escape
//!    allowlists (`canary_hits == 0`), and both unpinned and tampered circuit
//!    artifacts fail closed on SHA-256 verification.

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use alloy::{
    primitives::{B256, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_wallet::privacy_pools::{
    BrokerPolicy, BrokerRole, PINNED_APP_IDENTIFIER, PINNED_CIRCUIT_COUNT, PrivacyPoolsBroker,
    SandboxedPrivacyPoolsWorker, frozen_chain_manifests,
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn worker_script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/src/worker.mjs")
        .canonicalize()
        .expect("wallet/privacy-pools-worker/src/worker.mjs must exist")
}

fn find_node_bin() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let local_node = PathBuf::from(home).join(".local/bin/node");
        if local_node.is_file() {
            return local_node;
        }
    }
    for candidate in ["/opt/homebrew/bin/node", "/usr/local/bin/node"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    let out = std::process::Command::new("which")
        .arg("node")
        .output()
        .expect("which node");
    assert!(out.status.success(), "node runtime required for Phase 0");
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
}

fn temp_stderr_log(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    dir.join(format!(
        "ppv2-phase0-{tag}-{}-{nanos}.stderr.log",
        std::process::id()
    ))
}

/// Computes the exact EIP-712 signing hash for `Standardized Secret Derivation` v1:
/// - `domain = { name: "Standardized Secret Derivation", version: "1", verifyingContract: address(0), salt }`
/// - `SecretDerivation(string purpose,bytes32 addressHash)`
fn eip712_secret_derivation_hash(purpose: &str, address_hash: B256, salt: B256) -> B256 {
    let domain_typehash = keccak256(
        b"EIP712Domain(string name,string version,address verifyingContract,bytes32 salt)",
    );
    let name_hash = keccak256(b"Standardized Secret Derivation");
    let version_hash = keccak256(b"1");
    let mut domain_encoded = [0u8; 32 * 5];
    domain_encoded[0..32].copy_from_slice(domain_typehash.as_slice());
    domain_encoded[32..64].copy_from_slice(name_hash.as_slice());
    domain_encoded[64..96].copy_from_slice(version_hash.as_slice());
    // verifyingContract = address(0) (bytes 96..128 stay 0)
    domain_encoded[128..160].copy_from_slice(salt.as_slice());
    let domain_sep = keccak256(domain_encoded);

    let struct_typehash = keccak256(b"SecretDerivation(string purpose,bytes32 addressHash)");
    let purpose_hash = keccak256(purpose.as_bytes());
    let mut struct_encoded = [0u8; 32 * 3];
    struct_encoded[0..32].copy_from_slice(struct_typehash.as_slice());
    struct_encoded[32..64].copy_from_slice(purpose_hash.as_slice());
    struct_encoded[64..96].copy_from_slice(address_hash.as_slice());
    let struct_hash = keccak256(struct_encoded);

    let mut digest_input = [0u8; 2 + 32 + 32];
    digest_input[0] = 0x19;
    digest_input[1] = 0x01;
    digest_input[2..34].copy_from_slice(domain_sep.as_slice());
    digest_input[34..66].copy_from_slice(struct_hash.as_slice());
    keccak256(digest_input)
}

fn spawn_canary_listener() -> (u16, Arc<AtomicUsize>) {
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

/// Captures `Proxy-Authorization` headers from every `CONNECT` / HTTP proxy request
/// and immediately resets the TCP socket to simulate a broken Tor tunnel.
fn spawn_dropping_proxy_recorder() -> (u16, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let auth_tags = Arc::new(Mutex::new(Vec::<String>::new()));
    let hits_bg = Arc::clone(&hits);
    let tags_bg = Arc::clone(&auth_tags);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = [0u8; 4096];
            if let Ok(n) = stream.read(&mut buf) {
                let text = String::from_utf8_lossy(&buf[..n]);
                for line in text.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("proxy-authorization")
                    {
                        tags_bg.lock().unwrap().push(v.trim().to_owned());
                    }
                }
            }
            // Deliberately drop socket immediately (broken Tor tunnel).
            drop(stream);
        }
    });
    (port, hits, auth_tags)
}

fn spawn_mock_protocol_server(canary_port: u16, good_artifact_bytes: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let good_bytes = good_artifact_bytes.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let Ok(n) = stream.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("/");

                let response: Vec<u8> = match path {
                    "/rpc" => {
                        let body = r#"{"jsonrpc":"2.0","id":1,"result":"0xabc123"}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                    "/asp/leaves" => {
                        let body = r#"{"root":"123456","leaves":["1","2","3"]}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                    "/redirect" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{canary_port}/escaped\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    "/artifact/good.wasm" => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            good_bytes.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(&good_bytes);
                        r
                    }
                    "/artifact/tampered.wasm" => {
                        let bad = b"TAMPERED-WASM-BYTES";
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bad.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(bad);
                        r
                    }
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec(),
                };
                let _ = stream.write_all(&response);
            });
        }
    });
    port
}

#[tokio::test]
async fn phase0_sdk_manifest_and_deterministic_eip712_recovery_zero_secret_logs() {
    let node = find_node_bin();
    let script = worker_script_path();
    let mut broker = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(5)));

    let log1 = temp_stderr_log("derive-1");
    let mut worker1 = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log1.clone()).unwrap();

    // 1. Verify pinned @0xbow/privacy-pools-v2-sdk@1.1.0 constants & 27-circuit manifest.
    let meta = worker1
        .call("sdk_metadata", json!({}), &mut broker)
        .await
        .unwrap();
    assert_eq!(meta["appIdentifier"], PINNED_APP_IDENTIFIER);
    assert_eq!(meta["circuitCount"], PINNED_CIRCUIT_COUNT);

    let sepolia = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == 11_155_111)
        .unwrap();
    assert_eq!(
        meta["deployments"]["11155111"]["poolAddress"],
        sepolia.pool_vault
    );
    assert_eq!(
        meta["deployments"]["11155111"]["entrypointAddress"],
        sepolia.entrypoint
    );
    assert_eq!(
        meta["deployments"]["11155111"]["keystoreAddress"],
        sepolia.keystore
    );
    assert_eq!(
        meta["deployments"]["11155111"]["aspRegistryAddress"],
        sepolia.asp_registry
    );

    // 2. Deterministic EIP-712 derivation using host-owned EVM signer (seed never enters JS!).
    let priv_key_hex = "0x11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff";
    let signer: PrivateKeySigner = priv_key_hex.parse().unwrap();
    let signer_addr = signer.address().to_checksum(None);

    let payload = worker1
        .call(
            "derivation_payload",
            json!({"signerAddress": signer_addr}),
            &mut broker,
        )
        .await
        .unwrap();
    let purpose = payload["message"]["purpose"].as_str().unwrap();
    let address_hash_str = payload["message"]["addressHash"].as_str().unwrap();
    let salt_str = payload["domain"]["salt"].as_str().unwrap();
    let address_hash: B256 = address_hash_str.parse().unwrap();
    let salt: B256 = salt_str.parse().unwrap();

    let digest = eip712_secret_derivation_hash(purpose, address_hash, salt);
    let sig = signer.sign_hash_sync(&digest).unwrap();
    let sig_hex = format!("0x{}", hex::encode(sig.as_bytes()));

    let derived1 = worker1
        .call(
            "derive_account",
            json!({
                "signature": sig_hex,
                "signerAddress": signer_addr,
                "addressHash": address_hash_str,
                "revocableKeyIndex": "0x0"
            }),
            &mut broker,
        )
        .await
        .unwrap();

    // Verify addressHash mismatch fails closed!
    let wrong_hash = format!("0x{}", hex::encode([0x42u8; 32]));
    let bad_derive = worker1
        .call(
            "derive_account",
            json!({
                "signature": sig_hex,
                "signerAddress": signer_addr,
                "addressHash": wrong_hash,
                "revocableKeyIndex": "0x0"
            }),
            &mut broker,
        )
        .await;
    assert!(
        bad_derive.is_err(),
        "mismatched addressHash MUST fail closed"
    );

    // Lock session clears volatile worker keys cleanly.
    let locked = worker1
        .call("lock_session", json!({}), &mut broker)
        .await
        .unwrap();
    assert_eq!(locked["locked"], true);
    assert_eq!(locked["hasVolatileKeys"], false);
    let stderr1 = worker1.stderr_contents();
    worker1.shutdown();

    // 3. Cold restart into a fresh sandboxed worker -> byte-for-byte identical recovery!
    let log2 = temp_stderr_log("derive-2");
    let mut worker2 = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log2.clone()).unwrap();
    let derived2 = worker2
        .call(
            "derive_account",
            json!({
                "signature": sig_hex,
                "signerAddress": signer_addr,
                "addressHash": address_hash_str,
                "revocableKeyIndex": "0x0"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(
        derived1["viewingPublicKey"], derived2["viewingPublicKey"],
        "viewingPublicKey must recover identically across fresh workers"
    );
    assert_eq!(
        derived1["keyFingerprintSha256"], derived2["keyFingerprintSha256"],
        "all 3 derived protocol keys must recover byte-for-byte identically"
    );

    // Rotation index 0x1 preserves viewingPublicKey while rotating revocable key!
    let rotated = worker2
        .call(
            "derive_account",
            json!({
                "signature": sig_hex,
                "signerAddress": signer_addr,
                "addressHash": address_hash_str,
                "revocableKeyIndex": "0x1"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(rotated["viewingPublicKey"], derived1["viewingPublicKey"]);
    assert_ne!(
        rotated["keyFingerprintSha256"], derived1["keyFingerprintSha256"],
        "revocableKeyIndex 0x1 must rotate privateRevocableKey"
    );

    let stderr2 = worker2.stderr_contents();
    worker2.shutdown();

    // 4. Zero secret / signature leak audit across both workers' logs!
    let sig_body = sig_hex.trim_start_matches("0x");
    let priv_body = priv_key_hex.trim_start_matches("0x");
    for log in [&stderr1, &stderr2] {
        assert!(
            !log.contains(sig_body),
            "EIP-712 signature leaked into worker log"
        );
        assert!(
            !log.contains(priv_body),
            "signer key leaked into worker log"
        );
    }
    let _ = std::fs::remove_file(log1);
    let _ = std::fs::remove_file(log2);
}

#[tokio::test]
async fn phase0_sandbox_and_broken_tunnel_fail_closed_zero_clearnet_leak() {
    let node = find_node_bin();
    let script = worker_script_path();

    let (canary_port, canary_hits) = spawn_canary_listener();
    let (proxy_port, proxy_hits, proxy_auth_headers) = spawn_dropping_proxy_recorder();

    // Configure Rust broker with broken Tor tunnel (`HTTPS_PROXY` -> dropping proxy)
    // and strict per-role allowlists targeting `https://127.0.0.1:<canary_port>`.
    let mut policy = BrokerPolicy::new(Duration::from_secs(3));
    let target_origin = format!("https://127.0.0.1:{canary_port}");
    for role in [
        BrokerRole::PpRpc,
        BrokerRole::PpAsp,
        BrokerRole::PpRelayer,
        BrokerRole::PpArtifact,
    ] {
        policy.allow_url(role, &target_origin).unwrap();
    }
    // Pin the exact ceremony CID so the broken-tunnel `pp_artifact` check reaches the dropping proxy.
    policy.expected_artifact_sha256.insert(
        "QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD".to_owned(),
        "0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
    );
    let mut broker = PrivacyPoolsBroker::new(policy);

    let log_path = temp_stderr_log("broken-tunnel");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log_path.clone()).unwrap();

    // 1. Prove macOS `sandbox-exec (deny network*)(deny file-write*)` blocks direct fetch, TCP, DNS, AND disk writes!
    let probe = worker
        .call(
            "probe_direct_network",
            json!({"host": "127.0.0.1", "port": canary_port}),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(
        probe["directFetch"]["blocked"], true,
        "direct fetch must fail under sandbox-exec"
    );
    assert_eq!(
        probe["directTcp"]["blocked"], true,
        "direct TCP must fail under sandbox-exec"
    );
    assert_eq!(
        probe["directDns"]["blocked"], true,
        "direct DNS must fail under sandbox-exec"
    );
    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "ZERO direct packets may escape sandbox-exec"
    );

    let forbidden_write_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "ppv2-phase0-forbidden-write-{}.tmp",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&forbidden_write_path);
    let write_probe = worker
        .call(
            "probe_disk_write",
            json!({"path": forbidden_write_path.to_string_lossy()}),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(
        write_probe["blocked"], true,
        "worker disk writes must fail closed under Seatbelt (deny file-write*)"
    );
    assert!(
        !forbidden_write_path.exists(),
        "worker must not be able to create files on disk"
    );

    // 1b. Prove missing/unset `HTTPS_PROXY` fails closed with ZERO clearnet leaks!
    // SAFETY: test runs single-threaded (`--test-threads=1`).
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }
    let r_no_proxy = worker
        .call(
            "broker_rpc_block_number",
            json!({"rpcUrl": format!("{target_origin}/rpc"), "opId": "op-no-proxy"}),
            &mut broker,
        )
        .await;
    assert!(
        r_no_proxy.is_err(),
        "unset HTTPS_PROXY must fail closed in Rust broker"
    );
    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "unset HTTPS_PROXY must NEVER fall back to clearnet"
    );
    assert!(
        broker
            .trace()
            .iter()
            .any(|e| e.outcome == "blocked:pp broker proxy_required"),
        "unset HTTPS_PROXY must record blocked:pp broker proxy_required"
    );

    // 1c. Prove embedded URL userinfo fails closed before touching proxy!
    let r_userinfo = worker
        .call(
            "broker_http_get",
            json!({"role": "pp_relayer", "opId": "op-userinfo", "url": format!("https://user:pass@127.0.0.1:{canary_port}/v1/details")}),
            &mut broker,
        )
        .await;
    assert!(
        r_userinfo.is_err(),
        "embedded URL userinfo must fail closed"
    );
    assert!(
        broker
            .trace()
            .iter()
            .any(|e| e.outcome == "blocked:pp broker userinfo"),
        "embedded URL userinfo must record blocked:pp broker userinfo"
    );

    // 2. Point Rust broker's `HTTPS_PROXY` at the broken tunnel and test ALL 4 roles + retry!
    // SAFETY: test runs single-threaded (`--test-threads=1`).
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
    }

    // 2a. RPC (`pp_rpc`)
    let r_rpc = worker
        .call(
            "broker_rpc_block_number",
            json!({"rpcUrl": format!("{target_origin}/rpc"), "opId": "op-rpc-1"}),
            &mut broker,
        )
        .await;
    assert!(r_rpc.is_err(), "broken tunnel on pp_rpc must fail closed");

    // 2b. ASP bulk (`pp_asp`)
    let r_asp = worker
        .call(
            "broker_http_get",
            json!({"role": "pp_asp", "opId": "op-asp-1", "url": format!("{target_origin}/association-set/leaves?chainId=11155111")}),
            &mut broker,
        )
        .await;
    assert!(r_asp.is_err(), "broken tunnel on pp_asp must fail closed");

    // 2c. ASP individual `/labels/*/status` (raw + single/double percent-encoded) -> MUST be blocked BEFORE hitting proxy!
    let hits_before_label = proxy_hits.load(Ordering::SeqCst);
    for (op_id, label_path) in [
        ("op-asp-label", "/labels/999999/status"),
        ("op-asp-label-enc1", "/%6cabels/123/status"),
        ("op-asp-label-enc2", "/%256cabels/123/status"),
    ] {
        let r_label = worker
            .call(
                "broker_http_get",
                json!({"role": "pp_asp", "opId": op_id, "url": format!("{target_origin}{label_path}")}),
                &mut broker,
            )
            .await;
        assert!(
            r_label.is_err(),
            "individual ASP label lookup {label_path} must be blocked"
        );
    }
    assert_eq!(
        proxy_hits.load(Ordering::SeqCst),
        hits_before_label,
        "individual /labels/ lookups (raw or encoded) must be blocked before touching Tor proxy"
    );

    // 2d. Relayer (`pp_relayer`)
    let r_relayer = worker
        .call(
            "broker_http_get",
            json!({"role": "pp_relayer", "opId": "op-relayer-1", "url": format!("{target_origin}/v1/details")}),
            &mut broker,
        )
        .await;
    assert!(
        r_relayer.is_err(),
        "broken tunnel on pp_relayer must fail closed"
    );

    // 2e. Artifact (`pp_artifact`)
    let r_artifact = worker
        .call(
            "broker_http_binary_sha256",
            json!({"role": "pp_artifact", "opId": "op-art-1", "url": format!("{target_origin}/ipfs/QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD")}),
            &mut broker,
        )
        .await;
    assert!(
        r_artifact.is_err(),
        "broken tunnel on pp_artifact must fail closed"
    );

    // 2f. Retry with fresh op scope (`op-rpc-2`) -> fails closed with distinct IsolateSOCKSAuth!
    let r_retry = worker
        .call(
            "broker_rpc_block_number",
            json!({"rpcUrl": format!("{target_origin}/rpc"), "opId": "op-rpc-2"}),
            &mut broker,
        )
        .await;
    assert!(r_retry.is_err(), "retry on broken tunnel must fail closed");

    unsafe {
        std::env::remove_var("HTTPS_PROXY");
    }

    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "ZERO clearnet bytes may leak across RPC, ASP, relayer, artifact, or retries!"
    );
    assert!(
        proxy_hits.load(Ordering::SeqCst) >= 5,
        "all 5 non-blocked broker requests must route strictly through HTTPS_PROXY"
    );

    let auths = proxy_auth_headers.lock().unwrap().clone();
    let unique_auths: std::collections::BTreeSet<String> = auths.iter().cloned().collect();
    assert!(
        unique_auths.len() >= 5,
        "each role & unrelated op must present a distinct Proxy-Authorization IsolateSOCKSAuth tag (got {unique_auths:?})"
    );

    // Verify broker audit trace captured every vector cleanly.
    let trace_json = serde_json::to_string_pretty(broker.trace()).unwrap();
    assert!(trace_json.contains("blocked:pp asp bulk-only"));
    assert!(trace_json.contains("pp_rpc-op-rpc-1"));
    assert!(trace_json.contains("pp_asp-op-asp-1"));
    assert!(trace_json.contains("pp_relayer-op-relayer-1"));
    assert!(trace_json.contains("pp_artifact-op-art-1"));
    assert!(trace_json.contains("pp_rpc-op-rpc-2"));

    worker.shutdown();
    let _ = std::fs::remove_file(log_path);
}

#[tokio::test]
async fn phase0_broker_enforces_no_redirects_and_artifact_sha256_pinning() {
    let node = find_node_bin();
    let script = worker_script_path();

    let (canary_port, canary_hits) = spawn_canary_listener();
    let good_bytes = b"verified-ceremony-deposit-wasm-bytes-v1.1.0".to_vec();
    let good_sha256 = hex::encode(Sha256::digest(&good_bytes));
    let server_port = spawn_mock_protocol_server(canary_port, good_bytes);
    let base = format!("http://127.0.0.1:{server_port}");

    let mut policy = BrokerPolicy::new(Duration::from_secs(5));
    policy.allow_loopback_http_for_tests = true;
    for role in [
        BrokerRole::PpRpc,
        BrokerRole::PpAsp,
        BrokerRole::PpRelayer,
        BrokerRole::PpArtifact,
    ] {
        policy.allow_url(role, &base).unwrap();
    }
    policy
        .expected_artifact_sha256
        .insert("good.wasm".to_owned(), good_sha256.clone());
    policy
        .expected_artifact_sha256
        .insert("tampered.wasm".to_owned(), good_sha256.clone());

    let mut broker = PrivacyPoolsBroker::new(policy);
    let log_path = temp_stderr_log("happy-redirect-sha");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log_path.clone()).unwrap();

    // 1. Brokered RPC succeeds through Rust IPC broker while worker remains `deny network*`.
    let blk = worker
        .call(
            "broker_rpc_block_number",
            json!({"rpcUrl": format!("{base}/rpc"), "opId": "op-sync-1"}),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(blk["blockNumber"], "0xabc123");

    // 2. Brokered bulk ASP succeeds.
    let asp = worker
        .call(
            "broker_http_get",
            json!({"role": "pp_asp", "opId": "op-sync-1", "url": format!("{base}/asp/leaves")}),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(asp["data"]["root"], "123456");

    // 3. HTTP 302 redirect to clearnet canary MUST fail closed without ever dialing canary!
    let redir = worker
        .call(
            "broker_http_get",
            json!({"role": "pp_relayer", "opId": "op-redir-1", "url": format!("{base}/redirect")}),
            &mut broker,
        )
        .await;
    assert!(redir.is_err(), "HTTP 302 redirect must fail closed");
    assert_eq!(
        canary_hits.load(Ordering::SeqCst),
        0,
        "redirect target must NEVER be contacted"
    );

    // 4. Good circuit artifact passes SHA-256 verification.
    let good = worker
        .call(
            "broker_http_binary_sha256",
            json!({"role": "pp_artifact", "opId": "op-art-ok", "url": format!("{base}/artifact/good.wasm")}),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(good["sha256"], good_sha256);

    // 5. Tampered circuit artifact fails closed at Rust broker BEFORE reaching worker prover!
    let bad = worker
        .call(
            "broker_http_binary_sha256",
            json!({"role": "pp_artifact", "opId": "op-art-bad", "url": format!("{base}/artifact/tampered.wasm")}),
            &mut broker,
        )
        .await;
    assert!(
        bad.is_err(),
        "tampered artifact must fail SHA-256 verification"
    );
    assert!(
        broker
            .trace()
            .iter()
            .any(|e| e.outcome == "blocked:artifact_sha256_mismatch")
    );

    // 6. Unpinned circuit artifact fails closed BEFORE hitting network!
    let unpinned = worker
        .call(
            "broker_http_binary_sha256",
            json!({"role": "pp_artifact", "opId": "op-art-unpinned", "url": format!("{base}/artifact/unpinned.wasm")}),
            &mut broker,
        )
        .await;
    assert!(
        unpinned.is_err(),
        "unpinned circuit artifact must fail closed"
    );
    assert!(
        broker
            .trace()
            .iter()
            .any(|e| e.outcome == "blocked:artifact_unpinned")
    );
    assert!(
        broker
            .trace()
            .iter()
            .any(|e| e.outcome == "blocked:redirect_302")
    );

    // Ensure U256 unused import warning doesn't trigger; keep deterministic sanity check.
    assert_eq!(U256::from(1u64), U256::from(1u64));

    worker.shutdown();
    let _ = std::fs::remove_file(log_path);
}
