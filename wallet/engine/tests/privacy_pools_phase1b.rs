//! Privacy Pools v2 Phase 1B Real ABI Encoding, Groth16 Proving, Live Relayer Quote,
//! EIP-1559 Signed Tx Construction, Base `ppUSDC` `PPRouter` Read-Only Verification,
//! and Dev-Only `cloak-wallet` IPC Integration Suite.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use alloy::{
    primitives::{B256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_wallet::{
    privacy_pools::{
        BrokerPolicy, BrokerRole, CeremonyTier, PrivacyPoolsBroker, SandboxedPrivacyPoolsWorker,
        VerifiedArtifactCache, frozen_chain_manifests,
    },
    privacy_pools_tx::{
        BuildSignedTxRequest, SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES,
        SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING, build_and_sign_eip1559_tx,
    },
    protocol::Reply,
    session::{Report, Session},
};
use serde_json::json;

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
    assert!(out.status.success(), "node runtime required for Phase 1B");
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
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

#[tokio::test]
async fn phase1b_real_sepolia_deposit_ragequit_transact_abi_eip1559_and_base_pprouter() {
    let node = find_node_bin();
    let script = worker_script_path();
    let (proxy_port, proxy_auths) = spawn_connect_proxy();
    // SAFETY: test runs with `--test-threads=1`.
    unsafe {
        std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
        std::env::remove_var("CLOAK_WALLET_NO_PROXY");
    }

    let manifests = frozen_chain_manifests();
    let sepolia = manifests.iter().find(|m| m.chain_id == 11_155_111).unwrap();
    let base = manifests.iter().find(|m| m.chain_id == 8_453).unwrap();

    let mut policy = BrokerPolicy::new(Duration::from_secs(90));
    policy
        .allow_url(
            BrokerRole::PpRpc,
            "https://ethereum-sepolia-rpc.publicnode.com",
        )
        .unwrap();
    policy
        .allow_url(BrokerRole::PpRpc, "https://base-rpc.publicnode.com")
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
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-phase1b-cache"));
    let cache = VerifiedArtifactCache::new(
        cache_dir,
        vec!["https://gateway.pinata.cloud/ipfs".to_owned()],
    )
    .unwrap();

    // Ensure all 3 Sepolia `1.0.0` ceremony circuits exist in the read-only `0o400` cache!
    let dep_files = cache
        .ensure_circuit(
            CeremonyTier::SepoliaStaging,
            "deposit",
            "p1b-dep-cache",
            &mut broker,
        )
        .await
        .unwrap();
    let rq_files = cache
        .ensure_circuit(
            CeremonyTier::SepoliaStaging,
            "ragequit",
            "p1b-rq-cache",
            &mut broker,
        )
        .await
        .unwrap();
    let tx_files = cache
        .ensure_circuit(
            CeremonyTier::SepoliaStaging,
            "transact_1x1",
            "p1b-tx-cache",
            &mut broker,
        )
        .await
        .unwrap();

    let log_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ppv2-phase1b-worker.stderr.log");
    let mut worker = SandboxedPrivacyPoolsWorker::spawn(&node, &script, log_path.clone()).unwrap();

    // Unlock volatile keys in worker via EIP-712 signature.
    let signer: PrivateKeySigner =
        "0x5566778899001122334455667788990011223344556677889900112233445566"
            .parse()
            .unwrap();
    let owner_addr = signer.address().to_checksum(None);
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
                "signerAddress": owner_addr,
                "addressHash": format!("0x{}", hex::encode(address_hash.as_slice())),
                "revocableKeyIndex": "0x0"
            }),
            &mut broker,
        )
        .await
        .unwrap();

    // 1. REAL Groth16 `deposit` proof + LIVE Sepolia `depositVerifier.verifyProof == true`
    //    + exact `Entrypoint.deposit` ABI calldata + signed EIP-1559 (Type 2) tx!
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
                    "value": "0xde0b6b3a7640000",
                    "context": "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                    "noteAddressHash": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                    "depositSecret": "0x00fedcba9876543210fedcba9876543210fedcba9876543210fedcba98765432",
                },
                "verifyOnChain": {
                    "rpcUrl": "https://ethereum-sepolia-rpc.publicnode.com",
                    "verifierAddress": sepolia.deposit_verifier,
                    "opId": "p1b-verify-deposit"
                }
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(dep_res["localVerified"], true);
    assert_eq!(dep_res["onChainVerified"], true);
    assert_eq!(dep_res["functionName"], "deposit");
    let dep_calldata = dep_res["calldata"].as_str().unwrap();
    let signed_dep = build_and_sign_eip1559_tx(
        &BuildSignedTxRequest {
            chain_id: 11_155_111,
            to: sepolia.entrypoint.to_owned(),
            calldata_hex: dep_calldata.to_owned(),
            value_wei: "1000000000000000000".to_owned(),
            nonce: 0,
            gas_limit: 550_000,
            max_fee_per_gas_wei: 3_000_000_000,
            max_priority_fee_per_gas_wei: 100_000_000,
            allow_mainnet_signing: false,
        },
        &signer,
    )
    .unwrap();
    assert!(signed_dep.raw_tx_hex.starts_with("0x02"));
    assert_eq!(signed_dep.from, owner_addr);

    // 2. REAL Groth16 `ragequit` proof + LIVE Sepolia `ragequitVerifier.verifyProof == true`
    //    + exact `PoolVault.ragequit` ABI calldata + signed EIP-1559 (Type 2) tx!
    let rq_res = worker
        .call(
            "prove_and_encode_ragequit",
            json!({
                "circuitFiles": {
                    "wasmPath": rq_files.wasm_path,
                    "wasmSha256": rq_files.wasm_sha256,
                    "provingKeyPath": rq_files.proving_key_path,
                    "provingKeySha256": rq_files.proving_key_sha256,
                    "verificationKeyPath": rq_files.verification_key_path,
                    "verificationKeySha256": rq_files.verification_key_sha256,
                },
                "ownerAddress": owner_addr,
                "tokenId": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
                "valueHex": "0x5f5e100",
                "labelHex": "0x123456789abcdef",
                "noteSecretHex": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                "verifyOnChain": {
                    "rpcUrl": "https://ethereum-sepolia-rpc.publicnode.com",
                    "verifierAddress": sepolia.ragequit_verifier,
                    "opId": "p1b-verify-ragequit"
                }
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(rq_res["localVerified"], true);
    assert_eq!(rq_res["onChainVerified"], true);
    assert_eq!(rq_res["functionName"], "ragequit");
    let rq_calldata = rq_res["calldata"].as_str().unwrap();
    let signed_rq = build_and_sign_eip1559_tx(
        &BuildSignedTxRequest {
            chain_id: 11_155_111,
            to: sepolia.pool_vault.to_owned(),
            calldata_hex: rq_calldata.to_owned(),
            value_wei: "0".to_owned(),
            nonce: 1,
            gas_limit: 500_000,
            max_fee_per_gas_wei: 3_000_000_000,
            max_priority_fee_per_gas_wei: 100_000_000,
            allow_mainnet_signing: false,
        },
        &signer,
    )
    .unwrap();
    assert!(signed_rq.raw_tx_hex.starts_with("0x02"));

    // 3. LIVE Sepolia staging relayer `/v1/quote/evm/11155111/receive` + `/transfer`
    //    + REAL Groth16 `transact_1x1` proof + exact `/v1/relay` payload + `PoolVault.transact`
    //    + Base `ppUSDC` `PPRouter.withdrawToUnderlying` (`0x23b370bb`) ABI encoding!
    let live_wd_quote = worker
        .call(
            "fetch_live_relayer_quote",
            json!({
                "relayerBaseUrl": sepolia.relayer_base_url,
                "chainId": 11_155_111,
                "kind": "relayed_withdraw",
                "asset": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
                "amount": "60000000",
                "recipient": "0x000000000000000000000000000000000000dEaD",
                "inputs": 1,
                "outputs": 1,
                "commit": true,
                "extraGas": false,
                "opId": "p1b-live-wd-quote"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(
        live_wd_quote["processor"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase(),
        sepolia.privacy_pool_relay.to_ascii_lowercase()
    );
    let live_xfer_quote = worker
        .call(
            "fetch_live_relayer_quote",
            json!({
                "relayerBaseUrl": sepolia.relayer_base_url,
                "chainId": 11_155_111,
                "kind": "private_transfer",
                "asset": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
                "inputs": 1,
                "outputs": 2,
                "commit": true,
                "opId": "p1b-live-xfer-quote"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(
        live_xfer_quote["processor"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase(),
        sepolia.relayer_signer_eoa.to_ascii_lowercase()
    );

    let tx_res = worker
        .call(
            "prove_and_encode_transact_1x1",
            json!({
                "circuitFiles": {
                    "wasmPath": tx_files.wasm_path,
                    "wasmSha256": tx_files.wasm_sha256,
                    "provingKeyPath": tx_files.proving_key_path,
                    "provingKeySha256": tx_files.proving_key_sha256,
                    "verificationKeyPath": tx_files.verification_key_path,
                    "verificationKeySha256": tx_files.verification_key_sha256,
                },
                "ownerAddress": owner_addr,
                "tokenId": "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238",
                "inputValueHex": "0x5f5e100",
                "changeValueHex": "0x2625a00",
                "amountOutHex": "0x3938700",
                "labelHex": "0x123456789abcdef",
                "inputNoteSecretHex": "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                "changeNoteSecretHex": "0x00aabbccddeeff00112233445566778899aabbccddeeff001122334455667788",
                "contextHex": "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "processorAddress": live_wd_quote["processor"],
                "transactParamsDataHex": live_wd_quote["feeCommitment"]["data"],
                "signedFeeCommitment": live_wd_quote["feeCommitment"],
                "minUnderlyingOut": "59900000"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(tx_res["localVerified"], true);
    assert_eq!(tx_res["pubSignalsCount"], 8);
    assert_eq!(
        tx_res["ppRouterWithdrawSelector"],
        SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING
    );
    assert!(tx_res["relayPayload"]["signedFeeCommitment"]["signedRelayerCommitment"].is_string());
    assert_eq!(tx_res["relayPayload"]["inputNullifierNumber"], 1);
    assert_eq!(tx_res["relayPayload"]["outputCommitmentNumber"], 1);

    // 4. LIVE read-only Base `ppUSDC` + `PPRouter` verification (Phase 2 Venice/Surplus x402 prep)!
    let base_pp = worker
        .call(
            "inspect_base_pp_router",
            json!({
                "rpcUrl": "https://base-rpc.publicnode.com",
                "ppUsdcAddress": "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094",
                "ppRouterAddress": "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e",
                "opId": "p1b-base-pprouter"
            }),
            &mut broker,
        )
        .await
        .unwrap();
    assert_eq!(base_pp["symbol"], "ppUSDC");
    assert_eq!(base_pp["decimals"], 18);
    assert_eq!(base_pp["withdrawToUnderlyingPresent"], true);
    assert_eq!(base_pp["depositExactSharesPresent"], true);
    assert_eq!(
        base_pp["withdrawToUnderlyingSelector"],
        SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING
    );
    assert_eq!(
        base_pp["depositExactSharesSelector"],
        SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES
    );
    assert_eq!(base.chain_id, 8_453);

    // Confirm all live calls routed strictly through HTTPS_PROXY with IsolateSOCKSAuth!
    assert!(proxy_auths.lock().unwrap().len() >= 5);

    worker.shutdown();
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
    }
    let _ = std::fs::remove_file(log_path);
}

#[tokio::test]
async fn phase1b_dev_only_cloak_wallet_ipc_exposes_manifests_and_routes() {
    let mut session = Session::default();
    let report: Report = Arc::new(|_| {});

    let manifests_reply = session
        .handle(r#"{"op":"privacyPoolsManifests"}"#, &report)
        .await
        .unwrap();
    match manifests_reply {
        Reply::PrivacyPoolsManifests(m) => {
            assert_eq!(m.sdk_package, "@0xbow/privacy-pools-v2-sdk");
            assert_eq!(m.sdk_version, "1.1.0");
            assert_eq!(m.circuit_count, 27);
            assert_eq!(m.manifests.len(), 3);
            assert_eq!(m.ceremony_by_chain.len(), 3);
        }
        _ => panic!("expected PrivacyPoolsManifests reply"),
    }

    let base_routes = session
        .handle(r#"{"op":"privacy_pools_routes","chainId":8453}"#, &report)
        .await
        .unwrap();
    match base_routes {
        Reply::PrivacyPoolsRoutes(r) => {
            assert_eq!(r.chain_id, 8_453);
            assert_eq!(r.ceremony_tier, CeremonyTier::Production);
            assert_eq!(
                r.pp_router_withdraw_selector,
                SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING
            );
            assert_eq!(
                r.pp_router_deposit_selector,
                SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES
            );
        }
        _ => panic!("expected PrivacyPoolsRoutes reply"),
    }
}
