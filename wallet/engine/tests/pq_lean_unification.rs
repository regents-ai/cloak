//! Consolidated 4-Rail & Cross-Crate `LeanSPHINCS` / Daisugi EIP-8141+8250+8288 Unification Suite.
#![cfg(feature = "lean-pcs-experimental")]

mod support;

use std::{
    fs,
    sync::{Arc, Mutex},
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
    privacy_rail::{PrivacyRailKind, registered_privacy_rails},
};
use serde_json::{Value, json};
use support::{build_rpc_broker, read_http_request_async, temp_dir, write_http_json_async};
use tokio::net::TcpListener;

#[test]
fn lean_sphincs_standalone_matches_upstream_leanvm_bit_for_bit() {
    let root = Erc8499Root::from_bip39(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        "",
    ).unwrap();
    let profile = DerivationProfile::erc8499_leansphincs_primary();
    let sk_seed: [u8; 32] = root.derive_for_profile(&profile, 0, None).unwrap()[..32].try_into().unwrap();
    let msg = keccak256(b"cloak-cross-crate-lean-sphincs-parity-v5-2026-12-06").0;

    let (mut upstream, _) = LeanSphincsProvider::from_erc8499(&root, 0, profile).unwrap();
    assert!(upstream.uses_upstream_leanvm());
    let upstream_pk = upstream.public_key_bytes();
    let upstream_art = upstream.authorize_canonical_hash(&msg).unwrap();
    assert_eq!((upstream_pk.len(), upstream_art.signature_bytes.len()), (32, SIG_SIZE));

    let standalone_pk = lean_sphincs::key_gen(&sk_seed);
    let standalone_sig = lean_sphincs::sign(&sk_seed, &msg);
    assert_eq!(standalone_pk.to_bytes().as_slice(), upstream_pk.as_slice());
    assert_eq!(standalone_sig.to_bytes().as_slice(), upstream_art.signature_bytes.as_slice());

    let parsed_pk = LeanSphincsPublicKey::from_bytes(&upstream_pk.as_slice().try_into().unwrap());
    let parsed_sig = LeanSphincsSignature::from_bytes(&upstream_art.signature_bytes.as_slice().try_into().unwrap());
    assert!(lean_sphincs::verify(&parsed_pk, &msg, &parsed_sig));

    assert_eq!((EIP8141_EXPIRY_VERIFIER, DAISUGI_NATIVE_VERIFIER), (INTEROP_EXPIRY_VERIFIER, INTEROP_NATIVE_VERIFIER));
    assert_ne!(EIP8141_EXPIRY_VERIFIER, DAISUGI_NATIVE_VERIFIER);

    let rails = registered_privacy_rails();
    assert_eq!(rails.len(), 4);
    for kind in [
        PrivacyRailKind::RailgunKohakuV2,
        PrivacyRailKind::PrivacyPoolsV2Sdk,
        PrivacyRailKind::LeanSphincsFramesAccount,
        PrivacyRailKind::LeanPcsPrototypeSynthetic,
    ] {
        assert!(rails.iter().any(|r| r.kind == kind));
    }
}

#[tokio::test]
async fn frames_adapter_daisugi_demo_encodes_eip8250_8288_wrapper_strictly_through_broker() {
    let seen_methods = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_wrapper_hex = Arc::new(Mutex::new(Option::<String>::None));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (methods_bg, wrapper_bg) = (Arc::clone(&seen_methods), Arc::clone(&seen_wrapper_hex));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (methods_c, wrapper_c) = (Arc::clone(&methods_bg), Arc::clone(&wrapper_bg));
            tokio::spawn(async move {
                let Some((_, body)) = read_http_request_async(&mut stream).await else { return };
                let req: Value = serde_json::from_slice(&body).unwrap();
                let method = req["method"].as_str().unwrap_or("").to_owned();
                methods_c.lock().unwrap().push(method.clone());
                let result = match method.as_str() {
                    "eth_getCode" => json!("0x6080604052"),
                    "eth_getTransactionCount" => json!("0x0"),
                    "eth_gasPrice" => json!("0x3b9aca00"),
                    "eth_sendProofWrapper" => {
                        let raw = req["params"][0].as_str().unwrap_or("").to_owned();
                        *wrapper_c.lock().unwrap() = Some(raw.clone());
                        json!(format!("{:#x}", keccak256(hex::decode(raw.trim_start_matches("0x")).unwrap())))
                    }
                    _ => Value::Null,
                };
                write_http_json_async(&mut stream, "200 OK", &json!({"jsonrpc": "2.0", "id": 1, "result": result}).to_string()).await;
            });
        }
    });

    let rpc_url = format!("http://{addr}");
    let dir = temp_dir("cloak-daisugi-unify");
    let mut adapter = FramesAccountAdapter::new(
        DAISUGI_DEVNET_CHAIN_ID, FramesProfile::DaisugiDemo, rpc_url.clone(),
        DAISUGI_NATIVE_VERIFIER.parse().unwrap(), DAISUGI_NATIVE_FACTORY.parse().unwrap(),
        LeanSphincsAccountSigner::from_seed_daisugi([0x33; 32], B256::ZERO),
        PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &[0x55; 32]).unwrap(),
        build_rpc_broker(&rpc_url, true, 5),
    ).unwrap();

    let plan = adapter.prepare_intent(&PrepareFramesRequest {
        op_id: "op_daisugi_wrap_1".into(),
        calls: vec![FramesActionCall { target: Address::repeat_byte(0xAA), value_wei: U256::from(10_000u64), data: Vec::new(), label: "Daisugi EIP-8250/8288 wrapper send".into() }],
        atomic_batch: false, max_fee_ceiling_wei: 100_000_000_000_000_000,
    }).await.unwrap();

    let submitted = adapter.submit_daisugi_proof_wrapper(
        &plan,
        &OwnerFramesAuthorization { owner_authenticated: true, reviewed_intent_sha256: plan.approved_intent_sha256.clone(), now_unix: 1_796_600_500 },
        Vec::new(),
    ).await.unwrap();
    assert_eq!(submitted.signature_len, SIG_SIZE);

    assert!(seen_methods.lock().unwrap().contains(&"eth_sendProofWrapper".into()));
    let wrapper_hex = seen_wrapper_hex.lock().unwrap().clone().expect("eth_sendProofWrapper captured");
    assert!(hex::decode(wrapper_hex.trim_start_matches("0x")).unwrap().len() > SIG_SIZE + 128);
    assert!(adapter.broker().trace().iter().any(|t| t.scope_tag == "pp_rpc-op_daisugi_wrap_1_wrap"));
    let _ = fs::remove_dir_all(&dir);
}
