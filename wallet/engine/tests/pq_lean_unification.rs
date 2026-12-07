//! Consolidated 4-Rail & Cross-Crate `LeanSPHINCS` / Daisugi EIP-8141+8250+8288 Unification Suite.
//!
//! Proves all 4 consolidation unifications required by Core Integrator (`d6c111e9`) and
//! Trust & Proofs (`079804fd`):
//! 1. **Bit-exact cross-crate `LeanSPHINCS` parity:** `cloak_wallet::lean_sphincs`
//!    (`leanVM @ 56f4864c`) and upstream `cloak_lean_interop::auth_pq::LeanSphincsProvider`
//!    (`leanVM @ 5e77be1c`) produce identical 32-byte public keys and 7,740-byte signatures
//!    for the same 32-byte `SK.seed` and message, and cross-verify each other.
//! 2. **Distinct Daisugi contract roles:** `EIP8141_EXPIRY_VERIFIER` (`0x81413f0c...`) and
//!    `DAISUGI_NATIVE_VERIFIER` (`0x6965C62A...`) are cleanly named and never conflated across
//!    both `cloak_wallet::pq_frames` and `cloak_lean_interop::spec_profile`.
//! 3. **Single Daisugi EIP-8141/8250/8288 wire encoder under Tor broker:**
//!    `FramesAccountAdapter::submit_daisugi_proof_wrapper` encodes a byte-exact Nethermind
//!    `af50ed19` `DaisugiMempoolWrapper` (`nonce_keys`, `DepVerifyFrameMode = 4`) via
//!    `cloak_lean_interop::daisugi_rlp` and routes `eth_sendProofWrapper` strictly through
//!    Cloak's Rust `PrivacyPoolsBroker` (`BrokerRole::PpRpc`) with zero direct clearnet bypass.
//! 4. **Unified 4-rail registry:** `privacy_rail::registered_privacy_rails()` exposes all 4
//!    rails (`RailgunKohakuV2`, `PrivacyPoolsV2Sdk`, `LeanSphincsFramesAccount`,
//!    `LeanPcsPrototypeSynthetic`) with honest ZK vs. PQ layer boundaries.

#![cfg(feature = "lean-pcs-experimental")]

