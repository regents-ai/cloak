//! Live Anvil State-Fork Proofs for Privacy Pools v2 Gate 1 (Sepolia `11155111`)
//! and Phase 2 (Base Mainnet `8453`: `ppUSDC` -> Disjoint Zero-ETH Ephemeral EOA ->
//! Venice/Surplus x402 EIP-3009 & Uniswap Permit2)!
//!
//! Spawns ephemeral local `anvil --fork-url ...` instances against real live Sepolia and
//! Base Mainnet state (zero real funds spent, zero CAPTCHA faucets) and proves:
//! 1. **Gate 1 (Sepolia `11155111` Live State Fork):**
//!    - Verifies live `depositVerifier` codehash == `SEPOLIA_DEPOSIT_VERIFIER_CODEHASH`.
//!    - Generates a real `1.0.0` Sepolia Groth16 `deposit` proof inside Cloak's macOS
//!      Seatbelt-sandboxed worker (`VerifiedArtifactCache` `0o400`) using canonical
//!      `EvmContextHashService.computeDepositContext(noteData)`.
//!    - Signs a real EIP-1559 (Type 2) tx with a fresh disposable test EOA via
//!      `build_and_sign_eip1559_tx` (`0x02...`) and broadcasts `eth_sendRawTransaction`
//!      to the live Sepolia fork -> **MINED ON-CHAIN WITH `status = 0x1`**, exact
//!      `PoolVault` ETH balance increase, emitted contract logs, and `0o600` `CSW2`
//!      `AspScreeningPending` vault persistence across cold restart!
//!    - Fetches a real live staging relayer quote from `relayer-v2-staging` over
//!      `PrivacyPoolsBroker` (`HTTPS_PROXY`).
//! 2. **Phase 2 (Base Mainnet `8453` Live State Fork):**
//!    - Verifies live Base `USDC.DOMAIN_SEPARATOR()`, live `Permit2.DOMAIN_SEPARATOR()`,
//!      live `ppUSDC.exchangeRate()`, and live `1.1.0` `depositVerifier` codehash.
//!    - Funds a **fresh disjoint zero-ETH ephemeral EOA** (`0 wei` ETH!) with real Base
//!      `USDC` (`1.00 USDC`), signs a **REAL Base `USDC` EIP-3009 `TransferWithAuthorization`**
//!      (`0.25 USDC`) via `sign_base_usdc_eip3009`, and executes it from a separate facilitator
//!      EOA against REAL Base Mainnet FiatTokenV2_2 USDC (`0x833589fC...`) -> **MINED ON-CHAIN
//!      WITH `status = 0x1`**, `payTo` receives exact `250,000` micro-USDC, ephemeral ETH
//!      remains **exact `0 wei`**, and **replaying the same nonce REVERTS on-chain**!
//!    - Executes real `Base USDC.approve(Permit2, 250_000)` -> **MINED (`status = 0x1`)** and
//!      verifies `sign_base_permit2_upto` ECDSA recovery & `DOMAIN_SEPARATOR` parity.

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::{
    consensus::{SignableTransaction, TxEip1559, TxEnvelope},
    eips::eip2718::Encodable2718,
    primitives::{Address, B256, Bytes, TxKind, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_wallet::{
    privacy_pools::{
        BrokerPolicy, BrokerRole, CeremonyTier, PrivacyPoolsBroker, SandboxedPrivacyPoolsWorker,
        VerifiedArtifactCache, frozen_chain_manifests,
    },
    privacy_pools_lifecycle::{
        PrivacyPoolsNoteRecord, PrivacyPoolsNoteStatus, PrivacyPoolsVaultState,
        PrivacyPoolsVaultStore,
    },
    privacy_pools_phase2::{
        BASE_PERMIT2_ADDRESS, BASE_PERMIT2_DOMAIN_SEPARATOR_HEX, BASE_PP_USDC_ADDRESS,
        BASE_USDC_ADDRESS, BASE_USDC_DOMAIN_SEPARATOR_HEX, DEFAULT_MAX_TURN_MICRO_USD,
        Phase2AiTarget, Phase2HandoffPlanRequest, X402PaymentScheme, base_permit2_domain_separator,
        base_usdc_domain_separator, build_phase2_handoff_plan, sign_base_permit2_upto,
        sign_base_usdc_eip3009,
    },
    privacy_pools_tx::{BuildSignedTxRequest, build_and_sign_eip1559_tx},
};
use serde_json::{Value, json};

const SEPOLIA_UPSTREAM_RPC: &str = "https://ethereum-sepolia-rpc.publicnode.com";
const BASE_UPSTREAM_RPC: &str = "https://base-rpc.publicnode.com";
const COINBASE_BASE_USDC_HOLDER: &str = "0x3304E22DDaa22bCdC5fCa2269b418046aE7b566A";

struct AnvilGuard {
    child: Child,
    rpc_url: String,
}

impl Drop for AnvilGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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

fn free_tcp_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn spawn_anvil_fork(fork_url: &str, chain_id: u64) -> AnvilGuard {
    let anvil = find_bin("anvil", Some(".foundry/bin/anvil"));
    let port = free_tcp_port();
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

    // Wait until eth_chainId responds cleanly.
    let mut ready = false;
    for _ in 0..80 {
        if let Ok(v) = curl_rpc(&rpc_url, "eth_chainId", json!([]))
            && v.get("result").is_some()
        {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(ready, "anvil fork for {fork_url} did not become ready");
    AnvilGuard { child, rpc_url }
}

fn curl_rpc(url: &str, method: &str, params: Value) -> Result<Value, String> {
    let body = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    }))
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

fn worker_script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../privacy-pools-worker/src/worker.mjs")
        .canonicalize()
        .expect("worker.mjs must exist")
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

fn parse_u256_hex(hex_str: &str) -> U256 {
    let trimmed = hex_str.trim().trim_start_matches("0x");
    if trimmed.is_empty() {
        return U256::ZERO;
    }
    U256::from_str_radix(trimmed, 16).unwrap()
}

fn encode_erc20_balance_of(account: Address) -> String {
    let mut out = Vec::with_capacity(36);
    out.extend_from_slice(&[0x70, 0xa0, 0x82, 0x31]);
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(account.as_slice());
    format!("0x{}", hex::encode(out))
}

fn encode_erc20_allowance(owner: Address, spender: Address) -> String {
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&[0xdd, 0x62, 0xed, 0x3e]);
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(owner.as_slice());
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(spender.as_slice());
    format!("0x{}", hex::encode(out))
}

fn encode_erc20_transfer(to: Address, amount: U256) -> String {
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]);
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(to.as_slice());
    out.extend_from_slice(&amount.to_be_bytes::<32>());
    format!("0x{}", hex::encode(out))
}

