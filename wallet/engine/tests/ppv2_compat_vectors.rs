//! Differential Rust conformance suite for `docs/0xbow-compatibility-study/vectors/ppv2-1x2-eth-vectors.json`.
mod support;
use std::{path::Path, time::Duration};
use alloy::{primitives::U256, signers::local::PrivateKeySigner};
use cloak_wallet::privacy_pools::{BrokerPolicy, PrivacyPoolsBroker, SandboxedPrivacyPoolsWorker};
use serde_json::{Value, json};
use support::{find_node_bin, sign_pp_derivation, temp_dir, worker_script_path};

const NATIVE_ETH: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
const PROCESSOR: &str = "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461";
const SENDER_PRIV: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const RECIPIENT_PRIV: &str = "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";
const WRONG_PRIV: &str = "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a";
const BN254_FR_DEC: &str = "21888242871839275222246405745257275088548364400416034343698204186575808495617";

fn dec(s: &str) -> U256 { U256::from_str_radix(s, 10).expect("valid decimal U256") }

fn check_conservation(v: &Value) {
    let (bound, p) = (U256::from(1u64) << 128, dec(BN254_FR_DEC));
    assert!(U256::from(3u64) * bound < p);
    let (x, lbl) = (dec(v["input"]["value"].as_str().unwrap()), dec(v["input"]["label"].as_str().unwrap()));
    let (y, l0) = (dec(v["outputs"][0]["value"].as_str().unwrap()), dec(v["outputs"][0]["label"].as_str().unwrap()));
    let (z, l1) = (dec(v["outputs"][1]["value"].as_str().unwrap()), dec(v["outputs"][1]["label"].as_str().unwrap()));
    let u = dec(v["amountOut"].as_str().unwrap());
    assert!(x < bound && y < bound && z < bound && u < bound);
    assert_eq!(x % p, (y + z + u) % p);
    assert_eq!(x, y + z + u);
    assert_eq!((l0, l1), (lbl, lbl));
}

