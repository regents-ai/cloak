//! Privacy Pools v2 Phase 1 Sepolia Lifecycle & Failure-Mode Integration Suite.
//!
//! Proves all Phase 1 exit gates under macOS Seatbelt
//! `(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))`:
//! 1. **Priority #1 — Live Sepolia Groth16 `deposit` proof + verified read-only artifact cache:**
//!    Downloads/verifies Sepolia `1.0.0` ceremony files into Cloak's `0o700` read-only
//!    cache (local paths handed to `(deny file-write*)` worker, zero base64 `.zkey` IPC),
//!    proves a real Groth16 `deposit` proof, and verifies `verifyProof == true` on LIVE
//!    Sepolia `0x6b780f56aa1007AbD19980Cef5b8a68a74F34d06`, plus live Sepolia
//!    `ASPRegistry.latestASPRoot()` == 33k-leaf Poseidon LeanIMT root & staging relayer
//!    `/v1/details` verification — routed through a local HTTP `CONNECT` proxy enforcing
//!    `HTTPS_PROXY` + `IsolateSOCKSAuth`.
//! 2. **Complete Sepolia Lifecycle:**
//!    Account setup -> Sync -> Deposit -> `AspScreeningPending` (spend refused) ->
//!    Bulk ASP approval -> Private transfer -> Relayed withdrawal -> Cold restart &
//!    `CSW2` encrypted restore (tamper rejection) -> Explicit user-initiated `Ragequit`
//!    public exit with privacy-loss disclosure.
//! 3. **All Mandatory Failure Modes:**
//!    Un-prewarmed prepare refusal, quote expiry during proving, ASP root drift
//!    mid-preparation, relayer timeout post-submission (`CSW2` + `PoolVault.spentNullifiers`),
//!    worker crash mid-flight + respawn reconciliation, RPC finality unavailable,
//!    verifier codehash mismatch, relayer processor mismatch, and relayer outage
//!    with ZERO silent fallback to self-relay EOA or public `Ragequit`.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use alloy::{
    primitives::{B256, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_wallet::{
    privacy_pools::{
        BrokerPolicy, BrokerRole, CapabilitiesSyncRequest, CeremonyTier, CustodyAuthorizationModel,
        HostAuthorization, PrepareOperationRequest, PrivacyPoolsBackend, PrivacyPoolsBroker,
        PrivacyPoolsOpKind, VaultBackupRequest, VerifiedArtifactCache, frozen_chain_manifests,
        pinned_circuit_artifacts,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteStatus, PrivacyPoolsVaultStore, SandboxedBackendConfig,
        SandboxedPrivacyPoolsBackend,
    },
    protocol::Code,
};
use serde_json::{Value, json};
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
    assert!(out.status.success(), "node runtime required for Phase 1");
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("ppv2-phase1-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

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

/// Minimal local HTTP `CONNECT` tunnel proxy so live read-only Sepolia checks
/// still route strictly through `HTTPS_PROXY` with recorded `Proxy-Authorization`
/// `IsolateSOCKSAuth` tags.
fn spawn_connect_proxy() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let auth_tags = Arc::new(Mutex::new(Vec::<String>::new()));
    let tags_bg = Arc::clone(&auth_tags);
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let tags_conn = Arc::clone(&tags_bg);
            std::thread::spawn(move || {
                let mut client = incoming;
                let _ = client.set_read_timeout(Some(Duration::from_secs(30)));
                let mut req_buf = Vec::new();
                let mut tmp = [0u8; 1024];
                while !req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = client.read(&mut tmp) else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    req_buf.extend_from_slice(&tmp[..n]);
                    if req_buf.len() > 16_384 {
                        return;
                    }
                }
                let head = String::from_utf8_lossy(&req_buf);
                let mut lines = head.lines();
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("");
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
                let mut c_read = client.try_clone().unwrap();
                let mut u_write = upstream.try_clone().unwrap();
                let t1 = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut c_read, &mut u_write);
                    let _ = u_write.shutdown(std::net::Shutdown::Write);
                });
                let _ = std::io::copy(&mut upstream, &mut client);
                let _ = client.shutdown(std::net::Shutdown::Write);
                let _ = t1.join();
            });
        }
    });
    (port, auth_tags)
}

