//! Privacy Pools v2 Phase 0 Exit-Evidence Integration Suite (macOS Seatbelt sandbox).

mod support;

use std::{
    collections::BTreeSet,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    sync::atomic::Ordering,
    time::Duration,
};

use alloy::{
    primitives::{B256, U256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_wallet::privacy_pools::{
    BrokerPolicy, PINNED_APP_IDENTIFIER, PINNED_CIRCUIT_COUNT, PrivacyPoolsBroker,
    SandboxedPrivacyPoolsWorker, frozen_chain_manifests,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::{
    EnvGuard, allow_all_pp_roles, eip712_secret_derivation_hash, find_node_bin,
    spawn_canary_listener, spawn_dropping_proxy_recorder, temp_stderr_log, worker_script_path,
};

fn spawn_mock_protocol_server(canary_port: u16, good_artifact_bytes: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let good_bytes = good_artifact_bytes.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let Ok(n) = stream.read(&mut buf) else { return };
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/");
                let bin_resp = |bytes: &[u8]| {
                    let mut r = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).into_bytes();
                    r.extend_from_slice(bytes);
                    r
                };
                let json_resp = |body: &str| {
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
                };
                let response: Vec<u8> = match path {
                    "/rpc" => json_resp(r#"{"jsonrpc":"2.0","id":1,"result":"0xabc123"}"#),
                    "/asp/leaves" => json_resp(r#"{"root":"123456","leaves":["1","2","3"]}"#),
                    "/redirect" => format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{canary_port}/escaped\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes(),
                    "/artifact/good.wasm" => bin_resp(&good_bytes),
                    "/artifact/tampered.wasm" => bin_resp(b"TAMPERED-WASM-BYTES"),
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&response);
            });
        }
    });
    port
}

#[tokio::test]
async fn phase0_sdk_manifest_and_deterministic_eip712_recovery_zero_secret_logs() {
    let (node, script) = (find_node_bin(), worker_script_path());
    let mut broker = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(5)));

    let log1 = temp_stderr_log("phase0-derive-1");
    let mut worker1 = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log1.clone()).unwrap();

    let meta = worker1.call("sdk_metadata", json!({}), &mut broker).await.unwrap();
    assert_eq!(meta["appIdentifier"], PINNED_APP_IDENTIFIER);
    assert_eq!(meta["circuitCount"], PINNED_CIRCUIT_COUNT);

    let sepolia = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 11_155_111).unwrap();
    let d = &meta["deployments"]["11155111"];
    assert_eq!((&d["poolAddress"], &d["entrypointAddress"], &d["keystoreAddress"], &d["aspRegistryAddress"]), (&json!(sepolia.pool_vault), &json!(sepolia.entrypoint), &json!(sepolia.keystore), &json!(sepolia.asp_registry)));

    let priv_key_hex = "0x11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff";
    let signer: PrivateKeySigner = priv_key_hex.parse().unwrap();
    let signer_addr = signer.address().to_checksum(None);

    let payload = worker1.call("derivation_payload", json!({"signerAddress": signer_addr}), &mut broker).await.unwrap();
    let purpose = payload["message"]["purpose"].as_str().unwrap();
    let address_hash_str = payload["message"]["addressHash"].as_str().unwrap();
    let address_hash: B256 = address_hash_str.parse().unwrap();
    let salt: B256 = payload["domain"]["salt"].as_str().unwrap().parse().unwrap();
    let sig_hex = format!("0x{}", hex::encode(signer.sign_hash_sync(&eip712_secret_derivation_hash(purpose, address_hash, salt)).unwrap().as_bytes()));

    let derived1 = worker1.call("derive_account", json!({"signature": sig_hex, "signerAddress": signer_addr, "addressHash": address_hash_str, "revocableKeyIndex": "0x0"}), &mut broker).await.unwrap();
    let bad_derive = worker1.call("derive_account", json!({"signature": sig_hex, "signerAddress": signer_addr, "addressHash": format!("0x{}", hex::encode([0x42u8; 32])), "revocableKeyIndex": "0x0"}), &mut broker).await;
    assert!(bad_derive.is_err());

    let locked = worker1.call("lock_session", json!({}), &mut broker).await.unwrap();
    assert_eq!((&locked["locked"], &locked["hasVolatileKeys"]), (&json!(true), &json!(false)));
    let stderr1 = worker1.stderr_contents();
    worker1.shutdown();

    let log2 = temp_stderr_log("phase0-derive-2");
    let mut worker2 = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log2.clone()).unwrap();
    let derived2 = worker2.call("derive_account", json!({"signature": sig_hex, "signerAddress": signer_addr, "addressHash": address_hash_str, "revocableKeyIndex": "0x0"}), &mut broker).await.unwrap();
    assert_eq!((&derived1["viewingPublicKey"], &derived1["keyFingerprintSha256"]), (&derived2["viewingPublicKey"], &derived2["keyFingerprintSha256"]));

    let rotated = worker2.call("derive_account", json!({"signature": sig_hex, "signerAddress": signer_addr, "addressHash": address_hash_str, "revocableKeyIndex": "0x1"}), &mut broker).await.unwrap();
    assert_eq!(rotated["viewingPublicKey"], derived1["viewingPublicKey"]);
    assert_ne!(rotated["keyFingerprintSha256"], derived1["keyFingerprintSha256"]);
    let stderr2 = worker2.stderr_contents();
    worker2.shutdown();

    let (sig_body, priv_body) = (sig_hex.trim_start_matches("0x"), priv_key_hex.trim_start_matches("0x"));
    for log in [&stderr1, &stderr2] {
        assert!(!log.contains(sig_body) && !log.contains(priv_body));
    }
    let _ = std::fs::remove_file(log1);
    let _ = std::fs::remove_file(log2);
}