fn encode_erc20_approve(spender: Address, amount: U256) -> Vec<u8> {
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&[0x09, 0x5e, 0xa7, 0xb3]);
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(spender.as_slice());
    out.extend_from_slice(&amount.to_be_bytes::<32>());
    out
}

fn fork_max_fee(rpc_url: &str) -> u128 {
    let block =
        curl_rpc(rpc_url, "eth_getBlockByNumber", json!(["latest", false])).unwrap()["result"]
            .clone();
    let base_fee = block
        .get("baseFeePerGas")
        .and_then(Value::as_str)
        .map(parse_u256_hex)
        .unwrap_or(U256::from(1_000_000_000u64));
    let fee_u256 = base_fee
        .saturating_mul(U256::from(4u64))
        .saturating_add(U256::from(20_000_000_000u64));
    fee_u256.try_into().unwrap()
}

fn wait_for_mined_receipt(rpc_url: &str, tx_hash: &str) -> Value {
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

fn sign_generic_eip1559(
    signer: &PrivateKeySigner,
    chain_id: u64,
    nonce: u64,
    to: Address,
    calldata: Vec<u8>,
    gas_limit: u64,
    max_fee: u128,
) -> String {
    let tx = TxEip1559 {
        chain_id,
        nonce,
        gas_limit,
        max_fee_per_gas: max_fee,
        max_priority_fee_per_gas: (max_fee / 10).max(1),
        to: TxKind::Call(to),
        value: U256::ZERO,
        input: Bytes::from(calldata),
        access_list: Default::default(),
    };
    let sig = signer.sign_hash_sync(&tx.signature_hash()).unwrap();
    let raw = TxEnvelope::Eip1559(tx.into_signed(sig)).encoded_2718();
    format!("0x{}", hex::encode(raw))
}

#[tokio::test]
async fn gate1_sepolia_live_fork_real_groth16_deposit_mined_onchain_and_relayer_quote() {
    let fork = spawn_anvil_fork(SEPOLIA_UPSTREAM_RPC, 11_155_111);
    let manifests = frozen_chain_manifests();
    let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();

    // 1. Verify live forked Sepolia depositVerifier bytecode matches pinned 1.0.0 codehash.
    let verifier_code = curl_rpc(
        &fork.rpc_url,
        "eth_getCode",
        json!([sepolia.deposit_verifier, "latest"]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    let verifier_bytes = hex::decode(verifier_code.trim_start_matches("0x")).unwrap();
    assert_eq!(
        format!("{:#x}", keccak256(&verifier_bytes)),
        sepolia.deposit_verifier_codehash
    );

    // 2. Fresh disposable Sepolia test EOA funded with 5 fork ETH.
    let signer = PrivateKeySigner::random();
    let depositor_hex = signer.address().to_checksum(None);
    curl_rpc(
        &fork.rpc_url,
        "anvil_setBalance",
        json!([depositor_hex, "0x4563918244f40000"]), // 5 ETH
    )
    .unwrap();

    // 3. Configure broker + verified 0o400 artifact cache + Seatbelt-sandboxed worker.
    let (proxy_port, _) = spawn_connect_proxy();
    let prev_proxy = std::env::var_os("HTTPS_PROXY");
    let prev_no_proxy = std::env::var_os("CLOAK_WALLET_NO_PROXY");
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy
        .allow_url(BrokerRole::PpRpc, SEPOLIA_UPSTREAM_RPC)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpRelayer, sepolia.relayer_base_url)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud")
        .unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    let cache_dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/cloak-ppv2-verified-cache"))
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-gate1-cache"));
    let cache = VerifiedArtifactCache::new(
        cache_dir,
        vec!["https://gateway.pinata.cloud/ipfs".to_owned()],
    )
    .unwrap();
    let dep_files = cache
        .ensure_circuit(
            CeremonyTier::SepoliaStaging,
            "deposit",
            "gate1-dep-cache",
            &mut broker,
        )
        .await
        .unwrap();

    let node = find_bin("node", Some(".local/bin/node"));
    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-gate1-worker.stderr.log");
    let mut worker =
        SandboxedPrivacyPoolsWorker::spawn(&node, &worker_script_path(), log_path).unwrap();

    // Derive volatile Privacy Pools v2 keys via EIP-712 inside the Seatbelt sandbox.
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

    // 4. Prove a REAL Sepolia 1.0.0 Groth16 deposit proof for 0.05 ETH with canonical
    //    `EvmContextHashService.computeDepositContext(noteData)` (`context: "auto"`).
    let deposit_wei: u128 = 50_000_000_000_000_000; // 0.05 ETH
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
                    "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                    "depositSecret": "0x00fedcba9876543210fedcba9876543210fedcba9876543210fedcba98765432",
                },
                "noteData": {
                    "hint": "0x0000000000000000000000000000000000000000000000000000000000000001",
                    "data": "0x1234"
                },
                "aspCiphertext": "0x5678",
                "verifyOnChain": {
                    "rpcUrl": SEPOLIA_UPSTREAM_RPC,
                    "verifierAddress": sepolia.deposit_verifier,
                    "opId": "gate1-live-verifier"
                }
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(dep_res["localVerified"], true);
    assert_eq!(dep_res["onChainVerified"], true);
    let dep_calldata = dep_res["calldata"].as_str().unwrap().to_owned();

    // 5. Record PoolVault ETH balance BEFORE deposit, sign EIP-1559 tx, and MINE on live Sepolia fork!
    let vault_before = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_getBalance",
            json!([sepolia.pool_vault, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    let max_fee = fork_max_fee(&fork.rpc_url);

    let signed_dep = build_and_sign_eip1559_tx(
        &BuildSignedTxRequest {
            chain_id: 11_155_111,
            to: sepolia.entrypoint.to_owned(),
            calldata_hex: dep_calldata,
            value_wei: deposit_wei.to_string(),
            nonce: 0,
            gas_limit: 900_000,
            max_fee_per_gas_wei: max_fee,
            max_priority_fee_per_gas_wei: 1_000_000_000,
            allow_mainnet_signing: false,
        },
        &signer,
    )
    .unwrap();

    let send_resp = curl_rpc(
        &fork.rpc_url,
        "eth_sendRawTransaction",
        json!([signed_dep.raw_tx_hex]),
    )
    .unwrap();
    assert!(
        send_resp.get("error").is_none(),
        "Sepolia fork Entrypoint.deposit send failed: {send_resp}"
    );
    let mined_hash = send_resp["result"].as_str().unwrap().to_owned();
    assert_eq!(
        mined_hash.to_ascii_lowercase(),
        signed_dep.tx_hash.to_ascii_lowercase()
    );

    let receipt = wait_for_mined_receipt(&fork.rpc_url, &mined_hash);
    assert_eq!(
        receipt["status"].as_str(),
        Some("0x1"),
        "Sepolia fork Entrypoint.deposit MUST mine with status 0x1! receipt={receipt}"
    );
    let logs = receipt["logs"].as_array().unwrap();
    assert!(
        !logs.is_empty(),
        "Entrypoint.deposit must emit on-chain events"
    );

    let vault_after = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_getBalance",
            json!([sepolia.pool_vault, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(
        vault_after - vault_before,
        U256::from(deposit_wei),
        "PoolVault ETH balance MUST increase by exact 0.05 ETH deposited!"
    );

    // 6. Persist note in 0o600 CSW2 vault as AspScreeningPending and verify cold-restart durability.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("cloak-gate1-vault-{}-{nanos}", std::process::id()));
    let store = PrivacyPoolsVaultStore::new(&dir, 11_155_111, &[0x71; 32]).unwrap();
    let state = PrivacyPoolsVaultState {
        chain_id: 11_155_111,
        verifier_codehash_verified: true,
        notes: vec![PrivacyPoolsNoteRecord {
            commitment: dep_res["pubSignals"][0].as_str().unwrap().to_owned(),
            nullifier: "0x01".to_owned(),
            label: "0x02".to_owned(),
            asset_symbol: "ETH".to_owned(),
            pool_asset_address: "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE".to_owned(),
            amount_raw: deposit_wei,
            status: PrivacyPoolsNoteStatus::AspScreeningPending,
            deposit_tx_hash: Some(mined_hash.clone()),
            created_at_unix: 1_796_600_000,
        }],
        ..Default::default()
    };
    store.save(&state).unwrap();
    let reloaded = store.load().unwrap().expect("CSW2 vault reload");
    assert_eq!(
        reloaded.notes[0].status,
        PrivacyPoolsNoteStatus::AspScreeningPending
    );
    assert_eq!(
        reloaded.notes[0].deposit_tx_hash.as_deref(),
        Some(mined_hash.as_str())
    );

    // 7. Fetch live staging relayer quote over PrivacyPoolsBroker.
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
                "opId": "gate1-relayer-quote"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert!(quote["processor"].as_str().unwrap().starts_with("0x"));

    println!(
        "GATE1_SEPOLIA_FORK_MINED_VERIFIED tx={} gasUsed={} logs={} vault_delta_wei={} relayer_processor={}",
        mined_hash,
        receipt["gasUsed"].as_str().unwrap_or("?"),
        logs.len(),
        vault_after - vault_before,
        quote["processor"].as_str().unwrap()
    );

    let _ = fs::remove_dir_all(&dir);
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

#[tokio::test]
async fn phase2_base_live_fork_ppusdc_to_zero_eth_ephemeral_eoa_x402_eip3009_and_permit2() {
    let fork = spawn_anvil_fork(BASE_UPSTREAM_RPC, 8_453);
    let manifests = frozen_chain_manifests();
    let base = manifests.iter().find(|m| m.chain_id == 8_453).unwrap();

    // 1. Verify live Base Mainnet contracts: USDC DOMAIN_SEPARATOR, Permit2 DOMAIN_SEPARATOR,
    //    ppUSDC.exchangeRate(), and 1.1.0 Production depositVerifier codehash.
    let usdc_dom = curl_rpc(
        &fork.rpc_url,
        "eth_call",
        json!([{"to": BASE_USDC_ADDRESS, "data": "0x3644e515"}, "latest"]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(usdc_dom, BASE_USDC_DOMAIN_SEPARATOR_HEX);
    assert_eq!(format!("{:#x}", base_usdc_domain_separator()), usdc_dom);

    let permit2_dom = curl_rpc(
        &fork.rpc_url,
        "eth_call",
        json!([{"to": BASE_PERMIT2_ADDRESS, "data": "0x3644e515"}, "latest"]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(permit2_dom, BASE_PERMIT2_DOMAIN_SEPARATOR_HEX);
    assert_eq!(
        format!("{:#x}", base_permit2_domain_separator()),
        permit2_dom
    );

    let rate_hex = curl_rpc(
        &fork.rpc_url,
        "eth_call",
        json!([{"to": BASE_PP_USDC_ADDRESS, "data": "0x3ba0b9a9"}, "latest"]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    let live_rate: u128 = parse_u256_hex(&rate_hex).try_into().unwrap();
    assert!(live_rate >= 1_000_000, "ppUSDC exchangeRate={live_rate}");

    let prod_verifier_code = curl_rpc(
        &fork.rpc_url,
        "eth_getCode",
        json!([base.deposit_verifier, "latest"]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        format!(
            "{:#x}",
            keccak256(hex::decode(prod_verifier_code.trim_start_matches("0x")).unwrap())
        ),
        base.deposit_verifier_codehash
    );

    // 1b. Prove a REAL Base Mainnet 1.1.0 PRODUCTION Groth16 deposit (0.01 ETH > 0.004 ETH min)
    //     inside the macOS Seatbelt-sandboxed worker, verify live against Base depositVerifier,
    //     confirm fail-closed `allow_mainnet_signing = false` rejection, then MINE ON-CHAIN on
    //     our ephemeral Base Mainnet fork + fetch a live Base Production relayer quote!
    let (proxy_port, _) = spawn_connect_proxy();
    let prev_proxy = std::env::var_os("HTTPS_PROXY");
    let prev_no_proxy = std::env::var_os("CLOAK_WALLET_NO_PROXY");
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy
        .allow_url(BrokerRole::PpRpc, BASE_UPSTREAM_RPC)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpRelayer, base.relayer_base_url)
        .unwrap();
    policy
        .allow_url(BrokerRole::PpArtifact, "https://gateway.pinata.cloud")
        .unwrap();
    let mut broker = PrivacyPoolsBroker::new(policy);

    let cache_dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/cloak-ppv2-verified-cache"))
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-base-cache"));
    let cache = VerifiedArtifactCache::new(
        cache_dir,
        vec!["https://gateway.pinata.cloud/ipfs".to_owned()],
    )
    .unwrap();
    let prod_dep_files = cache
        .ensure_circuit(
            CeremonyTier::Production,
            "deposit",
            "phase2-base-prod-dep-cache",
            &mut broker,
        )
        .await
        .unwrap();

    let node = find_bin("node", Some(".local/bin/node"));
    let log_path =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-phase2-base-worker.stderr.log");
    let mut worker =
        SandboxedPrivacyPoolsWorker::spawn(&node, &worker_script_path(), log_path).unwrap();

    let base_deposit_wei: u128 = 10_000_000_000_000_000; // 0.01 ETH (> 0.004 ETH Base min)
    let prod_dep_res = worker
        .call(
            "prove_and_encode_deposit",
            json!({
                "circuitFiles": {
                    "wasmPath": prod_dep_files.wasm_path,
                    "wasmSha256": prod_dep_files.wasm_sha256,
                    "provingKeyPath": prod_dep_files.proving_key_path,
                    "provingKeySha256": prod_dep_files.proving_key_sha256,
                    "verificationKeyPath": prod_dep_files.verification_key_path,
                    "verificationKeySha256": prod_dep_files.verification_key_sha256,
                },
                "witness": {
                    "tokenId": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                    "value": format!("0x{base_deposit_wei:x}"),
                    "context": "auto",
                    "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                    "depositSecret": "0x00abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234567",
                },
                "noteData": {
                    "hint": "0x0000000000000000000000000000000000000000000000000000000000000002",
                    "data": "0xabcd"
                },
                "aspCiphertext": "0xef01",
                "verifyOnChain": {
                    "rpcUrl": BASE_UPSTREAM_RPC,
                    "verifierAddress": base.deposit_verifier,
                    "opId": "phase2-base-live-verifier"
                }
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(prod_dep_res["localVerified"], true);
    assert_eq!(prod_dep_res["onChainVerified"], true);
    let prod_dep_calldata = prod_dep_res["calldata"].as_str().unwrap().to_owned();

    // 2. Fresh disjoint accounts: main EOA, ZERO-ETH ephemeral EOA, facilitator EOA, and Venice/Surplus payTo.
    let main_eoa = PrivateKeySigner::random();
    let ephemeral = PrivateKeySigner::random();
    let facilitator = PrivateKeySigner::random();
    let pay_to = PrivateKeySigner::random().address();
    let usdc_addr: Address = BASE_USDC_ADDRESS.parse().unwrap();
    let permit2_addr: Address = BASE_PERMIT2_ADDRESS.parse().unwrap();

    // Confirm fail-closed mainnet lock rejects Base (8453) signing when allow_mainnet_signing = false!
    let base_dep_max_fee = fork_max_fee(&fork.rpc_url);
    let locked_err = build_and_sign_eip1559_tx(
        &BuildSignedTxRequest {
            chain_id: 8_453,
            to: base.entrypoint.to_owned(),
            calldata_hex: prod_dep_calldata.clone(),
            value_wei: base_deposit_wei.to_string(),
            nonce: 0,
            gas_limit: 900_000,
            max_fee_per_gas_wei: base_dep_max_fee,
            max_priority_fee_per_gas_wei: (base_dep_max_fee / 10).max(1),
            allow_mainnet_signing: false,
        },
        &main_eoa,
    )
    .unwrap_err();
    assert_eq!(locked_err.place, "pp tx mainnet_locked");

    // Fund main_eoa on our ephemeral local Base fork and MINE Base Entrypoint.deposit (1.1.0 Production)!
    curl_rpc(
        &fork.rpc_url,
        "anvil_setBalance",
        json!([main_eoa.address().to_checksum(None), "0xde0b6b3a7640000"]),
    )
    .unwrap();
    let base_vault_before = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_getBalance",
            json!([base.pool_vault, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    let signed_base_dep = build_and_sign_eip1559_tx(
        &BuildSignedTxRequest {
            chain_id: 8_453,
            to: base.entrypoint.to_owned(),
            calldata_hex: prod_dep_calldata,
            value_wei: base_deposit_wei.to_string(),
            nonce: 0,
            gas_limit: 900_000,
            max_fee_per_gas_wei: base_dep_max_fee,
            max_priority_fee_per_gas_wei: (base_dep_max_fee / 10).max(1),
            allow_mainnet_signing: true,
        },
        &main_eoa,
    )
    .unwrap();
    let base_dep_hash = curl_rpc(
        &fork.rpc_url,
        "eth_sendRawTransaction",
        json!([signed_base_dep.raw_tx_hex]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    let base_dep_rcpt = wait_for_mined_receipt(&fork.rpc_url, &base_dep_hash);
    assert_eq!(
        base_dep_rcpt["status"].as_str(),
        Some("0x1"),
        "Base Mainnet fork 1.1.0 Entrypoint.deposit MUST mine with status 0x1! rcpt={base_dep_rcpt}"
    );
    let base_vault_after = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_getBalance",
            json!([base.pool_vault, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(
        base_vault_after - base_vault_before,
        U256::from(base_deposit_wei),
        "Base PoolVault ETH balance MUST increase by exact 0.01 ETH deposited!"
    );

    // Fetch a live Base Production relayer quote over PrivacyPoolsBroker.
    let base_relayer_quote = worker
        .call(
            "fetch_live_relayer_quote",
            json!({
                "relayerBaseUrl": base.relayer_base_url,
                "chainId": 8_453,
                "kind": "relayed_withdraw",
                "asset": "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE",
                "amount": base_deposit_wei.to_string(),
                "recipient": ephemeral.address().to_checksum(None),
                "inputs": 1,
                "outputs": 1,
                "opId": "phase2-base-prod-relayer-quote"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert!(
        base_relayer_quote["processor"]
            .as_str()
            .unwrap()
            .starts_with("0x")
    );

    // Confirm ephemeral starts with exact 0 wei ETH!
    let eph_eth_0 = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_getBalance",
            json!([ephemeral.address().to_checksum(None), "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(eph_eth_0, U256::ZERO);

    // Build & validate Phase 2 handoff plan with live ppUSDC exchange rate.
    let plan = build_phase2_handoff_plan(&Phase2HandoffPlanRequest {
        op_id: "p2_base_fork_1".to_owned(),
        target: Phase2AiTarget::SurplusBaseUsdc,
        scheme: X402PaymentScheme::ExactEip3009,
        main_eoa_address: main_eoa.address().to_checksum(None),
        fresh_ephemeral_address: ephemeral.address().to_checksum(None),
        ephemeral_index: 0,
        used_ephemeral_addresses: Vec::new(),
        pay_to_address: pay_to.to_checksum(None),
        facilitator_address: None,
        pp_usdc_shares_raw: 1_000_000_000_000_000_000, // 1.0 ppUSDC
        live_exchange_rate_micro_usdc_per_share: live_rate,
        max_slippage_bps: 100,
        x402_amount_micro_usdc: DEFAULT_MAX_TURN_MICRO_USD, // $0.25
        max_turn_cap_micro_usdc: DEFAULT_MAX_TURN_MICRO_USD,
        timeout_seconds: 180,
        has_unsettled_x402_guard: false,
        base_production_ceremony_verified: true,
    })
    .unwrap();
    assert!(!plan.requires_ephemeral_eth);
    assert_eq!(
        plan.min_underlying_out_micro_usdc,
        (live_rate as u64 * 99) / 100
    );

    // 3. Deliver 1.00 real Base USDC to the ZERO-ETH ephemeral EOA (simulating PPRouter.withdrawToUnderlying
    //    payout settlement to the fresh ephemeral address on the live Base fork).
    curl_rpc(
        &fork.rpc_url,
        "anvil_impersonateAccount",
        json!([COINBASE_BASE_USDC_HOLDER]),
    )
    .unwrap();
    curl_rpc(
        &fork.rpc_url,
        "anvil_setBalance",
        json!([COINBASE_BASE_USDC_HOLDER, "0xde0b6b3a7640000"]),
    )
    .unwrap();
    let fund_usdc_tx = curl_rpc(
        &fork.rpc_url,
        "eth_sendTransaction",
        json!([{
            "from": COINBASE_BASE_USDC_HOLDER,
            "to": BASE_USDC_ADDRESS,
            "data": encode_erc20_transfer(ephemeral.address(), U256::from(1_000_000u64)),
        }]),
    )
    .unwrap();
    assert!(
        fund_usdc_tx.get("error").is_none(),
        "fund USDC failed: {fund_usdc_tx}"
    );
    let eph_usdc_before = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_call",
            json!([{"to": BASE_USDC_ADDRESS, "data": encode_erc20_balance_of(ephemeral.address())}, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(eph_usdc_before, U256::from(1_000_000u64));

    // 4. Sign REAL Base USDC EIP-3009 TransferWithAuthorization ($0.25) with the ZERO-ETH ephemeral EOA
    //    and submit it via the separate facilitator EOA!
    let latest_block = curl_rpc(
        &fork.rpc_url,
        "eth_getBlockByNumber",
        json!(["latest", false]),
    )
    .unwrap()["result"]
        .clone();
    let block_ts = u64::from_str_radix(
        latest_block["timestamp"]
            .as_str()
            .unwrap()
            .trim_start_matches("0x"),
        16,
    )
    .unwrap();
    let nonce_3009 = keccak256(b"cloak-phase2-base-eip3009-nonce-1");
    let signed_3009 = sign_base_usdc_eip3009(
        &ephemeral,
        pay_to,
        DEFAULT_MAX_TURN_MICRO_USD,
        block_ts.saturating_sub(60),
        block_ts + 300,
        nonce_3009,
    )
    .unwrap();

    // Fund facilitator (NOT ephemeral!) with fork ETH to relay the gasless EIP-3009 settlement.
    curl_rpc(
        &fork.rpc_url,
        "anvil_setBalance",
        json!([facilitator.address().to_checksum(None), "0xde0b6b3a7640000"]),
    )
    .unwrap();
    let base_max_fee = fork_max_fee(&fork.rpc_url);
    let raw_settle = sign_generic_eip1559(
        &facilitator,
        8_453,
        0,
        usdc_addr,
        signed_3009.transfer_calldata.clone(),
        200_000,
        base_max_fee,
    );
    let settle_hash = curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([raw_settle]))
        .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    let settle_rcpt = wait_for_mined_receipt(&fork.rpc_url, &settle_hash);
    assert_eq!(
        settle_rcpt["status"].as_str(),
        Some("0x1"),
        "REAL Base USDC EIP-3009 transferWithAuthorization MUST mine with status 0x1! rcpt={settle_rcpt}"
    );

    // Assert exact balances AND zero ETH ever held by ephemeral EOA!
    let eph_eth_after = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_getBalance",
            json!([ephemeral.address().to_checksum(None), "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(
        eph_eth_after,
        U256::ZERO,
        "Ephemeral EOA must remain 0 wei ETH!"
    );

    let pay_to_usdc = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_call",
            json!([{"to": BASE_USDC_ADDRESS, "data": encode_erc20_balance_of(pay_to)}, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    let eph_usdc_after = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_call",
            json!([{"to": BASE_USDC_ADDRESS, "data": encode_erc20_balance_of(ephemeral.address())}, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(pay_to_usdc, U256::from(250_000u64));
    assert_eq!(eph_usdc_after, U256::from(750_000u64));

    // 5. Replay attack check: re-submitting the SAME EIP-3009 nonce MUST REVERT on-chain!
    let raw_replay = sign_generic_eip1559(
        &facilitator,
        8_453,
        1,
        usdc_addr,
        signed_3009.transfer_calldata,
        200_000,
        base_max_fee,
    );
    let replay_resp =
        curl_rpc(&fork.rpc_url, "eth_sendRawTransaction", json!([raw_replay])).unwrap();
    if let Some(h) = replay_resp["result"].as_str() {
        let replay_rcpt = wait_for_mined_receipt(&fork.rpc_url, h);
        assert_eq!(
            replay_rcpt["status"].as_str(),
            Some("0x0"),
            "EIP-3009 replay MUST revert"
        );
    }

    // 6. Permit2 `upto` path on live Base Mainnet fork: approve Base USDC -> Permit2 & sign PermitWitnessTransferFrom!
    curl_rpc(
        &fork.rpc_url,
        "anvil_setBalance",
        json!([ephemeral.address().to_checksum(None), "0x2386f26fc10000"]), // 0.01 ETH for approve
    )
    .unwrap();
    let approve_raw = sign_generic_eip1559(
        &ephemeral,
        8_453,
        0,
        usdc_addr,
        encode_erc20_approve(permit2_addr, U256::from(DEFAULT_MAX_TURN_MICRO_USD)),
        120_000,
        base_max_fee,
    );
    let approve_hash = curl_rpc(
        &fork.rpc_url,
        "eth_sendRawTransaction",
        json!([approve_raw]),
    )
    .unwrap()["result"]
        .as_str()
        .unwrap()
        .to_owned();
    let approve_rcpt = wait_for_mined_receipt(&fork.rpc_url, &approve_hash);
    assert_eq!(approve_rcpt["status"].as_str(), Some("0x1"));

    let allowance = parse_u256_hex(
        curl_rpc(
            &fork.rpc_url,
            "eth_call",
            json!([{"to": BASE_USDC_ADDRESS, "data": encode_erc20_allowance(ephemeral.address(), permit2_addr)}, "latest"]),
        )
        .unwrap()["result"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(allowance, U256::from(DEFAULT_MAX_TURN_MICRO_USD));

    let permit2_signed = sign_base_permit2_upto(
        &ephemeral,
        DEFAULT_MAX_TURN_MICRO_USD,
        U256::from(123_456_789u64),
        block_ts + 300,
        pay_to,
        facilitator.address(),
        block_ts.saturating_sub(60),
    )
    .unwrap();
    let sig_bytes = hex::decode(permit2_signed.signature_hex.trim_start_matches("0x")).unwrap();
    let sig_obj = alloy::primitives::Signature::try_from(sig_bytes.as_slice()).unwrap();
    assert_eq!(
        sig_obj
            .recover_address_from_prehash(&permit2_signed.digest)
            .unwrap(),
        ephemeral.address()
    );

    println!(
        "PHASE2_BASE_FORK_X402_MINED_VERIFIED prod_1_1_0_deposit_tx={} base_vault_delta_wei={} prod_relayer_processor={} exchangeRate={} eip3009_tx={} zero_eth_ephemeral=true pay_to_usdc={} permit2_approve_tx={}",
        base_dep_hash,
        base_vault_after - base_vault_before,
        base_relayer_quote["processor"].as_str().unwrap(),
        live_rate,
        settle_hash,
        pay_to_usdc,
        approve_hash
    );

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