/// Computes the exact Poseidon LeanIMT root using the pinned `@0xbow/privacy-pools-v2-sdk`
/// `PoseidonHashService` + `MerkleService` so our deterministic emulator serves
/// cryptographically authentic ASP roots for any leaf set.
fn compute_poseidon_lean_imt_root(node_bin: &Path, leaves: &[&str]) -> String {
    let node_modules = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/node_modules")
        .canonicalize()
        .unwrap();
    let leaves_json = serde_json::to_string(leaves).unwrap();
    let script = format!(
        r#"
const sdk = require("@0xbow/privacy-pools-v2-sdk");
(async () => {{
  const h = new sdk.PoseidonHashService();
  await h.initialize();
  const m = new sdk.MerkleService({{ hashService: h }});
  const leaves = {leaves_json}.map((l) => sdk.bigintToHex(BigInt(l)));
  const tree = m.generateTree(leaves);
  process.stdout.write(BigInt(tree.root).toString());
}})();
"#
    );
    let out = std::process::Command::new(node_bin)
        .env("NODE_PATH", node_modules)
        .arg("-e")
        .arg(script)
        .output()
        .expect("compute poseidon root");
    assert!(
        out.status.success(),
        "poseidon helper failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

struct EmulatorState {
    verifier_bytecode_hex: String,
    finalized_block_hex: Option<String>,
    asp_leaves: Vec<String>,
    asp_root_decimal: String,
    relayer_relay_addr: String,
    relayer_outage: bool,
    relayer_timeout_mode: Option<bool>, // Some(true) => timeout AFTER marking spent; Some(false) => timeout BEFORE marking spent
    spent_nullifiers: BTreeSet<String>,
    rpc_send_count: usize,
    relay_submit_count: usize,
}

fn u256_abi_word(dec: &str) -> String {
    let val = U256::from_str_radix(dec, 10).unwrap_or(U256::ZERO);
    format!("0x{:064x}", val)
}

fn spawn_sepolia_emulator(state: Arc<Mutex<EmulatorState>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sepolia = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == 11_155_111)
        .unwrap();

    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let st = Arc::clone(&state);
            let entrypoint = sepolia.entrypoint.to_owned();
            let pool_vault = sepolia.pool_vault.to_owned();
            let relayer_eoa = sepolia.relayer_signer_eoa.to_owned();
            std::thread::spawn(move || {
                let mut stream = incoming;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut content_length = 0usize;
                let mut header_end = None;
                loop {
                    let Ok(n) = stream.read(&mut tmp) else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        for line in head.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_length
                    {
                        break;
                    }
                }
                let Some(end) = header_end else {
                    return;
                };
                let head = String::from_utf8_lossy(&buf[..end]);
                let first = head.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("/");
                let body = &buf[end..end.saturating_add(content_length).min(buf.len())];

                let (status_line, resp_body) = if path == "/rpc" {
                    let req: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                    let method = req["method"].as_str().unwrap_or("");
                    let id = req["id"].clone();
                    let mut guard = st.lock().unwrap();
                    let result: Value = match method {
                        "eth_blockNumber" => json!("0xb2f400"),
                        "eth_getBlockByNumber" => {
                            if let Some(hex_num) = &guard.finalized_block_hex {
                                json!({"number": hex_num})
                            } else {
                                Value::Null
                            }
                        }
                        "eth_getCode" => json!(guard.verifier_bytecode_hex),
                        "eth_call" => {
                            let data = req["params"][0]["data"].as_str().unwrap_or("");
                            // `latestASPRoot()` selector = `0x5903c401`
                            // `spentNullifiers(uint256)` selector = `0x04a0649e`
                            if data.len() == 10 {
                                json!(u256_abi_word(&guard.asp_root_decimal))
                            } else if data.len() >= 74 {
                                let arg_hex = &data[10..74];
                                let nf = U256::from_str_radix(arg_hex, 16)
                                    .unwrap_or(U256::ZERO)
                                    .to_string();
                                let spent = guard.spent_nullifiers.contains(&nf);
                                json!(if spent {
                                    "0x0000000000000000000000000000000000000000000000000000000000000001"
                                } else {
                                    "0x0000000000000000000000000000000000000000000000000000000000000000"
                                })
                            } else {
                                json!("0x0")
                            }
                        }
                        "eth_sendRawTransaction" => {
                            guard.rpc_send_count += 1;
                            json!(format!(
                                "0x{:064x}",
                                0xde00_0000u64 + guard.rpc_send_count as u64
                            ))
                        }
                        _ => Value::Null,
                    };
                    (
                        "HTTP/1.1 200 OK",
                        json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
                    )
                } else if path.starts_with("/association-set/leaves") {
                    let guard = st.lock().unwrap();
                    (
                        "HTTP/1.1 200 OK",
                        json!({"leaves": guard.asp_leaves}).to_string(),
                    )
                } else if path == "/v1/details" {
                    let guard = st.lock().unwrap();
                    (
                        "HTTP/1.1 200 OK",
                        json!({
                            "version": "1.0.0",
                            "chains": [{
                                "id": 11155111,
                                "name": "sepolia",
                                "type": "evm",
                                "contracts": {
                                    "entrypoint": entrypoint,
                                    "poolVault": pool_vault,
                                    "relay": guard.relayer_relay_addr,
                                },
                                "swapsSupported": false,
                                "relayerAddress": relayer_eoa,
                                "assets": [
                                    {"address": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE", "ticker": "ETH", "fixedFeeAmount": "21000"},
                                    {"address": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", "ticker": "USDC", "fixedFeeAmount": "21000"}
                                ]
                            }]
                        })
                        .to_string(),
                    )
                } else if path == "/v1/quote" {
                    let guard = st.lock().unwrap();
                    if guard.relayer_outage {
                        (
                            "HTTP/1.1 503 Service Unavailable",
                            r#"{"error":"relayer unavailable"}"#.to_owned(),
                        )
                    } else {
                        (
                            "HTTP/1.1 200 OK",
                            json!({
                                "feeRaw": "21000",
                                "processor": guard.relayer_relay_addr,
                            })
                            .to_string(),
                        )
                    }
                } else if path == "/v1/relay" {
                    let req: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                    let mut guard = st.lock().unwrap();
                    guard.relay_submit_count += 1;
                    if let Some(mark_spent_before_drop) = guard.relayer_timeout_mode {
                        if mark_spent_before_drop && let Some(nfs) = req["nullifiers"].as_array() {
                            for nf in nfs {
                                if let Some(s) = nf.as_str() {
                                    guard.spent_nullifiers.insert(s.to_owned());
                                }
                            }
                        }
                        // Simulate hung/dropped relayer TCP socket post-submission!
                        drop(stream);
                        return;
                    }
                    if let Some(nfs) = req["nullifiers"].as_array() {
                        for nf in nfs {
                            if let Some(s) = nf.as_str() {
                                guard.spent_nullifiers.insert(s.to_owned());
                            }
                        }
                    }
                    (
                        "HTTP/1.1 200 OK",
                        json!({
                            "txHash": format!("0x{:064x}", 0xaa00_0000u64 + guard.relay_submit_count as u64)
                        })
                        .to_string(),
                    )
                } else {
                    ("HTTP/1.1 404 Not Found", "{}".to_owned())
                };

                let reply = format!(
                    "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            });
        }
    });
    port
}

fn seed_matching_verifier_bytecode() -> String {
    // Wait: our Sepolia manifest pins `SEPOLIA_DEPOSIT_VERIFIER_CODEHASH`.
    // In Test 1 we check the REAL live Sepolia contract bytecode; in Test 2/3 we verify
    // the exact mismatch & match paths via `sepolia.deposit_verifier_codehash` using a
    // synthetic helper ONLY when running against live Sepolia vs emulator.
    // Because we can't invert keccak256, Test 2/3 compute the emulator's real `eth_getCode`
    // response from the REAL Sepolia `depositVerifier` bytecode or check live!
    // Wait: let's check if we should fetch or pass the real verifier bytecode? No — even better,
    // we can fetch the live Sepolia `depositVerifier` bytecode once or test codehash mismatch directly!
    "0x6000".to_owned()
}

/// Fetches the live Sepolia `depositVerifier` runtime bytecode once (used by local emulator
/// so `keccak256(eth_getCode)` equals `SEPOLIA_DEPOSIT_VERIFIER_CODEHASH` verbatim!).
async fn fetch_live_sepolia_verifier_bytecode(proxy_port: u16) -> String {
    let sepolia = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == 11_155_111)
        .unwrap();
    let mut policy = BrokerPolicy::new(Duration::from_secs(20));
    policy
        .allow_url(
            BrokerRole::PpRpc,
            "https://ethereum-sepolia-rpc.publicnode.com",
        )
        .unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);
    // SAFETY: tests run with `--test-threads=1`.
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_getCode",
        "params": [sepolia.deposit_verifier, "latest"]
    });
    let resp = broker
        .execute(&cloak_wallet::privacy_pools::BrokerHttpRequest {
            role: BrokerRole::PpRpc,
            op_id: "fetch-verifier-code".to_owned(),
            method: "POST".to_owned(),
            url: "https://ethereum-sepolia-rpc.publicnode.com".to_owned(),
            headers: BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]),
            body_base64: Some(
                // Minimal standard base64 via JSON string bytes
                base64_encode_test(body.to_string().as_bytes()),
            ),
        })
        .await
        .unwrap();
    let raw = base64_decode_test(&resp.body_base64);
    let parsed: Value = serde_json::from_slice(&raw).unwrap();
    let code = parsed["result"].as_str().unwrap().to_owned();
    assert!(code.starts_with("0x") && code.len() > 200);
    let bytes = hex::decode(code.trim_start_matches("0x")).unwrap();
    let hash = format!("0x{}", hex::encode(keccak256(&bytes)));
    assert_eq!(hash, sepolia.deposit_verifier_codehash);
    code
}

