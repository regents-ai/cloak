use cloak_core::{
    ReceiptBundle, ReceiptBundleCheck, ReceiptId, ReceiptTime, TrustBuildPosture,
    TrustPhalaSummary, TrustReceiptEntry, sha256_hex, verify_receipt_bundle_bytes,
};

fn sample_build() -> TrustBuildPosture {
    TrustBuildPosture {
        apple_cd_hash: Some("e8d1d885569167f2fcd6e93217f4d66f3e9cf35d".into()),
        apple_team_id: Some("367G3Z7G3J".into()),
        binary_sha256: None,
        pq_key_fingerprint: None,
        release: "0.11.0".into(),
        security_profile: "Cloud allowed".into(),
    }
}

fn sample_phala_summary() -> TrustPhalaSummary {
    TrustPhalaSummary {
        app_id: "app_phala_aci_0123456789abcdef".into(),
        compose_sha256: "aaaa1111bbbb2222cccc3333dddd4444eeee5555ffff66667777888899990000".into(),
        key_id: "kid_phala_01".into(),
        keyset_digest: "1111222233334444555566667777888899990000aaaabbbbccccddddeeeeffff".into(),
        passed_at: ReceiptTime::parse("2026-12-13T18:00:00Z").unwrap(),
        receipt_id: "rcpt_phala_99887766".into(),
        repo_commit: "abcdef1234567890abcdef1234567890abcdef12".into(),
        repo_url: "https://github.com/Phala-Network/phala-cloud-aci".into(),
        request_sha256: sha256_hex(b"req"),
        response_sha256: sha256_hex(b"res"),
        served_at: ReceiptTime::parse("2026-12-13T18:00:05Z").unwrap(),
        tls_key_exchange: Some("X25519MLKEM768".into()),
        tls_protocol: Some("TLSv1.3".into()),
        upstream_hosts: vec!["tee-gpu-01.phala.network".into()],
    }
}

fn sample_phala_entry() -> TrustReceiptEntry {
    TrustReceiptEntry {
        degraded_notice: None,
        destination: "Phala · deepseek/deepseek-v3.2".into(),
        model_name: "deepseek/deepseek-v3.2".into(),
        near_signature: None,
        observation_bounds: None,
        outgoing_text_sha256: sha256_hex(b"Explain [ORG 1] enclave proof"),
        phala: Some(sample_phala_summary()),
        prior_turn_count: 0,
        provider_evidence_note: None,
        provider_name: "Phala".into(),
        receipt_id: ReceiptId::parse("33333333-4444-4555-8666-77777777cccc").unwrap(),
        replaced_kinds: vec!["ORG".into()],
        replacement_count: 1,
        restored_placeholder_count: 1,
        rewritten_locally: true,
        sent_at: ReceiptTime::parse("2026-12-13T18:00:05Z").unwrap(),
        spending_detail: "Phala account balance".into(),
        spending_method: "Phala API key".into(),
        transport: "Tor".into(),
        usage: None,
    }
}

#[test]
fn phala_summary_and_entry_serialize_in_strict_ascii_sorted_keys_order() {
    let entry = sample_phala_entry();
    let raw = serde_json::to_string(&entry).unwrap();

    // Extract top-level object key order in ReceiptEntry directly from serialized JSON.
    let entry_keys = [
        "\"destination\":",
        "\"modelName\":",
        "\"outgoingTextSHA256\":",
        "\"phala\":",
        "\"priorTurnCount\":",
        "\"providerName\":",
        "\"receiptID\":",
        "\"replacedKinds\":",
        "\"replacementCount\":",
        "\"restoredPlaceholderCount\":",
        "\"rewrittenLocally\":",
        "\"sentAt\":",
        "\"spendingDetail\":",
        "\"spendingMethod\":",
        "\"transport\":",
    ];
    let entry_pos: Vec<usize> = entry_keys.iter().map(|k| raw.find(k).unwrap()).collect();
    assert!(
        entry_pos.windows(2).all(|w| w[0] < w[1]),
        "ReceiptEntry keys must remain in strict ASCII .sortedKeys order"
    );

    let phala_raw = serde_json::to_string(entry.phala.as_ref().unwrap()).unwrap();
    let phala_keys = [
        "appId",
        "composeSha256",
        "keyId",
        "keysetDigest",
        "passedAt",
        "receiptId",
        "repoCommit",
        "repoUrl",
        "requestSha256",
        "responseSha256",
        "servedAt",
        "tlsKeyExchange",
        "tlsProtocol",
        "upstreamHosts",
    ];
    let mut sorted = phala_keys.to_vec();
    sorted.sort_unstable();
    assert_eq!(phala_keys.as_slice(), sorted.as_slice());

    let phala_pos: Vec<usize> = phala_keys
        .iter()
        .map(|k| phala_raw.find(&format!("\"{k}\":")).unwrap())
        .collect();
    assert!(
        phala_pos.windows(2).all(|w| w[0] < w[1]),
        "PhalaSummary keys must serialize in exact ASCII .sortedKeys order: {phala_raw}"
    );
}