#[tokio::test]
async fn phase0_sandbox_and_broken_tunnel_fail_closed_zero_clearnet_leak() {
    let (node, script) = (find_node_bin(), worker_script_path());
    let (canary_port, canary_hits) = spawn_canary_listener();
    let (proxy_port, proxy_hits, proxy_auth_headers) = spawn_dropping_proxy_recorder();

    let mut policy = BrokerPolicy::new(Duration::from_secs(3));
    let target_origin = format!("https://127.0.0.1:{canary_port}");
    allow_all_pp_roles(&mut policy, &target_origin);
    policy.expected_artifact_sha256.insert("QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD".into(), "0".repeat(64));
    let mut broker = PrivacyPoolsBroker::new(policy);

    let log_path = temp_stderr_log("phase0-broken-tunnel");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log_path.clone()).unwrap();

    // 1. macOS sandbox-exec blocks direct fetch, TCP, DNS, and disk writes.
    let probe = worker.call("probe_direct_network", json!({"host": "127.0.0.1", "port": canary_port}), &mut broker).await.unwrap();
    assert_eq!((&probe["directFetch"]["blocked"], &probe["directTcp"]["blocked"], &probe["directDns"]["blocked"]), (&json!(true), &json!(true), &json!(true)));
    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);

    let forbidden = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ppv2-phase0-forbidden-write-{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&forbidden);
    assert_eq!(worker.call("probe_disk_write", json!({"path": forbidden.to_string_lossy()}), &mut broker).await.unwrap()["blocked"], true);
    assert!(!forbidden.exists());

    // 1b & 1c: Missing HTTPS_PROXY and embedded URL userinfo fail closed before touching proxy.
    let mut env_guard = EnvGuard::clear_proxy();
    assert!(worker.call("broker_rpc_block_number", json!({"rpcUrl": format!("{target_origin}/rpc"), "opId": "op-no-proxy"}), &mut broker).await.is_err());
    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);
    assert!(broker.trace().iter().any(|e| e.outcome == "blocked:pp broker proxy_required"));

    assert!(worker.call("broker_http_get", json!({"role": "pp_relayer", "opId": "op-userinfo", "url": format!("https://user:pass@127.0.0.1:{canary_port}/v1/details")}), &mut broker).await.is_err());
    assert!(broker.trace().iter().any(|e| e.outcome == "blocked:pp broker userinfo"));

    // 2. Broken tunnel across all 4 roles + retry; individual /labels/* blocked pre-proxy.
    let proxy_url = format!("http://127.0.0.1:{proxy_port}");
    env_guard.apply(&[("HTTPS_PROXY", Some(&proxy_url))]);

    assert!(worker.call("broker_rpc_block_number", json!({"rpcUrl": format!("{target_origin}/rpc"), "opId": "op-rpc-1"}), &mut broker).await.is_err());
    assert!(worker.call("broker_http_get", json!({"role": "pp_asp", "opId": "op-asp-1", "url": format!("{target_origin}/association-set/leaves?chainId=11155111")}), &mut broker).await.is_err());

    let hits_before_label = proxy_hits.load(Ordering::SeqCst);
    for (op_id, label_path) in [
        ("op-asp-label", "/labels/999999/status"),
        ("op-asp-label-enc1", "/%6cabels/123/status"),
        ("op-asp-label-enc2", "/%256cabels/123/status"),
    ] {
        assert!(worker.call("broker_http_get", json!({"role": "pp_asp", "opId": op_id, "url": format!("{target_origin}{label_path}")}), &mut broker).await.is_err());
    }
    assert_eq!(proxy_hits.load(Ordering::SeqCst), hits_before_label);

    assert!(worker.call("broker_http_get", json!({"role": "pp_relayer", "opId": "op-relayer-1", "url": format!("{target_origin}/v1/details")}), &mut broker).await.is_err());
    assert!(worker.call("broker_http_binary_sha256", json!({"role": "pp_artifact", "opId": "op-art-1", "url": format!("{target_origin}/ipfs/QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD")}), &mut broker).await.is_err());
    assert!(worker.call("broker_rpc_block_number", json!({"rpcUrl": format!("{target_origin}/rpc"), "opId": "op-rpc-2"}), &mut broker).await.is_err());
    drop(env_guard);

    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);
    assert!(proxy_hits.load(Ordering::SeqCst) >= 5);
    let unique_auths: BTreeSet<String> = proxy_auth_headers.lock().unwrap().iter().cloned().collect();
    assert!(unique_auths.len() >= 5);

    let trace_json = serde_json::to_string_pretty(broker.trace()).unwrap();
    for needle in ["blocked:pp asp bulk-only", "pp_rpc-op-rpc-1", "pp_asp-op-asp-1", "pp_relayer-op-relayer-1", "pp_artifact-op-art-1", "pp_rpc-op-rpc-2"] {
        assert!(trace_json.contains(needle));
    }
    worker.shutdown();
    let _ = std::fs::remove_file(log_path);
}