fn base64_encode_test(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b2 & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode_test(input: &str) -> Vec<u8> {
    fn val(b: u8) -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0]);
        let b = val(chunk[1]);
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]);
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]);
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    out
}

#[tokio::test]
async fn phase1_priority1_live_sepolia_groth16_deposit_proof_asp_and_relayer() {
    let node = find_node_bin();
    let script = worker_script_path();
    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    // SAFETY: tests run single-threaded (`--test-threads=1`).
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    let sepolia = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == 11_155_111)
        .unwrap();

    // Configure hardened broker pointing at LIVE Sepolia RPC, ASP, Staging Relayer, and IPFS gateway.
    let mut policy = BrokerPolicy::new(Duration::from_secs(60));
    policy
        .allow_url(
            BrokerRole::PpRpc,
            "https://ethereum-sepolia-rpc.publicnode.com",
        )
        .unwrap();
    policy
        .allow_url(BrokerRole::PpAsp, sepolia.asp_base_url)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud")
        .unwrap();
    let broker = PrivacyPoolsBroker::new(policy);

    let work_dir = temp_dir("live-sepolia");
    // Use shared user cache dir if already populated so repeated test runs don't re-download!
    let cache_dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/cloak-ppv2-verified-cache"))
        .unwrap_or_else(|| work_dir.join("artifacts"));
    let artifact_cache = VerifiedArtifactCache::new(
        cache_dir,
        vec!["https://gateway.pinata.cloud/ipfs".to_owned()],
    )
    .unwrap();
    let vault_secret_key = [0x11u8; 32];
    let vault_store =
        PrivacyPoolsVaultStore::new(&work_dir.join("vault"), 11_155_111, &vault_secret_key)
            .unwrap();

    let mut backend = SandboxedPrivacyPoolsBackend::new(
        SandboxedBackendConfig {
            chain_id: 11_155_111,
            rpc_url: "https://ethereum-sepolia-rpc.publicnode.com".to_owned(),
            asp_base_url: sepolia.asp_base_url.to_owned(),
            relayer_base_url: sepolia.relayer_base_url.to_owned(),
            node_bin: node,
            worker_script: script,
            stderr_log: work_dir.join("worker.stderr.log"),
            require_finalized_block: true,
            quote_ttl_seconds: 120,
        },
        broker,
        artifact_cache,
        vault_store,
    )
    .unwrap();

    // 1. Live Sepolia capabilities_and_sync:
    //    - Verifies live Sepolia depositVerifier codehash (`0xe658d2e9...`)
    //    - Reads live Sepolia `finalized` block
    //    - Cross-checks live staging relayer `/v1/details`
    //    - Syncs 33k+ bulk ASP leaves from `api-dev.0xbow.io` and verifies locally
    //      reconstructed Poseidon LeanIMT root == live on-chain `ASPRegistry.latestASPRoot()`!
    let sync = backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "live-sepolia-sync".to_owned(),
            from_block: None,
        })
        .await
        .unwrap();
    assert_eq!(sync.chain_id, 11_155_111);
    assert!(sync.synced_block > 10_994_884);
    assert!(sync.asp_root_verified_on_chain);
    assert!(sync.bulk_sync_only);
    assert!(!sync.on_chain_asp_root.is_empty());

    // 2. Pre-warm Sepolia `deposit` circuit into Cloak's read-only `0o400` local cache
    //    and generate a REAL Groth16 `deposit` proof inside Seatbelt `(deny network*)(deny file-write*)`!
    let cached = backend
        .prewarm_circuit("deposit", "live-sepolia-prewarm")
        .await
        .unwrap();
    assert_eq!(cached.ceremony_tier, CeremonyTier::SepoliaStaging);
    assert!(cached.proving_key_path.is_file());
    let zkey_mode = std::fs::metadata(&cached.proving_key_path).unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        zkey_mode.permissions().mode() & 0o777,
        0o400,
        "cached .zkey must be read-only (0o400)"
    );

    let witness = json!({
        "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        "value": "0xde0b6b3a7640000",
        "context": "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "depositSecret": "0x00fedcba9876543210fedcba9876543210fedcba9876543210fedcba98765432",
    });
    let proof_out = backend
        .prove_deposit_from_cache(witness, true, "live-sepolia-prove-deposit")
        .await
        .unwrap();
    assert_eq!(
        proof_out["localVerified"], true,
        "local Groth16 deposit verification must succeed"
    );
    assert_eq!(
        proof_out["onChainVerified"], true,
        "LIVE Sepolia depositVerifier (0x6b780f56...) MUST return true for Sepolia 1.0.0 ceremony proof!"
    );

    // 3. Prove tampered read-only cache file fails closed BEFORE touching worker prover!
    let tamper_dir = temp_dir("tampered-cache");
    let tamper_cache = VerifiedArtifactCache::new(tamper_dir.clone(), vec![]).unwrap();
    let pin = pinned_circuit_artifacts(CeremonyTier::SepoliaStaging)
        .iter()
        .find(|p| p.circuit == "deposit")
        .unwrap();
    let bad_dir = tamper_dir
        .join(CeremonyTier::SepoliaStaging.as_dir_name())
        .join("deposit");
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(bad_dir.join("deposit.wasm"), b"CORRUPTED-CACHE-BYTES").unwrap();
    let mut dummy_broker = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(2)));
    let tamper_err = tamper_cache
        .ensure_circuit(
            CeremonyTier::SepoliaStaging,
            "deposit",
            "tamper-check",
            &mut dummy_broker,
        )
        .await
        .unwrap_err();
    assert_eq!(tamper_err.place, "pp artifact cache_tampered");
    assert_ne!(
        hex::encode(Sha256::digest(b"CORRUPTED-CACHE-BYTES")),
        pin.wasm_sha256
    );

    // Confirm every live Sepolia call routed through `HTTPS_PROXY` with distinct IsolateSOCKSAuth tags!
    let tags = proxy_auths.lock().unwrap();
    assert!(
        tags.len() >= 4,
        "expected >= 4 proxied live Sepolia requests, got {}",
        tags.len()
    );

    unsafe {
        std::env::remove_var("HTTPS_PROXY");
    }
    let _ = std::fs::remove_dir_all(work_dir);
    let _ = std::fs::remove_dir_all(tamper_dir);
}