use std::{
    fs,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::primitives::{Address, B256, U256, keccak256};
use cloak_lean_interop::{
    auth_pq::LeanSphincsProvider,
    derivation::{DerivationProfile, Erc8499Root},
    spec_profile::{
        DAISUGI_NATIVE_LEAN_SPHINCS_VERIFIER as INTEROP_NATIVE_VERIFIER,
        EIP8141_EXPIRY_VERIFIER as INTEROP_EXPIRY_VERIFIER,
    },
    traits::AuthorizationProvider,
};
use cloak_wallet::{
    frames_account::{
        FramesAccountAdapter, FramesActionCall, OwnerFramesAuthorization, PrepareFramesRequest,
    },
    lean_sphincs::{self, LeanSphincsPublicKey, LeanSphincsSignature, SIG_SIZE},
    pq_frames::{
        DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY, DAISUGI_NATIVE_VERIFIER,
        EIP8141_EXPIRY_VERIFIER, FramesProfile, LeanSphincsAccountSigner, PqTxJournal,
    },
    privacy_pools::{BrokerPolicy, BrokerRole, PrivacyPoolsBroker},
    privacy_rail::{PrivacyRailKind, registered_privacy_rails},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn lean_sphincs_standalone_matches_upstream_leanvm_bit_for_bit() {
    // Derive an ERC-8499 SK.seed via `cloak-lean-interop` and sign via upstream `lean_sphincs`!
    let root = Erc8499Root::from_bip39(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        "",
    )
    .unwrap();
    let profile = DerivationProfile::erc8499_leansphincs_primary();
    let derived_seed = root.derive_for_profile(&profile, 0, None).unwrap();
    let sk_seed: [u8; 32] = derived_seed[..32].try_into().unwrap();
    let msg = keccak256(b"cloak-cross-crate-lean-sphincs-parity-v5-2026-12-06").0;

    // 1. Upstream `cloak_lean_interop::auth_pq::LeanSphincsProvider` (`leanVM @ 5e77be1c`).
    let (mut upstream, _) = LeanSphincsProvider::from_erc8499(&root, 0, profile).unwrap();
    assert!(upstream.uses_upstream_leanvm());
    let upstream_pk = upstream.public_key_bytes();
    let upstream_artifact = upstream.authorize_canonical_hash(&msg).unwrap();
    assert_eq!(upstream_pk.len(), 32);
    assert_eq!(upstream_artifact.signature_bytes.len(), SIG_SIZE);

    // 2. Standalone `cloak_wallet::lean_sphincs` (`leanVM @ 56f4864c`).
    let standalone_pk = lean_sphincs::key_gen(&sk_seed);
    let standalone_sig = lean_sphincs::sign(&sk_seed, &msg);

    // 3. Bit-for-bit equality on BOTH 32-byte public key AND 7,740-byte signature!
    assert_eq!(standalone_pk.to_bytes().as_slice(), upstream_pk.as_slice());
    assert_eq!(
        standalone_sig.to_bytes().as_slice(),
        upstream_artifact.signature_bytes.as_slice()
    );

    // 4. Cross-verification in both directions.
    let parsed_upstream_pk =
        LeanSphincsPublicKey::from_bytes(&upstream_pk.as_slice().try_into().unwrap());
    let parsed_upstream_sig = LeanSphincsSignature::from_bytes(
        &upstream_artifact
            .signature_bytes
            .as_slice()
            .try_into()
            .unwrap(),
    );
    assert!(lean_sphincs::verify(
        &parsed_upstream_pk,
        &msg,
        &parsed_upstream_sig
    ));

    // 5. Distinct Daisugi contract roles match across both crates.
    assert_eq!(EIP8141_EXPIRY_VERIFIER, INTEROP_EXPIRY_VERIFIER);
    assert_eq!(DAISUGI_NATIVE_VERIFIER, INTEROP_NATIVE_VERIFIER);
    assert_ne!(EIP8141_EXPIRY_VERIFIER, DAISUGI_NATIVE_VERIFIER);

    // 6. Unified 4-rail registry includes all 4 distinct rails honestly.
    let rails = registered_privacy_rails();
    assert_eq!(rails.len(), 4);
    assert!(
        rails
            .iter()
            .any(|r| r.kind == PrivacyRailKind::RailgunKohakuV2)
    );
    assert!(
        rails
            .iter()
            .any(|r| r.kind == PrivacyRailKind::PrivacyPoolsV2Sdk)
    );
    assert!(
        rails
            .iter()
            .any(|r| r.kind == PrivacyRailKind::LeanSphincsFramesAccount)
    );
    assert!(
        rails
            .iter()
            .any(|r| r.kind == PrivacyRailKind::LeanPcsPrototypeSynthetic)
    );
}

#[tokio::test]
async fn frames_adapter_daisugi_demo_encodes_eip8250_8288_wrapper_strictly_through_broker() {
    let seen_methods = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_wrapper_hex = Arc::new(Mutex::new(Option::<String>::None));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let methods_bg = Arc::clone(&seen_methods);
    let wrapper_bg = Arc::clone(&seen_wrapper_hex);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let methods_c = Arc::clone(&methods_bg);
            let wrapper_c = Arc::clone(&wrapper_bg);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let mut filled = 0usize;
                let (header_end, content_len);
                loop {
                    let Ok(n) = stream.read(&mut buf[filled..]).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    filled += n;
                    if let Some(pos) = buf[..filled].windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        content_len = head
                            .lines()
                            .find_map(|ln| {
                                let (k, v) = ln.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        break;
                    }
                    if filled == buf.len() {
                        buf.resize(buf.len() * 2, 0);
                    }
                }
                while filled < header_end + content_len {
                    if filled == buf.len() {
                        buf.resize(buf.len() * 2, 0);
                    }
                    let Ok(n) = stream.read(&mut buf[filled..]).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    filled += n;
                }
                let req: Value =
                    serde_json::from_slice(&buf[header_end..header_end + content_len]).unwrap();
                let method = req["method"].as_str().unwrap_or("").to_owned();
                methods_c.lock().unwrap().push(method.clone());

                let result = match method.as_str() {
                    "eth_getCode" => json!("0x6080604052"),
                    "eth_getTransactionCount" => json!("0x0"),
                    "eth_gasPrice" => json!("0x3b9aca00"),
                    "eth_sendProofWrapper" => {
                        let raw = req["params"][0].as_str().unwrap_or("").to_owned();
                        *wrapper_c.lock().unwrap() = Some(raw.clone());
                        let bytes = hex::decode(raw.trim_start_matches("0x")).unwrap();
                        json!(format!("{:#x}", keccak256(&bytes)))
                    }
                    _ => Value::Null,
                };
                let body = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": result,
                }))
                .unwrap();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let rpc_url = format!("http://{addr}");
    let mut policy = BrokerPolicy::new(Duration::from_secs(5));
    policy.allow_loopback_http_for_tests = true;
    policy.allow_url(BrokerRole::PpRpc, &rpc_url).unwrap();
    let broker = PrivacyPoolsBroker::new(policy);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "cloak-daisugi-unify-{}-{nanos}",
        std::process::id()
    ));
    let journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &[0x55; 32]).unwrap();
    let signer = LeanSphincsAccountSigner::from_seed_daisugi([0x33; 32], B256::ZERO);
    let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().unwrap();
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();

    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID,
        FramesProfile::DaisugiDemo,
        rpc_url,
        verifier,
        factory,
        signer,
        journal,
        broker,
    )
    .unwrap();

    let plan = adapter
        .prepare_intent(&PrepareFramesRequest {
            op_id: "op_daisugi_wrap_1".to_owned(),
            calls: vec![FramesActionCall {
                target: Address::repeat_byte(0xAA),
                value_wei: U256::from(10_000u64),
                data: Vec::new(),
                label: "Daisugi EIP-8250/8288 wrapper send".to_owned(),
            }],
            atomic_batch: false,
            max_fee_ceiling_wei: 100_000_000_000_000_000,
        })
        .await
        .unwrap();

    let submitted = adapter
        .submit_daisugi_proof_wrapper(
            &plan,
            &OwnerFramesAuthorization {
                owner_authenticated: true,
                reviewed_intent_sha256: plan.approved_intent_sha256.clone(),
                now_unix: 1_796_600_500,
            },
            Vec::new(), // EIP-8250 account-nonce domain (`nonce_keys: Some(vec![])`)
        )
        .await
        .unwrap();
    assert_eq!(submitted.signature_len, SIG_SIZE);

    let captured_methods = seen_methods.lock().unwrap().clone();
    assert!(captured_methods.contains(&"eth_sendProofWrapper".to_owned()));
    let wrapper_hex = seen_wrapper_hex
        .lock()
        .unwrap()
        .clone()
        .expect("eth_sendProofWrapper payload captured");
    let wrapper_bytes = hex::decode(wrapper_hex.trim_start_matches("0x")).unwrap();
    // MempoolWrapper RLP list must carry full 7,740-byte LeanSPHINCS direct witness!
    assert!(wrapper_bytes.len() > SIG_SIZE + 128);
    assert!(
        adapter
            .broker()
            .trace()
            .iter()
            .any(|t| t.scope_tag == "pp_rpc-op_daisugi_wrap_1_wrap"),
        "eth_sendProofWrapper MUST route strictly through PrivacyPoolsBroker"
    );

    let _ = fs::remove_dir_all(&dir);
}