#[tokio::test]
async fn phase0_broker_enforces_no_redirects_and_artifact_sha256_pinning() {
    let _env = EnvGuard::clear_proxy();
    let (node, script) = (find_node_bin(), worker_script_path());
    let (canary_port, canary_hits) = spawn_canary_listener();
    let good_bytes = b"verified-ceremony-deposit-wasm-bytes-v1.1.0".to_vec();
    let good_sha256 = hex::encode(Sha256::digest(&good_bytes));
    let base = format!("http://127.0.0.1:{}", spawn_mock_protocol_server(canary_port, good_bytes));

    let mut policy = BrokerPolicy::new(Duration::from_secs(5));
    policy.allow_loopback_http_for_tests = true;
    allow_all_pp_roles(&mut policy, &base);
    policy.expected_artifact_sha256.insert("good.wasm".into(), good_sha256.clone());
    policy.expected_artifact_sha256.insert("tampered.wasm".into(), good_sha256.clone());

    let mut broker = PrivacyPoolsBroker::new(policy);
    let log_path = temp_stderr_log("phase0-happy-redirect-sha");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log_path.clone()).unwrap();

    assert_eq!(worker.call("broker_rpc_block_number", json!({"rpcUrl": format!("{base}/rpc"), "opId": "op-sync-1"}), &mut broker).await.unwrap()["blockNumber"], "0xabc123");
    assert_eq!(worker.call("broker_http_get", json!({"role": "pp_asp", "opId": "op-sync-1", "url": format!("{base}/asp/leaves")}), &mut broker).await.unwrap()["data"]["root"], "123456");

    assert!(worker.call("broker_http_get", json!({"role": "pp_relayer", "opId": "op-redir-1", "url": format!("{base}/redirect")}), &mut broker).await.is_err());
    assert_eq!(canary_hits.load(Ordering::SeqCst), 0);

    assert_eq!(worker.call("broker_http_binary_sha256", json!({"role": "pp_artifact", "opId": "op-art-ok", "url": format!("{base}/artifact/good.wasm")}), &mut broker).await.unwrap()["sha256"], good_sha256);
    assert!(worker.call("broker_http_binary_sha256", json!({"role": "pp_artifact", "opId": "op-art-bad", "url": format!("{base}/artifact/tampered.wasm")}), &mut broker).await.is_err());
    assert!(worker.call("broker_http_binary_sha256", json!({"role": "pp_artifact", "opId": "op-art-unpinned", "url": format!("{base}/artifact/unpinned.wasm")}), &mut broker).await.is_err());

    for outcome in ["blocked:artifact_sha256_mismatch", "blocked:artifact_unpinned", "blocked:redirect_302"] {
        assert!(broker.trace().iter().any(|e| e.outcome == outcome));
    }
    assert_eq!(U256::from(1u64), U256::from(1u64));
    worker.shutdown();
    let _ = std::fs::remove_file(log_path);
}