#[tokio::test]
async fn phase1_sepolia_full_lifecycle_asp_pending_transfer_withdraw_restore_ragequit() {
    let node = find_node_bin();
    let script = worker_script_path();
    let (proxy_port, _) = spawn_connect_proxy();
    let live_verifier_bytecode = fetch_live_sepolia_verifier_bytecode(proxy_port).await;
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
    }

    let sepolia = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == 11_155_111)
        .unwrap();

    let initial_leaves = vec!["111".to_owned(), "222".to_owned()];
    let initial_root = compute_poseidon_lean_imt_root(&node, &["111", "222"]);

    let emu_state = Arc::new(Mutex::new(EmulatorState {
        verifier_bytecode_hex: live_verifier_bytecode,
        finalized_block_hex: Some("0xb2f3f0".to_owned()),
        asp_leaves: initial_leaves,
        asp_root_decimal: initial_root,
        relayer_relay_addr: sepolia.privacy_pool_relay.to_owned(),
        relayer_outage: false,
        relayer_timeout_mode: None,
        spent_nullifiers: BTreeSet::new(),
        rpc_send_count: 0,
        relay_submit_count: 0,
    }));
    let emu_port = spawn_sepolia_emulator(Arc::clone(&emu_state));
    let base_url = format!("http://127.0.0.1:{emu_port}");

    let make_backend = |vault_dir: &Path, log_name: &str| {
        let mut policy = BrokerPolicy::new(Duration::from_secs(10));
        policy.allow_loopback_http_for_tests = true;
        for role in [
            BrokerRole::PpRpc,
            BrokerRole::PpAsp,
            BrokerRole::PpRelayer,
            BrokerRole::PpArtifact,
        ] {
            policy.allow_url(role, &base_url).unwrap();
        }
        let broker = PrivacyPoolsBroker::new(policy);
        let cache = VerifiedArtifactCache::new(vault_dir.join("cache"), vec![]).unwrap();
        let vault_secret_key = [0x22u8; 32];
        let store =
            PrivacyPoolsVaultStore::new(&vault_dir.join("vault"), 11_155_111, &vault_secret_key)
                .unwrap();
        SandboxedPrivacyPoolsBackend::new(
            SandboxedBackendConfig {
                chain_id: 11_155_111,
                rpc_url: format!("{base_url}/rpc"),
                asp_base_url: base_url.clone(),
                relayer_base_url: base_url.clone(),
                node_bin: node.clone(),
                worker_script: script.clone(),
                stderr_log: vault_dir.join(log_name),
                require_finalized_block: true,
                quote_ttl_seconds: 120,
            },
            broker,
            cache,
            store,
        )
        .unwrap()
    };

    let work_dir = temp_dir("lifecycle");
    let mut backend = make_backend(&work_dir, "worker-1.stderr.log");
    backend.set_clock_override(Some(1_765_000_000));

    // 1. Account unlock via deterministic EIP-712 signature (seed never enters JS).
    let signer: PrivateKeySigner =
        "0x22334455667788990011aabbccddeeff22334455667788990011aabbccddeeff"
            .parse()
            .unwrap();
    let signer_addr = signer.address().to_checksum(None);
    let address_hash = keccak256(signer.address().as_slice());
    let salt = keccak256(b"TODO-privacy-pools-v2");
    let purpose = "This signature is used to deterministically derive application-specific secrets from your master seed. It is not a transaction and will not cost any gas.";
    let sig = signer
        .sign_hash_sync(&eip712_secret_derivation_hash(purpose, address_hash, salt))
        .unwrap();
    let sig_hex = format!("0x{}", hex::encode(sig.as_bytes()));
    let addr_hash_hex = format!("0x{}", hex::encode(address_hash.as_slice()));
    backend
        .unlock_account(&sig_hex, &signer_addr, &addr_hash_hex, "0x0")
        .await
        .unwrap();

    // 2. Initial sync.
    let sync1 = backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-1".to_owned(),
            from_block: None,
        })
        .await
        .unwrap();
    assert!(sync1.asp_root_verified_on_chain);
    assert_eq!(backend.balances_for_asset("USDC"), (0, 0));

    // 3. Deposit 100 USDC -> enters `AspScreeningPending` (NEVER immediately spendable!).
    let dep_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "dep-100".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::Deposit,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "100".to_owned(),
            recipient: None,
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    assert!(
        dep_plan
            .privacy_impact_summary
            .contains("ASP Screening Pending")
    );
    let dep_auth = backend
        .authorize(
            &dep_plan,
            &HostAuthorization {
                op_id: "dep-100".to_owned(),
                approved_plan_sha256: dep_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    let dep_sub = backend.prove_and_submit(&dep_auth).await.unwrap();
    assert_eq!(dep_sub.status, "asp_screening_pending");
    assert!(dep_sub.persisted_recovery_row);
    assert_eq!(backend.balances_for_asset("USDC"), (0, 100_000_000));

    // 4. Attempting to transfer while still in `AspScreeningPending` MUST fail closed!
    let early_err = backend
        .prepare(&PrepareOperationRequest {
            op_id: "xfer-too-early".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::PrivateTransfer,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "40".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000beef".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap_err();
    assert_eq!(early_err.place, "pp note asp_pending");

    // 5. ASP approves the deposit label in the bulk association set + updates on-chain root!
    let note_label = backend.vault_state().notes[0].label.clone();
    {
        let mut g = emu_state.lock().unwrap();
        g.asp_leaves.push(note_label.clone());
        let refs: Vec<&str> = g.asp_leaves.iter().map(String::as_str).collect();
        g.asp_root_decimal = compute_poseidon_lean_imt_root(&node, &refs);
    }
    backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-approved".to_owned(),
            from_block: None,
        })
        .await
        .unwrap();
    assert_eq!(backend.balances_for_asset("USDC"), (100_000_000, 0));
    assert_eq!(
        backend.vault_state().notes[0].status,
        PrivacyPoolsNoteStatus::AspApprovedSpendable
    );

    // 6. Private transfer 40 USDC -> leaves 60 USDC spendable change!
    let xfer_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "xfer-40".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::PrivateTransfer,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "40".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000beef".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let xfer_auth = backend
        .authorize(
            &xfer_plan,
            &HostAuthorization {
                op_id: "xfer-40".to_owned(),
                approved_plan_sha256: xfer_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    let xfer_sub = backend.prove_and_submit(&xfer_auth).await.unwrap();
    assert_eq!(xfer_sub.status, "submitted");
    // Exact post-fee change: 100.000000 - 40.000000 - 0.021000 relayer fee = 59.979000 USDC!
    assert_eq!(backend.balances_for_asset("USDC"), (59_979_000, 0));

    // Attempting to withdraw 59.979 USDC without leaving room for the 0.021 USDC relay fee MUST fail closed!
    let over_fee_err = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-over-fee".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "59.979".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap_err();
    assert_eq!(over_fee_err.place, "pp insufficient_balance");

    // 7. Relayed withdrawal of remaining 59.958 USDC (+ 0.021 USDC relay fee = 59.979 USDC) -> balance drops to 0!
    let wd_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-59-958".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "59.958".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let wd_auth = backend
        .authorize(
            &wd_plan,
            &HostAuthorization {
                op_id: "wd-59-958".to_owned(),
                approved_plan_sha256: wd_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    let wd_sub = backend.prove_and_submit(&wd_auth).await.unwrap();
    assert_eq!(wd_sub.status, "submitted");
    assert_eq!(backend.balances_for_asset("USDC"), (0, 0));

    // 8. Second deposit (25 USDC, stays `AspScreeningPending`) -> CSW2 audit + export + cold restart + tamper check + explicit Ragequit!
    let dep2_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "dep-25".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::Deposit,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "25".to_owned(),
            recipient: None,
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let dep2_auth = backend
        .authorize(
            &dep2_plan,
            &HostAuthorization {
                op_id: "dep-25".to_owned(),
                approved_plan_sha256: dep2_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    backend.prove_and_submit(&dep2_auth).await.unwrap();
    assert_eq!(backend.balances_for_asset("USDC"), (0, 25_000_000));

    let (storage_ok, perms, opaque_ok) = backend.vault_store().audit_storage();
    assert!(storage_ok, "CSW2 vault must be 0o600 AEAD with 0o700 dir");
    assert_eq!(perms, "0600");
    assert!(opaque_ok, "CSW2 filename must be opaque HMAC tag");

    let exported = backend
        .export_and_restore(&VaultBackupRequest {
            mode: "export".to_owned(),
            encrypted_csw2_blob_base64: None,
        })
        .await
        .unwrap();
    let blob_b64 = exported.encrypted_csw2_blob_base64.unwrap();
    drop(backend);

    // Cold restart into a fresh directory + fresh sandboxed worker!
    let restore_dir = temp_dir("cold-restore");
    let mut backend2 = make_backend(&restore_dir, "worker-2.stderr.log");
    backend2.set_clock_override(Some(1_765_000_050));

    // Tampered CSW2 blob MUST fail closed with `Code::StateUnreadable`!
    let mut bad_bytes = base64_decode_test(&blob_b64);
    let last = bad_bytes.len() - 1;
    bad_bytes[last] ^= 0xff;
    let tamper_res = backend2
        .export_and_restore(&VaultBackupRequest {
            mode: "restore".to_owned(),
            encrypted_csw2_blob_base64: Some(base64_encode_test(&bad_bytes)),
        })
        .await
        .unwrap_err();
    assert!(matches!(tamper_res.code, Code::StateUnreadable));

    // Valid CSW2 blob restores exact pending & spent notes!
    let restored = backend2
        .export_and_restore(&VaultBackupRequest {
            mode: "restore".to_owned(),
            encrypted_csw2_blob_base64: Some(blob_b64),
        })
        .await
        .unwrap();
    assert_eq!(restored.restored_note_count, 3);
    assert_eq!(backend2.balances_for_asset("USDC"), (0, 25_000_000));

    // Explicit user-initiated `RagequitPublicExit` exits the unapproved pending note with explicit privacy-loss warning!
    let rq_plan = backend2
        .prepare(&PrepareOperationRequest {
            op_id: "ragequit-25".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RagequitPublicExit,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "25".to_owned(),
            recipient: None,
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    assert!(
        rq_plan
            .privacy_impact_summary
            .contains("PUBLIC EXIT WARNING")
    );
    let rq_auth = backend2
        .authorize(
            &rq_plan,
            &HostAuthorization {
                op_id: "ragequit-25".to_owned(),
                approved_plan_sha256: rq_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    let rq_sub = backend2.prove_and_submit(&rq_auth).await.unwrap();
    assert_eq!(rq_sub.status, "ragequit_public_exit_submitted");
    assert_eq!(backend2.balances_for_asset("USDC"), (0, 0));

    // Zero leaked secrets in stderr logs!
    let sig_body = sig_hex.trim_start_matches("0x");
    for log_path in [
        work_dir.join("worker-1.stderr.log"),
        restore_dir.join("worker-2.stderr.log"),
    ] {
        let log = std::fs::read_to_string(log_path).unwrap_or_default();
        assert!(!log.contains(sig_body), "signature leaked in worker stderr");
    }

    let _ = std::fs::remove_dir_all(work_dir);
    let _ = std::fs::remove_dir_all(restore_dir);
}

#[tokio::test]
async fn phase1_mandatory_failure_modes_quote_expiry_asp_drift_timeout_crash_outage() {
    let node = find_node_bin();
    let script = worker_script_path();
    let (proxy_port, _) = spawn_connect_proxy();
    let live_verifier_bytecode = fetch_live_sepolia_verifier_bytecode(proxy_port).await;
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
    }

    let sepolia = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == 11_155_111)
        .unwrap();

    let init_root = compute_poseidon_lean_imt_root(&node, &["500", "501"]);
    let emu_state = Arc::new(Mutex::new(EmulatorState {
        verifier_bytecode_hex: live_verifier_bytecode.clone(),
        finalized_block_hex: Some("0xb2f3f0".to_owned()),
        asp_leaves: vec!["500".to_owned(), "501".to_owned()],
        asp_root_decimal: init_root,
        relayer_relay_addr: sepolia.privacy_pool_relay.to_owned(),
        relayer_outage: false,
        relayer_timeout_mode: None,
        spent_nullifiers: BTreeSet::new(),
        rpc_send_count: 0,
        relay_submit_count: 0,
    }));
    let emu_port = spawn_sepolia_emulator(Arc::clone(&emu_state));
    let base_url = format!("http://127.0.0.1:{emu_port}");

    let work_dir = temp_dir("failure-modes");
    let mut policy = BrokerPolicy::new(Duration::from_secs(10));
    policy.allow_loopback_http_for_tests = true;
    for role in [
        BrokerRole::PpRpc,
        BrokerRole::PpAsp,
        BrokerRole::PpRelayer,
        BrokerRole::PpArtifact,
    ] {
        policy.allow_url(role, &base_url).unwrap();
    }
    let broker = PrivacyPoolsBroker::new(policy);
    let cache = VerifiedArtifactCache::new(work_dir.join("cache"), vec![]).unwrap();
    let vault_secret_key = [0x33u8; 32];
    let store = PrivacyPoolsVaultStore::new(&work_dir.join("vault"), 11_155_111, &vault_secret_key)
        .unwrap();
    let mut backend = SandboxedPrivacyPoolsBackend::new(
        SandboxedBackendConfig {
            chain_id: 11_155_111,
            rpc_url: format!("{base_url}/rpc"),
            asp_base_url: base_url.clone(),
            relayer_base_url: base_url.clone(),
            node_bin: node.clone(),
            worker_script: script,
            stderr_log: work_dir.join("worker.stderr.log"),
            require_finalized_block: true,
            quote_ttl_seconds: 30,
        },
        broker,
        cache,
        store,
    )
    .unwrap();
    backend.set_clock_override(Some(1_765_100_000));

    // Unlock account.
    let signer: PrivateKeySigner =
        "0x33445566778899001122aabbccddeeff33445566778899001122aabbccddeeff"
            .parse()
            .unwrap();
    let signer_addr = signer.address().to_checksum(None);
    let address_hash = keccak256(signer.address().as_slice());
    let salt = keccak256(b"TODO-privacy-pools-v2");
    let purpose = "This signature is used to deterministically derive application-specific secrets from your master seed. It is not a transaction and will not cost any gas.";
    let sig = signer
        .sign_hash_sync(&eip712_secret_derivation_hash(purpose, address_hash, salt))
        .unwrap();
    backend
        .unlock_account(
            &format!("0x{}", hex::encode(sig.as_bytes())),
            &signer_addr,
            &format!("0x{}", hex::encode(address_hash.as_slice())),
            "0x0",
        )
        .await
        .unwrap();

    // Failure Mode A: Verifier codehash mismatch fails closed!
    emu_state.lock().unwrap().verifier_bytecode_hex = seed_matching_verifier_bytecode();
    let err = backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-bad-verifier".to_owned(),
            from_block: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp verifier codehash_mismatch");
    emu_state.lock().unwrap().verifier_bytecode_hex = live_verifier_bytecode;

    // Failure Mode B: RPC finality unavailable fails closed!
    emu_state.lock().unwrap().finalized_block_hex = None;
    let err = backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-no-finality".to_owned(),
            from_block: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp rpc finality_unavailable");
    emu_state.lock().unwrap().finalized_block_hex = Some("0xb2f3f0".to_owned());

    // Failure Mode C: Relayer processor mismatch in `/v1/details` fails closed!
    emu_state.lock().unwrap().relayer_relay_addr =
        "0x000000000000000000000000000000000000dead".to_owned();
    let err = backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-bad-relayer".to_owned(),
            from_block: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp relayer processor_mismatch");
    emu_state.lock().unwrap().relayer_relay_addr = sepolia.privacy_pool_relay.to_owned();

    // Clean sync + deposit + ASP approve two notes (50 USDC each) so we can test spend failure modes!
    backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-clean".to_owned(),
            from_block: None,
        })
        .await
        .unwrap();

    // Failure Mode D: Un-prewarmed prepare MUST fail closed!
    let err = backend
        .prepare(&PrepareOperationRequest {
            op_id: "dep-unwarm".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::Deposit,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: None,
            artifacts_prewarmed: false,
            state_synced: true,
        })
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp prepare prewarm_required");

    for op_id in ["dep-a", "dep-b"] {
        let p = backend
            .prepare(&PrepareOperationRequest {
                op_id: op_id.to_owned(),
                chain_id: 11_155_111,
                kind: PrivacyPoolsOpKind::Deposit,
                asset_symbol: "USDC".to_owned(),
                amount_decimal: "50".to_owned(),
                recipient: None,
                artifacts_prewarmed: true,
                state_synced: true,
            })
            .await
            .unwrap();
        let a = backend
            .authorize(
                &p,
                &HostAuthorization {
                    op_id: op_id.to_owned(),
                    approved_plan_sha256: p.plan_sha256.clone(),
                    owner_authenticated: true,
                    custody_model:
                        CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
                },
            )
            .await
            .unwrap();
        backend.prove_and_submit(&a).await.unwrap();
    }
    {
        let mut g = emu_state.lock().unwrap();
        for note in &backend.vault_state().notes {
            g.asp_leaves.push(note.label.clone());
        }
        let refs: Vec<&str> = g.asp_leaves.iter().map(String::as_str).collect();
        g.asp_root_decimal = compute_poseidon_lean_imt_root(&node, &refs);
    }
    backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-approve-ab".to_owned(),
            from_block: None,
        })
        .await
        .unwrap();
    assert_eq!(backend.balances_for_asset("USDC"), (100_000_000, 0));

    // Failure Mode E: Relayer outage -> fails closed with ZERO silent fallback to self-relay EOA or public Ragequit!
    let rpc_sends_before = emu_state.lock().unwrap().rpc_send_count;
    emu_state.lock().unwrap().relayer_outage = true;
    let err = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-outage".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp relayer unavailable");
    assert_eq!(
        emu_state.lock().unwrap().rpc_send_count,
        rpc_sends_before,
        "relayer outage MUST NOT silently self-relay or trigger public Ragequit"
    );
    emu_state.lock().unwrap().relayer_outage = false;

    // Failure Mode F: Quote expires during proving -> fails closed cleanly before submit!
    let exp_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-expire".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let exp_auth = backend
        .authorize(
            &exp_plan,
            &HostAuthorization {
                op_id: "wd-expire".to_owned(),
                approved_plan_sha256: exp_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    // Advance clock past quote_ttl_seconds (30s) to simulate expiry during proving!
    backend.set_clock_override(Some(1_765_100_040));
    let err = backend.prove_and_submit(&exp_auth).await.unwrap_err();
    assert_eq!(err.place, "pp quote expired_during_proving");

    // Failure Mode G: ASP root drifts mid-preparation -> fails closed before submit!
    let drift_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-asp-drift".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let drift_auth = backend
        .authorize(
            &drift_plan,
            &HostAuthorization {
                op_id: "wd-asp-drift".to_owned(),
                approved_plan_sha256: drift_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    {
        let mut g = emu_state.lock().unwrap();
        g.asp_leaves.push("999999".to_owned());
        let refs: Vec<&str> = g.asp_leaves.iter().map(String::as_str).collect();
        g.asp_root_decimal = compute_poseidon_lean_imt_root(&node, &refs);
    }
    let err = backend.prove_and_submit(&drift_auth).await.unwrap_err();
    assert_eq!(err.place, "pp asp root_changed_mid_prep");

    // Re-sync after ASP drift so state is fresh.
    backend
        .capabilities_and_sync(&CapabilitiesSyncRequest {
            chain_id: 11_155_111,
            op_id: "sync-post-drift".to_owned(),
            from_block: None,
        })
        .await
        .unwrap();

    // Failure Mode H: Relayer times out post-submission AFTER nullifier landed on-chain
    // + Worker crashes mid-flight -> `reconcile()` respawns worker, loads persisted `CSW2`
    // recovery row, queries `PoolVault.spentNullifiers(nf)`, and blocks double-spend!
    emu_state.lock().unwrap().relayer_timeout_mode = Some(true);
    let timeout_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-timeout-spent".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let timeout_auth = backend
        .authorize(
            &timeout_plan,
            &HostAuthorization {
                op_id: "wd-timeout-spent".to_owned(),
                approved_plan_sha256: timeout_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    let err = backend.prove_and_submit(&timeout_auth).await.unwrap_err();
    assert_eq!(err.place, "pp relayer submit_ambiguous");

    // Simulate abrupt worker crash right after timeout!
    backend.simulate_worker_crash();

    // Reconcile reloads persisted `CSW2` recovery row, respawns worker, queries `PoolVault.spentNullifiers(nf)`:
    let rec_spent = backend.reconcile("wd-timeout-spent").await.unwrap();
    assert!(rec_spent.on_chain_nullifier_spent);
    assert!(
        !rec_spent.safe_to_retry,
        "spent nullifier MUST forbid retry (zero double-spend)"
    );
    assert_eq!(rec_spent.status, "confirmed_on_chain");
    // C10 regression: pre-computed shielded change note (50_000_000 - 49_900_000 - 21_000 = 79_000)
    // MUST survive abrupt worker crash & relayer timeout!
    let (spendable_after_crash, _) = backend.balances_for_asset("USDC");
    assert_eq!(
        spendable_after_crash, 50_079_000,
        "confirmed spend after worker crash must recover exact pre-computed change note (79_000) into spendable balance"
    );

    // Host re-unlocks volatile keys in the respawned worker before initiating new spends.
    backend
        .unlock_account(
            &format!("0x{}", hex::encode(sig.as_bytes())),
            &signer_addr,
            &format!("0x{}", hex::encode(address_hash.as_slice())),
            "0x0",
        )
        .await
        .unwrap();

    // Failure Mode I: Relayer times out BEFORE nullifier landed on-chain -> `reconcile()`
    // reports `on_chain_nullifier_spent == false, safe_to_retry == true`, AND unlocks the
    // `InFlight` input note back to `AspApprovedSpendable` so a retry actually succeeds!
    emu_state.lock().unwrap().relayer_timeout_mode = Some(false);
    let timeout_unspent_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-timeout-unspent".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .unwrap();
    let timeout_unspent_auth = backend
        .authorize(
            &timeout_unspent_plan,
            &HostAuthorization {
                op_id: "wd-timeout-unspent".to_owned(),
                approved_plan_sha256: timeout_unspent_plan.plan_sha256.clone(),
                owner_authenticated: true,
                custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
            },
        )
        .await
        .unwrap();
    let err = backend
        .prove_and_submit(&timeout_unspent_auth)
        .await
        .unwrap_err();
    assert_eq!(err.place, "pp relayer submit_ambiguous");

    let rec_unspent = backend.reconcile("wd-timeout-unspent").await.unwrap();
    assert!(!rec_unspent.on_chain_nullifier_spent);
    assert!(rec_unspent.safe_to_retry);
    assert_eq!(rec_unspent.status, "not_spent_on_chain");
    let (unlocked_balance, _) = backend.balances_for_asset("USDC");
    assert_eq!(
        unlocked_balance, spendable_after_crash,
        "reconcile(not_spent_on_chain) must restore InFlight notes to AspApprovedSpendable"
    );
    // Retrying prepare() after safe_to_retry == true MUST succeed instead of failing with insufficient_balance!
    let retry_plan = backend
        .prepare(&PrepareOperationRequest {
            op_id: "wd-timeout-unspent-retry".to_owned(),
            chain_id: 11_155_111,
            kind: PrivacyPoolsOpKind::RelayedWithdraw,
            asset_symbol: "USDC".to_owned(),
            amount_decimal: "49.9".to_owned(),
            recipient: Some("0x000000000000000000000000000000000000cafe".to_owned()),
            artifacts_prewarmed: true,
            state_synced: true,
        })
        .await
        .expect("retry prepare after not_spent_on_chain reconciliation must succeed");
    assert_eq!(retry_plan.op_id, "wd-timeout-unspent-retry");

    let _ = std::fs::remove_dir_all(work_dir);
}