#[tokio::test]
async fn ppv2_1x2_reference_vectors_match_runtime_worker_and_reject_all_adversarial_cases() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/0xbow-compatibility-study/vectors/ppv2-1x2-eth-vectors.json");
    let corpus: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!((&corpus["schema"], &corpus["scope"]["productionClaim"]), (&json!("cloak-ppv2-compat/1x2-eth-vectors/v1"), &json!(false)));
    let pos = corpus["positiveVectors"].as_array().unwrap();
    assert_eq!(pos.len(), 2);
    pos.iter().for_each(check_conservation);
    assert!(corpus["negativeVectors"].as_array().unwrap().len() >= 10);

    let (node, script, dir) = (find_node_bin(), worker_script_path(), temp_dir("ppv2-compat-vectors"));
    let mut broker = PrivacyPoolsBroker::new(BrokerPolicy::new(Duration::from_secs(10)));
    let mut sw = SandboxedPrivacyPoolsWorker::spawn(&node, &script, dir.join("sender.log")).unwrap();
    let mut rw = SandboxedPrivacyPoolsWorker::spawn(&node, &script, dir.join("recipient.log")).unwrap();
    let mut ww = SandboxedPrivacyPoolsWorker::spawn(&node, &script, dir.join("wrong.log")).unwrap();
    let (s_sig, s_addr, s_h) = sign_pp_derivation(&SENDER_PRIV.parse::<PrivateKeySigner>().unwrap());
    let (r_sig, r_addr, r_h) = sign_pp_derivation(&RECIPIENT_PRIV.parse::<PrivateKeySigner>().unwrap());
    let (w_sig, w_addr, w_h) = sign_pp_derivation(&WRONG_PRIV.parse::<PrivateKeySigner>().unwrap());
    let s_pub = sw.call("derive_account", json!({"signature": s_sig, "signerAddress": s_addr, "addressHash": s_h}), &mut broker).await.unwrap();
    let r_pub = rw.call("derive_account", json!({"signature": r_sig, "signerAddress": r_addr, "addressHash": r_h}), &mut broker).await.unwrap();
    ww.call("derive_account", json!({"signature": w_sig, "signerAddress": w_addr, "addressHash": w_h}), &mut broker).await.unwrap();
    assert_eq!(s_pub["keyFingerprintSha256"], corpus["accounts"]["senderPublicSummary"]["keyFingerprintSha256"]);
    assert_eq!(r_pub["keyFingerprintSha256"], corpus["accounts"]["recipientPublicSummary"]["keyFingerprintSha256"]);

    let base = json!({
        "ownerAddress": s_addr, "tokenId": NATIVE_ETH, "inputValueHex": "0xde0b6b3a7640000",
        "output0ValueHex": "0x58d15e176280000", "output1ValueHex": "0x853a0d2313c0000", "amountOutHex": "0x0",
        "inputLabelHex": "0x123456789abcdef0", "inputNoteSecretHex": format!("0x{}", "11".repeat(32)),
        "output0NoteSecretHex": format!("0x{}", "22".repeat(32)), "output1NoteSecretHex": format!("0x{}", "33".repeat(32)),
        "recipientAddress": r_addr, "recipientViewingPublicKey": r_pub["viewingPublicKey"],
        "processorAddress": PROCESSOR, "transactParamsDataHex": "0x", "isWithdraw": false, "createdAtTimestampHex": "0x67570000"
    });
    let live = sw.call("validate_1x2_compat_witness", base.clone(), &mut broker).await.unwrap();
    for k in ["commitment", "nullifier", "stateLeaf", "labelHash"] { assert_eq!(live["input"][k], pos[0]["input"][k]); }
    assert_eq!(live["keystoreLeaf"], pos[0]["keystoreLeaf"]);
    for i in 0..2 { assert_eq!(live["outputs"][i]["commitment"], pos[0]["outputs"][i]["commitment"]); }
    for r in ["stateRoot", "keystoreRoot", "aspRoot"] { assert_eq!(live["roots"][r], pos[0]["roots"][r]); }

    let rec = rw.call("recover_recipient_note", json!({
        "recipientAddress": r_addr, "noteData": live["noteData"][1],
        "stateLeavesHex": [live["input"]["stateLeafHex"]], "aspLeavesHex": [live["input"]["labelHashHex"]], "createdAtTimestampHex": "0x67570010"
    }), &mut broker).await.unwrap();
    assert_eq!((&rec["value"], &rec["commitment"], &rec["nullifier"], &rec["inAspTree"]),
        (&json!("600000000000000000"), &pos[0]["outputs"][1]["commitment"], &pos[0]["recipientIndependentRestoreVerified"]["recoveredNullifier"], &json!(true)));

    let mut bad_owner = base.clone(); bad_owner["overrideKeystoreLeavesHex"] = json!([live["keystoreLeafHex"]]);
    assert!(ww.call("validate_1x2_compat_witness", bad_owner, &mut broker).await.unwrap_err().message.contains("keystore_membership_violation"));

    for (patch, expected) in [
        (json!({"overrideStateLeavesHex": [format!("0x{}01", "77".repeat(31))]}), "state_membership_violation"),
        (json!({"overrideAspLeavesHex": [format!("0x{}01", "88".repeat(31))]}), "asp_membership_violation"),
        (json!({"expectedOutputCommitments": [live["outputs"][0]["commitment"], "999"]}), "output_commitment_mismatch"),
        (json!({"output1ValueHex": "0x853a0d2313c0001"}), "value_conservation_violation"),
        (json!({"inputValueHex": "0x100000000000000000000000000000000"}), "amount_bound_violation"),
        (json!({"output0ValueHex": "0xde0b6b3a7640000", "output1ValueHex": "0x0", "output1LabelHex": "0xdeadbeef"}), "label_inheritance_violation"),
        (json!({"overrideContextHex": format!("0x{}01", "55".repeat(31))}), "context_binding_violation"),
    ] {
        let mut req = base.clone();
        for (k, v) in patch.as_object().unwrap() { req[k] = v.clone(); }
        let err = sw.call("validate_1x2_compat_witness", req, &mut broker).await.unwrap_err();
        assert!(err.message.contains(expected), "expected {expected}, got {}", err.message);
    }
    let _ = std::fs::remove_dir_all(dir);
}