#[tokio::test]
#[ignore = "requires live internet + bundled Tor binary (run with -- --ignored --nocapture)"]
async fn live_base_mainnet_privacy_pools_over_rotating_tor_exits() {
    use cloak_wallet::privacy_pools::{BrokerHttpRequest, BrokerRole, base64_decode, base64_encode};
    use std::collections::BTreeMap;
    use std::net::{Shutdown, TcpStream};
    use std::process::{Child, Command, Stdio};

    struct TorGuard(Child, std::path::PathBuf);
    impl Drop for TorGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    let tor_bin = std::env::var("CLOAK_TOR_BIN").unwrap_or_else(|_| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/build/Cloak.app/Contents/Resources/tor/tor").to_string_lossy().into_owned()
    });
    assert!(Path::new(&tor_bin).exists(), "bundled tor binary not found at {tor_bin}");

    let socks_port = { let l = TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
    let data_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ppv2-live-tor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_dir);
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut tor_child = Command::new(&tor_bin)
        .args(["--SocksPort", &format!("127.0.0.1:{socks_port} IsolateSOCKSAuth"), "--DataDirectory", &data_dir.to_string_lossy(), "--Log", "notice stdout"])
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn tor");

    let stdout = tor_child.stdout.take().unwrap();
    let _tor = TorGuard(tor_child, data_dir.clone());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut sent = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !sent && line.contains("Bootstrapped 100%") {
                let _ = ready_tx.send(true);
                sent = true;
            }
        }
        if !sent { let _ = ready_tx.send(false); }
    });
    assert!(ready_rx.recv_timeout(Duration::from_secs(45)).unwrap_or(false), "Tor failed to bootstrap");
    eprintln!("[live-tor] Tor bootstrapped on 127.0.0.1:{socks_port}");

    // Minimal HTTP CONNECT -> Tor SOCKS5 IsolateSOCKSAuth tunnel matching ShieldedWalletTunnel.
    let tunnel_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let tunnel_port = tunnel_listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut cli in tunnel_listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut raw = Vec::new();
                let mut tmp = [0u8; 2048];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") && raw.len() < 8192 {
                    let Ok(n) = cli.read(&mut tmp) else { return };
                    if n == 0 { return; }
                    raw.extend_from_slice(&tmp[..n]);
                }
                let head = String::from_utf8_lossy(&raw);
                let target = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
                let Some((host, port_s)) = target.rsplit_once(':') else { return };
                let Ok(port) = port_s.parse::<u16>() else { return };
                let tag = head.lines().find(|l| l.to_ascii_lowercase().starts_with("proxy-authorization: basic "))
                    .and_then(|l| l.split_whitespace().nth(2))
                    .and_then(base64_decode)
                    .and_then(|b| String::from_utf8(b).ok())
                    .unwrap_or_else(|| "default:x".into());
                let (u, p) = tag.split_once(':').unwrap_or((&tag, "x"));
                eprintln!("[live-tor] CONNECT {host}:{port} scope={u}");
                let Ok(mut up) = TcpStream::connect(("127.0.0.1", socks_port)) else { return };
                let mut auth = vec![0x01, u.len().min(255) as u8];
                auth.extend_from_slice(&u.as_bytes()[..u.len().min(255)]);
                auth.push(p.len().min(255) as u8);
                auth.extend_from_slice(&p.as_bytes()[..p.len().min(255)]);
                let mut req = vec![0x05, 0x01, 0x00, 0x03, host.len() as u8];
                req.extend_from_slice(host.as_bytes());
                req.extend_from_slice(&port.to_be_bytes());
                let mut r = [0u8; 10];
                if up.write_all(&[0x05, 0x01, 0x02]).is_err() || up.read_exact(&mut r[..2]).is_err() || r[..2] != [0x05, 0x02]
                    || up.write_all(&auth).is_err() || up.read_exact(&mut r[..2]).is_err() || r[..2] != [0x01, 0x00]
                    || up.write_all(&req).is_err() || up.read_exact(&mut r[..4]).is_err() || r[1] != 0
                {
                    let _ = cli.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
                    return;
                }
                let skip = match r[3] { 1 => 6, 4 => 18, 3 => { let mut l = [0u8; 1]; let _ = up.read_exact(&mut l); l[0] as usize + 2 } _ => return };
                let mut rest = vec![0u8; skip];
                if up.read_exact(&mut rest).is_err() || cli.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").is_err() { return; }
                let (Ok(mut c2), Ok(mut u2)) = (cli.try_clone(), up.try_clone()) else { return };
                let t = std::thread::spawn(move || { let _ = std::io::copy(&mut c2, &mut u2); let _ = u2.shutdown(Shutdown::Write); });
                let _ = std::io::copy(&mut up, &mut cli);
                let _ = cli.shutdown(Shutdown::Write);
                let _ = t.join();
            });
        }
    });

    let mut env_guard = EnvGuard::clear_proxy();
    let proxy_url = format!("http://127.0.0.1:{tunnel_port}");
    env_guard.apply(&[("HTTPS_PROXY", Some(&proxy_url))]);

    let base = frozen_chain_manifests().into_iter().find(|m| m.chain_id == 8_453).unwrap();
    let mut policy = BrokerPolicy::new(Duration::from_secs(20));
    policy.allow_url(BrokerRole::PpRpc, "https://mainnet.base.org").unwrap();
    policy.allow_url(BrokerRole::PpAsp, base.asp_base_url).unwrap();
    policy.allow_url(BrokerRole::PpRelayer, base.relayer_base_url).unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    let rpc_body = r#"{"jsonrpc":"2.0","id":1,"method":"eth_blockNumber","params":[]}"#;
    let rpc_resp = broker.execute(&BrokerHttpRequest {
        role: BrokerRole::PpRpc, op_id: "live-rpc-1".into(), method: "POST".into(),
        url: "https://mainnet.base.org".into(),
        headers: BTreeMap::from([("content-type".into(), "application/json".into())]),
        body_base64: Some(base64_encode(rpc_body.as_bytes())),
    }).await.expect("live Base RPC over Tor");
    assert_eq!(rpc_resp.status, 200);
    let rpc_json: serde_json::Value = serde_json::from_slice(&base64_decode(&rpc_resp.body_base64).unwrap()).unwrap();
    assert!(rpc_json["result"].as_str().unwrap_or("").starts_with("0x"), "unexpected RPC result: {rpc_json}");
    eprintln!("[live-tor] Base RPC ok: {}", rpc_json["result"]);

    let asp_url = format!("{}/association-set/leaves?chainId=8453&entrypoint={}", base.asp_base_url, base.entrypoint);
    let asp_resp = broker.execute(&BrokerHttpRequest {
        role: BrokerRole::PpAsp, op_id: "live-asp-1".into(), method: "GET".into(),
        url: asp_url, headers: BTreeMap::new(), body_base64: None,
    }).await.expect("live Base 0xbow ASP over Tor");
    assert_eq!(asp_resp.status, 200);
    let asp_json: serde_json::Value = serde_json::from_slice(&base64_decode(&asp_resp.body_base64).unwrap()).unwrap();
    assert!(!asp_json["leaves"].as_array().map(|a| a.is_empty()).unwrap_or(true), "empty ASP leaves");
    eprintln!("[live-tor] Base ASP ok: {} leaves", asp_json["leaves"].as_array().unwrap().len());

    let relayer_url = format!("{}/v1/details?chainId=8453&assetAddress=0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", base.relayer_base_url);
    let relayer_resp = broker.execute(&BrokerHttpRequest {
        role: BrokerRole::PpRelayer, op_id: "live-relayer-1".into(), method: "GET".into(),
        url: relayer_url, headers: BTreeMap::new(), body_base64: None,
    }).await.expect("live Base 0xbow Relayer over rotating Tor");
    assert_eq!(relayer_resp.status, 200);
    let relayer_json: serde_json::Value = serde_json::from_slice(&base64_decode(&relayer_resp.body_base64).unwrap()).unwrap();
    println!("LIVE_TOR_TRACE={}", serde_json::to_string_pretty(broker.trace()).unwrap());
    println!("LIVE_BASE_RPC={} ASP_LEAVES={} RELAYER={}", rpc_json["result"], asp_json["leaves"].as_array().unwrap().len(), relayer_json);
    drop(env_guard);
}
