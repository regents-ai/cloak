//! LIVE PUBLIC TESTNET END-TO-END PROOFS (`#[ignore]` — opt-in via key env vars).
//!
//! Never runs during default `cargo test`; requires explicit local `0o600` test key files via:
//! - `CLOAK_LIVE_SEPOLIA_KEY_FILE` (Gate 1: Live Public Sepolia `11155111`)
//! - `CLOAK_LIVE_DAISUGI_KEY_FILE` (Live Public Daisugi `devnet-0` `701563864`)
//!
//! Zero personal paths or private keys exist in source code. Every RPC/ASP/Relayer/IPFS
//! request routes strictly through Cloak's shared Rust `PrivacyPoolsBroker` (`HTTPS_PROXY`).

use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::{
    consensus::{SignableTransaction, TxEip1559, TxEnvelope},
    eips::eip2718::Encodable2718,
    primitives::{B256, Bytes, TxKind, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_wallet::{
    privacy_pools::{
        BrokerHttpRequest, BrokerPolicy, BrokerRole, CeremonyTier, PrivacyPoolsBroker,
        SandboxedPrivacyPoolsWorker, VerifiedArtifactCache, frozen_chain_manifests,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteRecord, PrivacyPoolsNoteStatus, PrivacyPoolsVaultState,
        PrivacyPoolsVaultStore,
    },
    privacy_pools_tx::{BuildSignedTxRequest, build_and_sign_eip1559_tx},
};
use serde_json::{Value, json};

const SEPOLIA_PUBLIC_RPC: &str = "https://ethereum-sepolia-rpc.publicnode.com";
#[cfg(feature = "lean-pcs-experimental")]
const DAISUGI_PUBLIC_RPC: &str = "https://rpc.daisugi-devnet-0.ethpandaops.io";

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for c in input.chunks(3) {
        let b0 = u32::from(c[0]);
        let b1 = if c.len() > 1 { u32::from(c[1]) } else { 0 };
        let b2 = if c.len() > 2 { u32::from(c[2]) } else { 0 };
        let t = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((t >> 18) & 0x3F) as usize] as char);
        out.push(B64[((t >> 12) & 0x3F) as usize] as char);
        out.push(if c.len() > 1 {
            B64[((t >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            B64[(t & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn b64_decode(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for c in clean.chunks_exact(4) {
        let mut v = [0u8; 4];
        let mut pad = 0usize;
        for (i, &ch) in c.iter().enumerate() {
            if ch == b'=' {
                pad += 1;
            } else {
                v[i] = match ch {
                    b'A'..=b'Z' => ch - b'A',
                    b'a'..=b'z' => ch - b'a' + 26,
                    b'0'..=b'9' => ch - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
            }
        }
        let t = (u32::from(v[0]) << 18)
            | (u32::from(v[1]) << 12)
            | (u32::from(v[2]) << 6)
            | u32::from(v[3]);
        out.push(((t >> 16) & 0xFF) as u8);
        if pad < 2 {
            out.push(((t >> 8) & 0xFF) as u8);
        }
        if pad < 1 {
            out.push((t & 0xFF) as u8);
        }
    }
    Some(out)
}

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
                let _ = client.set_read_timeout(Some(Duration::from_secs(45)));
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

async fn broker_rpc_raw(
    broker: &mut PrivacyPoolsBroker,
    rpc_url: &str,
    op_id: &str,
    method: &str,
    params: Value,
) -> Value {
    let payload = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    }))
    .unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("content-type".to_owned(), "application/json".to_owned());
    let resp = match broker
        .execute(&BrokerHttpRequest {
            role: BrokerRole::PpRpc,
            op_id: op_id.to_owned(),
            method: "POST".to_owned(),
            url: rpc_url.to_owned(),
            headers,
            body_base64: Some(b64_encode(&payload)),
        })
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let last_trace = broker.trace().last().cloned();
            panic!(
                "broker RPC call failed on method={method} op_id={op_id}: {e:?}, last_trace={last_trace:?}"
            );
        }
    };
    assert_eq!(resp.status, 200, "unexpected HTTP status on {method}");
    let body = b64_decode(&resp.body_base64).expect("base64 decode");
    serde_json::from_slice(&body).expect("json decode")
}

async fn broker_rpc(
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

async fn wait_for_live_receipt(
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

fn load_signer_from_env(var_name: &str) -> PrivateKeySigner {
    let path = std::env::var(var_name)
        .unwrap_or_else(|_| panic!("{var_name} must point to a 0o600 local key JSON file"));
    let raw = fs::read_to_string(&path).expect("read key file");
    let v: Value = serde_json::from_str(&raw).expect("parse key json");
    let pk_hex = v["private_key"].as_str().expect("private_key field");
    pk_hex.parse().expect("valid secp256k1 private key")
}

fn find_bin(name: &str, extra_rel: Option<&str>) -> PathBuf {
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

fn worker_script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/src/worker.mjs")
        .canonicalize()
        .expect("worker.mjs must exist")
}

fn parse_u256_hex(hex_str: &str) -> U256 {
    let trimmed = hex_str.trim().trim_start_matches("0x");
    if trimmed.is_empty() {
        return U256::ZERO;
    }
    U256::from_str_radix(trimmed, 16).unwrap()
}

fn parse_u64_hex(hex_str: &str) -> u64 {
    let trimmed = hex_str.trim().trim_start_matches("0x");
    if trimmed.is_empty() {
        return 0;
    }
    u64::from_str_radix(trimmed, 16).unwrap()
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

#[allow(dead_code, clippy::too_many_arguments)]
fn sign_eip1559_raw(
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
    let tx_hash = format!("{:#x}", keccak256(&raw));
    (tx_hash, format!("0x{}", hex::encode(raw)))
}

#[tokio::test]
#[ignore = "Broadcasts real public Sepolia transaction; run explicitly with CLOAK_LIVE_SEPOLIA_KEY_FILE"]
async fn live_public_sepolia_gate1_deposit_and_brokered_sync() {
    let signer = load_signer_from_env("CLOAK_LIVE_SEPOLIA_KEY_FILE");
    let depositor_hex = signer.address().to_checksum(None);

    let manifests = frozen_chain_manifests();
    let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();

    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let prev_proxy = std::env::var_os("HTTPS_PROXY");
    let prev_no_proxy = std::env::var_os("CLOAK_WALLET_NO_PROXY");
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy
        .allow_url(BrokerRole::PpRpc, SEPOLIA_PUBLIC_RPC)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpAsp, sepolia.asp_base_url)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud")
        .unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    // 1. Check live Sepolia chainId, balance, nonce, and depositVerifier codehash.
    let chain_hex = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_chain",
        "eth_chainId",
        json!([]),
    )
    .await;
    assert_eq!(parse_u64_hex(chain_hex.as_str().unwrap()), 11_155_111);

    let bal_hex = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_bal",
        "eth_getBalance",
        json!([depositor_hex, "latest"]),
    )
    .await;
    let bal_wei = parse_u256_hex(bal_hex.as_str().unwrap());
    let deposit_wei: u128 = 50_000_000_000_000_000; // 0.05 ETH
    assert!(
        bal_wei >= U256::from(deposit_wei + 5_000_000_000_000_000u128),
        "Sepolia EOA {depositor_hex} balance too low: {bal_wei} wei"
    );

    let nonce_hex = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_nonce",
        "eth_getTransactionCount",
        json!([depositor_hex, "pending"]),
    )
    .await;
    let nonce = parse_u64_hex(nonce_hex.as_str().unwrap());

    let verifier_code = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_vcode",
        "eth_getCode",
        json!([sepolia.deposit_verifier, "latest"]),
    )
    .await;
    let verifier_bytes =
        hex::decode(verifier_code.as_str().unwrap().trim_start_matches("0x")).unwrap();
    assert_eq!(
        format!("{:#x}", keccak256(&verifier_bytes)),
        sepolia.deposit_verifier_codehash
    );

    // 2. Load verified 1.0.0 Sepolia deposit circuit & spawn macOS Seatbelt-sandboxed worker.
    let cache_dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/cloak-ppv2-verified-cache"))
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-live-sep-cache"));
    let cache = VerifiedArtifactCache::new(
        cache_dir,
        vec!["https://gateway.pinata.cloud/ipfs".to_owned()],
    )
    .unwrap();
    let dep_files = cache
        .ensure_circuit(
            CeremonyTier::SepoliaStaging,
            "deposit",
            "live-sep-dep-cache",
            &mut broker,
        )
        .await
        .unwrap();

    let node = find_bin("node", Some(".local/bin/node"));
    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-live-sep-worker.stderr.log");
    let mut worker =
        SandboxedPrivacyPoolsWorker::spawn(&node, &worker_script_path(), log_path).unwrap();

    // Derive volatile keys via EIP-712 inside Seatbelt sandbox.
    let address_hash = keccak256(signer.address().as_slice());
    let salt = keccak256(b"TODO-privacy-pools-v2");
    let purpose = "This signature is used to deterministically derive application-specific secrets from your master seed. It is not a transaction and will not cost any gas.";
    let sig = signer
        .sign_hash_sync(&eip712_secret_derivation_hash(purpose, address_hash, salt))
        .unwrap();
    worker
        .call(
            "derive_account",
            json!({
                "signature": format!("0x{}", hex::encode(sig.as_bytes())),
                "signerAddress": depositor_hex,
                "addressHash": format!("0x{}", hex::encode(address_hash.as_slice())),
                "revocableKeyIndex": "0x0"
            }),
            &mut broker,
        )
        .await
        .unwrap();

    // Generate unique BN254-safe deposit secret & noteAddressHash (top byte 0x00 ensures < p).
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut secret_bytes = keccak256(format!("cloak-live-sep-secret-{now_nanos}").as_bytes()).0;
    secret_bytes[0] = 0x00;
    let mut nah_bytes =
        keccak256(format!("cloak-live-sep-nah-{depositor_hex}-{now_nanos}").as_bytes()).0;
    nah_bytes[0] = 0x00;

    // 3. Prove REAL 1.0.0 Groth16 deposit inside Seatbelt sandbox & verify LIVE on Sepolia depositVerifier!
    let dep_res = worker
        .call(
            "prove_and_encode_deposit",
            json!({
                "circuitFiles": {
                    "wasmPath": dep_files.wasm_path,
                    "wasmSha256": dep_files.wasm_sha256,
                    "provingKeyPath": dep_files.proving_key_path,
                    "provingKeySha256": dep_files.proving_key_sha256,
                    "verificationKeyPath": dep_files.verification_key_path,
                    "verificationKeySha256": dep_files.verification_key_sha256,
                },
                "witness": {
                    "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                    "value": format!("0x{deposit_wei:x}"),
                    "context": "auto",
                    "noteAddressHash": format!("0x{}", hex::encode(nah_bytes)),
                    "depositSecret": format!("0x{}", hex::encode(secret_bytes)),
                },
                "noteData": {
                    "hint": "0x0000000000000000000000000000000000000000000000000000000000000001",
                    "data": "0x1234"
                },
                "aspCiphertext": "0x5678",
                "verifyOnChain": {
                    "rpcUrl": SEPOLIA_PUBLIC_RPC,
                    "verifierAddress": sepolia.deposit_verifier,
                    "opId": "live-sep-verifier"
                }
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(dep_res["localVerified"], true);
    assert_eq!(dep_res["onChainVerified"], true);
    let dep_calldata = dep_res["calldata"].as_str().unwrap().to_owned();

    // 4. Pre-flight eth_call simulation & eth_estimateGas against LIVE Sepolia Entrypoint BEFORE broadcast!
    let sim = broker_rpc_raw(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_sim",
        "eth_call",
        json!([
            {
                "from": depositor_hex,
                "to": sepolia.entrypoint,
                "value": format!("0x{deposit_wei:x}"),
                "data": dep_calldata
            },
            "latest"
        ]),
    )
    .await;
    assert!(
        sim.get("error").is_none() || sim["error"].is_null(),
        "LIVE Sepolia pre-flight eth_call FAILED (aborting before broadcast!): {sim}"
    );
    let est_gas_hex = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_est_gas",
        "eth_estimateGas",
        json!([
            {
                "from": depositor_hex,
                "to": sepolia.entrypoint,
                "value": format!("0x{deposit_wei:x}"),
                "data": dep_calldata
            }
        ]),
    )
    .await;
    let est_gas = parse_u64_hex(est_gas_hex.as_str().unwrap());
    let gas_limit = (est_gas * 13 / 10).max(950_000);

    let latest_blk = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_blk",
        "eth_getBlockByNumber",
        json!(["latest", false]),
    )
    .await;
    let base_fee: u128 = parse_u256_hex(
        latest_blk
            .get("baseFeePerGas")
            .and_then(Value::as_str)
            .unwrap_or("0x3b9aca00"),
    )
    .try_into()
    .unwrap();
    let max_priority_fee: u128 = 1_500_000_000; // 1.5 gwei for prompt public inclusion
    let max_fee: u128 = (base_fee * 4).max(2_000_000_000) + max_priority_fee;

    // 5. Sign real EIP-1559 tx via Cloak's build_and_sign_eip1559_tx and BROADCAST TO LIVE SEPOLIA!
    let signed = build_and_sign_eip1559_tx(
        &BuildSignedTxRequest {
            chain_id: 11_155_111,
            to: sepolia.entrypoint.to_owned(),
            calldata_hex: dep_calldata,
            value_wei: deposit_wei.to_string(),
            nonce,
            gas_limit,
            max_fee_per_gas_wei: max_fee,
            max_priority_fee_per_gas_wei: max_priority_fee,
            allow_mainnet_signing: false,
        },
        &signer,
    )
    .unwrap();

    let send_res = broker_rpc(
        &mut broker,
        SEPOLIA_PUBLIC_RPC,
        "sep_broadcast",
        "eth_sendRawTransaction",
        json!([signed.raw_tx_hex]),
    )
    .await;
    let tx_hash = send_res.as_str().unwrap().to_owned();
    assert_eq!(
        tx_hash.to_ascii_lowercase(),
        signed.tx_hash.to_ascii_lowercase()
    );

    // 6. Wait for LIVE ON-CHAIN MINED RECEIPT on public Sepolia!
    let receipt =
        wait_for_live_receipt(&mut broker, SEPOLIA_PUBLIC_RPC, "sep_rcpt", &tx_hash, 40).await;
    assert_eq!(
        receipt["status"].as_str(),
        Some("0x1"),
        "LIVE PUBLIC SEPOLIA Entrypoint.deposit FAILED on-chain! receipt={receipt}"
    );
    let block_num = parse_u64_hex(receipt["blockNumber"].as_str().unwrap());
    let gas_used = parse_u64_hex(receipt["gasUsed"].as_str().unwrap());
    let logs = receipt["logs"].as_array().unwrap();
    assert!(
        !logs.is_empty(),
        "Entrypoint.deposit must emit on-chain logs"
    );

    // 7. Persist note in 0o600 CSW2 vault & verify cold-restart durability + live staging relayer quote.
    let vault_dir = std::env::temp_dir().join(format!(
        "cloak-live-sep-vault-{}-{now_nanos}",
        std::process::id()
    ));
    let store = PrivacyPoolsVaultStore::new(&vault_dir, 11_155_111, &[0x99; 32]).unwrap();
    let commitment = dep_res["pubSignals"][0].as_str().unwrap().to_owned();
    let state = PrivacyPoolsVaultState {
        chain_id: 11_155_111,
        verifier_codehash_verified: true,
        notes: vec![PrivacyPoolsNoteRecord {
            commitment: commitment.clone(),
            nullifier: "0x00".to_owned(),
            label: dep_res["pubSignals"][1]
                .as_str()
                .unwrap_or("0x0")
                .to_owned(),
            asset_symbol: "ETH".to_owned(),
            pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".to_owned(),
            amount_raw: deposit_wei,
            status: PrivacyPoolsNoteStatus::AspScreeningPending,
            deposit_tx_hash: Some(tx_hash.clone()),
            created_at_unix: (now_nanos / 1_000_000_000) as i64,
        }],
        ..Default::default()
    };
    store.save(&state).unwrap();
    let reloaded = store.load().unwrap().expect("CSW2 reload");
    assert_eq!(
        reloaded.notes[0].deposit_tx_hash.as_deref(),
        Some(tx_hash.as_str())
    );

    let quote = worker
        .call(
            "fetch_live_relayer_quote",
            json!({
                "relayerBaseUrl": sepolia.relayer_base_url,
                "chainId": 11_155_111,
                "kind": "relayed_withdraw",
                "asset": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE",
                "amount": deposit_wei.to_string(),
                "recipient": depositor_hex,
                "inputs": 1,
                "outputs": 1,
                "opId": "live-sep-relayer-quote"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert!(quote["processor"].as_str().unwrap().starts_with("0x"));
    assert!(proxy_auths.lock().unwrap().len() >= 6);

    println!(
        "LIVE_PUBLIC_SEPOLIA_GATE1_MINED_OK tx={} block={} gasUsed={} logs={} commitment={} depositor={} relayer_processor={}",
        tx_hash,
        block_num,
        gas_used,
        logs.len(),
        commitment,
        depositor_hex,
        quote["processor"].as_str().unwrap()
    );

    let _ = fs::remove_dir_all(&vault_dir);
    unsafe {
        match prev_proxy {
            Some(v) => std::env::set_var("HTTPS_PROXY", v),
            None => std::env::remove_var("HTTPS_PROXY"),
        }
        match prev_no_proxy {
            Some(v) => std::env::set_var("CLOAK_WALLET_NO_PROXY", v),
            None => std::env::remove_var("CLOAK_WALLET_NO_PROXY"),
        }
    }
}

#[cfg(feature = "lean-pcs-experimental")]
#[tokio::test]
#[ignore = "Broadcasts real live Daisugi devnet-0 txs; run explicitly with CLOAK_LIVE_DAISUGI_KEY_FILE"]
async fn live_public_daisugi_devnet_deploy_and_lean_sphincs_frame_tx() {
    use alloy::primitives::Address;
    use cloak_lean_interop::{
        daisugi_rlp::{
            DaisugiFrame, DaisugiFrameSignature, DaisugiFrameTx, DaisugiMempoolWrapper,
            DaisugiWrapperContent, FRAME_MODE_SENDER, FRAME_MODE_VERIFY,
        },
        envelope::DependencyTriple,
    };
    use cloak_wallet::{
        lean_sphincs::SIG_SIZE,
        pq_frames::{
            AccountSigner, DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY,
            DAISUGI_NATIVE_IMPLEMENTATION, DAISUGI_NATIVE_VERIFIER, LeanSphincsAccountSigner,
            SignatureScheme, daisugi_clone_runtime_code, encode_daisugi_deploy_calldata,
            encode_daisugi_verify_calldata,
        },
    };

    let sponsor = load_signer_from_env("CLOAK_LIVE_DAISUGI_KEY_FILE");
    let sponsor_hex = sponsor.address().to_checksum(None);

    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    let prev_proxy = std::env::var_os("HTTPS_PROXY");
    let prev_no_proxy = std::env::var_os("CLOAK_WALLET_NO_PROXY");
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    let mut policy = BrokerPolicy::new(Duration::from_secs(60));
    policy
        .allow_url(BrokerRole::PpRpc, DAISUGI_PUBLIC_RPC)
        .unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    // 1. Verify live Daisugi devnet-0 chainId, sponsor balance & pending nonce.
    let chain_hex = broker_rpc(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_chain",
        "eth_chainId",
        json!([]),
    )
    .await;
    assert_eq!(
        parse_u64_hex(chain_hex.as_str().unwrap()),
        DAISUGI_DEVNET_CHAIN_ID
    );
    let bal_wei = parse_u256_hex(
        broker_rpc(
            &mut broker,
            DAISUGI_PUBLIC_RPC,
            "dai_bal",
            "eth_getBalance",
            json!([sponsor_hex, "latest"]),
        )
        .await
        .as_str()
        .unwrap(),
    );
    assert!(
        bal_wei >= U256::from(2_000_000_000_000_000_000u128),
        "Daisugi sponsor {sponsor_hex} needs >= 2 ETH, got {bal_wei}"
    );
    let mut sponsor_nonce = parse_u64_hex(
        broker_rpc(
            &mut broker,
            DAISUGI_PUBLIC_RPC,
            "dai_nonce",
            "eth_getTransactionCount",
            json!([sponsor_hex, "pending"]),
        )
        .await
        .as_str()
        .unwrap(),
    );

    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let fee_cap: u128 = 5_000_000_000; // 5 gwei
    let prio_fee: u128 = 2_000_000_000; // 2 gwei

    // =========================================================================
    // PART A: Live DAISUGI_NATIVE_FACTORY 77B LeanSPHINCS Smart Account Deploy
    //         + Live Type 0x06 Native-Verified LeanSPHINCS Frame Transaction!
    // =========================================================================
    let seed_a = keccak256(format!("cloak-live-daisugi-native-{now_nanos}").as_bytes()).0;
    let salt_a = B256::ZERO;
    let pq_signer_a = LeanSphincsAccountSigner::from_seed_daisugi(seed_a, salt_a);
    let pk_a = pq_signer_a.public_key();
    let pq_account_a = pq_signer_a.routing_address();
    let pq_account_a_hex = pq_account_a.to_checksum(None);

    // Deploy via DAISUGI_NATIVE_FACTORY.0x183815c8(pk, salt)
    let factory_addr: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();
    let deploy_a_calldata = encode_daisugi_deploy_calldata(pk_a, salt_a);
    let (dep_a_hash, dep_a_raw) = sign_eip1559_raw(
        &sponsor,
        DAISUGI_DEVNET_CHAIN_ID,
        sponsor_nonce,
        TxKind::Call(factory_addr),
        U256::ZERO,
        deploy_a_calldata.to_vec(),
        300_000,
        fee_cap,
        prio_fee,
    );
    sponsor_nonce += 1;
    let send_dep_a = broker_rpc(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_dep_a_send",
        "eth_sendRawTransaction",
        json!([dep_a_raw]),
    )
    .await;
    assert_eq!(
        send_dep_a.as_str().unwrap().to_ascii_lowercase(),
        dep_a_hash.to_ascii_lowercase()
    );
    let rcpt_dep_a = wait_for_live_receipt(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_dep_a",
        &dep_a_hash,
        40,
    )
    .await;
    assert_eq!(
        rcpt_dep_a["status"].as_str(),
        Some("0x1"),
        "nativeFactory.deploy failed: {rcpt_dep_a}"
    );

    // Confirm exact 77-byte EIP-1167 + 32B pubkey runtime deployed at CREATE2 address!
    let deployed_code_a = broker_rpc(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_code_a",
        "eth_getCode",
        json!([pq_account_a_hex, "latest"]),
    )
    .await;
    let impl_addr: Address = DAISUGI_NATIVE_IMPLEMENTATION.parse().unwrap();
    assert_eq!(
        hex::decode(deployed_code_a.as_str().unwrap().trim_start_matches("0x")).unwrap(),
        daisugi_clone_runtime_code(impl_addr, pk_a)
    );

    // Fund PQ Smart Account A with 0.5 Daisugi ETH so it pays its own Type 0x06 gas!
    let (fund_a_hash, fund_a_raw) = sign_eip1559_raw(
        &sponsor,
        DAISUGI_DEVNET_CHAIN_ID,
        sponsor_nonce,
        TxKind::Call(pq_account_a),
        U256::from(500_000_000_000_000_000u128), // 0.5 ETH
        Vec::new(),
        50_000,
        fee_cap,
        prio_fee,
    );
    broker_rpc(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_fund_a_send",
        "eth_sendRawTransaction",
        json!([fund_a_raw]),
    )
    .await;
    let rcpt_fund_a = wait_for_live_receipt(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_fund_a",
        &fund_a_hash,
        40,
    )
    .await;
    assert_eq!(rcpt_fund_a["status"].as_str(), Some("0x1"));

    // Query live EIP-161 contract nonce (deployed contracts start at nonce = 1!).
    let nonce_a = parse_u64_hex(
        broker_rpc(
            &mut broker,
            DAISUGI_PUBLIC_RPC,
            "dai_nonce_a",
            "eth_getTransactionCount",
            json!([pq_account_a_hex, "pending"]),
        )
        .await
        .as_str()
        .unwrap(),
    );

    // Build REAL Type 0x06 Frame Tx verified ON-CHAIN by DAISUGI_NATIVE_VERIFIER (7,740B sig)!
    let recipient_a = PrivateKeySigner::random().address();
    let send_val_a: u128 = 1_000_000_000_000_000; // 0.001 ETH
    let mut frame_tx_a = DaisugiFrameTx {
        chain_id: DAISUGI_DEVNET_CHAIN_ID,
        nonce_keys: Some(Vec::new()),
        nonce: nonce_a,
        sender: *pq_account_a.as_ref(),
        frames: vec![
            DaisugiFrame {
                mode: FRAME_MODE_VERIFY,
                flags: 0x03,
                target: None,
                execution_gas_limit: 450_000, // Within Daisugi node verification budget!
                state_gas_limit: 0,
                value_wei: 0,
                data: Vec::new(),
            },
            DaisugiFrame {
                mode: FRAME_MODE_SENDER,
                flags: 0,
                target: Some(*recipient_a.as_ref()),
                execution_gas_limit: 50_000,
                state_gas_limit: 0,
                value_wei: send_val_a,
                data: Vec::new(),
            },
        ],
        signatures: vec![DaisugiFrameSignature {
            scheme: 0,
            signer: None,
            msg: Vec::new(),
            signature: vec![0u8; SIG_SIZE],
        }],
        max_fee_per_gas: 50_000_000_000_000_000, // Daisugi total maxFee = 0.05 ETH (~100 gwei/gas over 500k gas)
        max_priority_fee_per_gas: prio_fee,
        blob_versioned_hashes: Vec::new(),
    };
    let sig_hash_a = frame_tx_a.compute_sig_hash();
    let tagged_a = pq_signer_a
        .sign_digest(&sig_hash_a, &SignatureScheme::pinned_lean_sphincs())
        .unwrap();
    let sig_arr_a: [u8; SIG_SIZE] = tagged_a.signature_bytes.as_slice().try_into().unwrap();
    // Double-check live on-chain nativeVerifier accepts our signature for this EXACT sig_hash!
    let verify_cd_a = encode_daisugi_verify_calldata(pk_a, &sig_hash_a, &sig_arr_a);
    let verify_ok_a = broker_rpc(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_vcheck_a",
        "eth_call",
        json!([
            { "to": DAISUGI_NATIVE_VERIFIER, "data": format!("0x{}", hex::encode(&verify_cd_a)) },
            "latest"
        ]),
    )
    .await;
    assert_eq!(
        verify_ok_a.as_str(),
        Some("0x0000000000000000000000000000000000000000000000000000000000000001")
    );

    frame_tx_a.signatures[0].signature = tagged_a.signature_bytes.clone();
    // Confirm EIP-8141 canonical sig_hash invariance after embedding 7,740-byte signature!
    assert_eq!(frame_tx_a.compute_sig_hash(), sig_hash_a);

    let raw_frame_a = format!("0x{}", hex::encode(frame_tx_a.encode_eip2718(false)));
    let send_frame_a = broker_rpc_raw(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_frame_a_send",
        "eth_sendRawTransaction",
        json!([raw_frame_a]),
    )
    .await;
    assert!(
        send_frame_a.get("error").is_none() || send_frame_a["error"].is_null(),
        "LIVE Daisugi Part A native Type 0x06 Frame Tx send failed: {send_frame_a}"
    );
    let frame_a_hash = send_frame_a["result"].as_str().unwrap().to_owned();
    let rcpt_frame_a = wait_for_live_receipt(
        &mut broker,
        DAISUGI_PUBLIC_RPC,
        "dai_frame_a",
        &frame_a_hash,
        40,
    )
    .await;
    assert_eq!(
        rcpt_frame_a["status"].as_str(),
        Some("0x1"),
        "LIVE Daisugi Part A native Type 0x06 Frame Tx reverted: {rcpt_frame_a}"
    );
    let rec_a_bal = parse_u256_hex(
        broker_rpc(
            &mut broker,
            DAISUGI_PUBLIC_RPC,
            "dai_rec_a_bal",
            "eth_getBalance",
            json!([recipient_a.to_checksum(None), "latest"]),
        )
        .await
        .as_str()
        .unwrap(),
    );
    assert_eq!(rec_a_bal, U256::from(send_val_a));

    // =========================================================================
    // PART B: Full Production `FramesAccountAdapter::prepare_intent` ->
    //         `submit_daisugi_native_frame_tx` -> `reconcile` (CSW2 PqTxJournal
    //         + per-frame `AllSucceeded` receipt parsing) LIVE on Daisugi!
    // =========================================================================
    use cloak_wallet::{
        frames_account::{
            FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest,
        },
        pq_frames::{FramesExecutionOutcome, FramesProfile, PqJournalEntryStatus, PqTxJournal},
    };

    let journal_dir = std::env::temp_dir().join(format!(
        "cloak-live-daisugi-journal-{}-{now_nanos}",
        std::process::id()
    ));
    let journal = PqTxJournal::open(&journal_dir, DAISUGI_DEVNET_CHAIN_ID, &[0xA5; 32]).unwrap();
    let mut adapter_policy = BrokerPolicy::new(Duration::from_secs(60));
    adapter_policy
        .allow_url(BrokerRole::PpRpc, DAISUGI_PUBLIC_RPC)
        .unwrap();
    let adapter_broker = PrivacyPoolsBroker::new(adapter_policy);

    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        DAISUGI_PUBLIC_RPC.to_owned(),
        DAISUGI_NATIVE_VERIFIER.parse().unwrap(),
        factory_addr,
        pq_signer_a,
        journal,
        adapter_broker,
    )
    .unwrap();

    let recipient_b = PrivateKeySigner::random().address();
    let send_val_b: u128 = 2_000_000_000_000_000; // 0.002 ETH
    let plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "live_daisugi_adapter_1".to_owned(),
            calls: vec![FramesActionCall {
                target: recipient_b,
                value_wei: U256::from(send_val_b),
                data: Vec::new(),
                label: "Live Daisugi FramesAccountAdapter PQ send".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 200_000_000_000_000_000,
        })
        .await
        .unwrap();
    assert!(plan.account_deployed);
    assert!(!plan.includes_first_use_deployment);

    let submitted = adapter
        .submit_daisugi_native_frame_tx(
            &plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
                now_unix: (now_nanos / 1_000_000_000) as i64,
            },
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(submitted.signature_len, SIG_SIZE);

    let mut reconciled = None;
    for _ in 0..40 {
        let r = adapter.reconcile("live_daisugi_adapter_1").await.unwrap();
        if r.outcome.is_some() {
            reconciled = Some(r);
            break;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let reconciled = reconciled.expect("LIVE Daisugi FramesAccountAdapter tx must mine");
    assert_eq!(
        reconciled.outcome,
        Some(FramesExecutionOutcome::AllSucceeded { frame_count: 2 })
    );
    assert_eq!(
        reconciled.journal_status,
        PqJournalEntryStatus::ConfirmedAllSucceeded
    );
    assert_eq!(reconciled.frame_statuses.len(), 2);

    let rec_b_bal = parse_u256_hex(
        broker_rpc(
            &mut broker,
            DAISUGI_PUBLIC_RPC,
            "dai_rec_b_bal",
            "eth_getBalance",
            json!([recipient_b.to_checksum(None), "latest"]),
        )
        .await
        .as_str()
        .unwrap(),
    );
    assert_eq!(rec_b_bal, U256::from(send_val_b));
    assert!(proxy_auths.lock().unwrap().len() >= 10);

    let _ = (
        std::any::type_name::<DaisugiMempoolWrapper>(),
        std::any::type_name::<DaisugiWrapperContent>(),
        std::any::type_name::<DependencyTriple>(),
    );

    println!(
        "LIVE_PUBLIC_DAISUGI_MINED_OK native_deploy_tx={} pq_account={} direct_frame_tx={} direct_frame_block={} direct_gas={} adapter_frame_tx={} adapter_frames_ok={} adapter_journal=Confirmed",
        dep_a_hash,
        pq_account_a_hex,
        frame_a_hash,
        parse_u64_hex(rcpt_frame_a["blockNumber"].as_str().unwrap()),
        parse_u64_hex(rcpt_frame_a["gasUsed"].as_str().unwrap()),
        submitted.tx_hash,
        reconciled.frame_statuses.len(),
    );

    let _ = fs::remove_dir_all(&journal_dir);
    unsafe {
        match prev_proxy {
            Some(v) => std::env::set_var("HTTPS_PROXY", v),
            None => std::env::remove_var("HTTPS_PROXY"),
        }
        match prev_no_proxy {
            Some(v) => std::env::set_var("CLOAK_WALLET_NO_PROXY", v),
            None => std::env::remove_var("CLOAK_WALLET_NO_PROXY"),
        }
    }
}