#[test]
fn phala_receipt_bundle_verifies_intact_and_detects_phala_tampering() {
    let bundle = ReceiptBundle::build(
        vec![sample_phala_entry()],
        sample_build(),
        None,
        ReceiptTime::parse("2026-12-13T18:01:00Z").unwrap().as_datetime(),
    )
    .unwrap();
    let bytes = bundle.to_mac_pretty_json().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();

    assert_eq!(
        verify_receipt_bundle_bytes(&bytes),
        ReceiptBundleCheck::Intact {
            entry_count: 1,
            release: "0.11.0".into(),
            security_profile: "Cloud allowed".into(),
            bundle_sha256: bundle.bundle_sha256.clone(),
            verified_near_signatures: 0,
            tee_attested_model: None,
            usage_totals: Default::default(),
        }
    );

    for (from, to) in [
        ("\"repoCommit\" : \"abcdef1234567890abcdef1234567890abcdef12\"", "\"repoCommit\" : \"0000000000000000000000000000000000000000\""),
        ("\"appId\" : \"app_phala_aci_0123456789abcdef\"", "\"appId\" : \"app_phala_tampered\""),
        ("\"receiptId\" : \"rcpt_phala_99887766\"", "\"receiptId\" : \"rcpt_phala_tampered\""),
        ("\"tee-gpu-01.phala.network\"", "\"evil.example\""),
    ] {
        let tampered = text.replacen(from, to, 1);
        assert_ne!(tampered, text, "fixture mismatch for {from}");
        assert_eq!(
            verify_receipt_bundle_bytes(tampered.as_bytes()),
            ReceiptBundleCheck::Altered
        );
    }
}

#[test]
fn provider_evidence_note_serializes_in_sorted_keys_order_and_detects_tampering() {
    let mut entry = sample_phala_entry();
    entry.phala = None;
    entry.provider_name = "Engy".into();
    entry.destination = "Engy · Llama-3.3-70B-Instruct".into();
    entry.provider_evidence_note = Some(
        "TOPLOC proof received (not locally verified) — Verifying TOPLOC requires rerunning the model on suitable hardware.".into(),
    );

    let raw = serde_json::to_string(&entry).unwrap();
    let p_prior = raw.find("\"priorTurnCount\":").unwrap();
    let p_note = raw.find("\"providerEvidenceNote\":").unwrap();
    let p_name = raw.find("\"providerName\":").unwrap();
    assert!(
        p_prior < p_note && p_note < p_name,
        "providerEvidenceNote must serialize strictly between priorTurnCount and providerName: {raw}"
    );

    let bundle = ReceiptBundle::build(
        vec![entry],
        sample_build(),
        None,
        ReceiptTime::parse("2026-12-14T18:00:00Z").unwrap().as_datetime(),
    )
    .unwrap();
    let bytes = bundle.to_mac_pretty_json().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert_eq!(
        verify_receipt_bundle_bytes(&bytes),
        ReceiptBundleCheck::Intact {
            entry_count: 1,
            release: "0.11.0".into(),
            security_profile: "Cloud allowed".into(),
            bundle_sha256: bundle.bundle_sha256.clone(),
            verified_near_signatures: 0,
            tee_attested_model: None,
            usage_totals: Default::default(),
        }
    );

    let tampered = text.replacen("not locally verified", "locally verified", 1);
    assert_ne!(tampered, text);
    assert_eq!(
        verify_receipt_bundle_bytes(tampered.as_bytes()),
        ReceiptBundleCheck::Altered
    );
}
