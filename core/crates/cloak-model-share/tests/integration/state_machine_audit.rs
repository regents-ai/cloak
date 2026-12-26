//! Regression tests for Part 1 explicit & implicit state-machine audit fixes.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::Utc;
use cloak_core::{ModelTransferSource, SecurityProfile, jcs::canonical_jcs_bytes};
use cloak_model_share::bencode::{build_v1_torrent_bytes, parse_v1_torrent_bytes};
use cloak_model_share::contracts::{
    ArtifactContentV1, ArtifactFilePin, ArtifactSourcePin, AuthContext, DiscoveryPolicy, OriginPolicy,
    RedistributionRightsDecision, RedistributionScope, RuntimeGroupSpec, TorrentPathMappingEntry,
    TransportBindingV1, TrustBadge, derive_trust_badge,
};
use cloak_model_share::coordinator::{CoordinatorError, ModelDistributionCoordinator, TransferJobPhase};
#[cfg(unix)]
use cloak_model_share::openface::collect_local_dir_for_packing;
use cloak_model_share::runtime::ShareRuntimeManager;
use cloak_model_share::tuf_trust::{
    MetadataVerifier, TufError, TufKey, TufMetaVersionRef, TufMetadataStore, TufRoleSpec,
    TufRootMetadata, TufSignature, TufSignedEnvelope, TufSnapshotMetadata, TufTargetHash,
    TufTargetsMetadata, TufTimestampMetadata,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::Serialize;
use sha2::{Digest, Sha256};

fn kp(seed: u8) -> (Ed25519KeyPair, TufKey) {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let key = TufKey {
        key_id: format!("k-{seed}"),
        pubkey_ed25519_hex: hex::encode(pair.public_key().as_ref()),
    };
    (pair, key)
}

fn sign_env<T: Serialize>(role: &str, signed: T, signers: &[(&str, &Ed25519KeyPair)]) -> TufSignedEnvelope<T> {
    let canon = canonical_jcs_bytes(&signed).unwrap();
    let msg = [format!("regents-cloak-tuf-{role}-v1\n").as_bytes(), &canon].concat();
    let signatures = signers
        .iter()
        .map(|(id, pair)| TufSignature {
            key_id: (*id).into(),
            sig_b64: B64.encode(pair.sign(&msg).as_ref()),
        })
        .collect();
    TufSignedEnvelope { signed, signatures }
}

fn simple_artifact() -> (Vec<u8>, Vec<u8>, Vec<u8>, ArtifactContentV1, TransportBindingV1, RedistributionRightsDecision) {
    let weights = vec![9u8; 32_768];
    let notice = b"Apache License 2.0\n".to_vec();
    let torrent = build_v1_torrent_bytes("sm-audit", &[("weights.gguf", &weights), ("LICENSE", &notice)], 16_384, None).unwrap();
    let parsed = parse_v1_torrent_bytes(&torrent).unwrap();
    let art = ArtifactContentV1 {
        schema_version: 1,
        immutable_sources: vec![ArtifactSourcePin {
            kind: "huggingface".into(),
            repo_id: "org/sm-audit".into(),
            revision_sha: "593b5a2e04c8f3e4ee880263f93e0bd2901ad47f".into(),
        }],
        files: vec![
            ArtifactFilePin {
                path: "LICENSE".into(),
                size_decimal: notice.len().to_string(),
                sha256: hex::encode(Sha256::digest(&notice)),
                role: "notice".into(),
            },
            ArtifactFilePin {
                path: "weights.gguf".into(),
                size_decimal: weights.len().to_string(),
                sha256: hex::encode(Sha256::digest(&weights)),
                role: "weights".into(),
            },
        ],
        runtime_groups: vec![RuntimeGroupSpec {
            id: "gguf".into(),
            required_paths: vec!["weights.gguf".into()],
        }],
        declared_license_and_notice_paths: vec!["LICENSE".into()],
    };
    let art_id = art.artifact_id().unwrap();
    let binding = TransportBindingV1 {
        schema_version: 1,
        artifact_id: art_id.clone(),
        group_id: "gguf".into(),
        metainfo_sha256: parsed.metainfo_sha256,
        metainfo_length_decimal: parsed.metainfo_length.to_string(),
        raw_info_sha256: parsed.raw_info_sha256,
        raw_info_length_decimal: parsed.raw_info_length.to_string(),
        infohash_v1: parsed.infohash_v1,
        torrent_to_artifact_path_mapping: vec![
            TorrentPathMappingEntry {
                torrent_path: "weights.gguf".into(),
                artifact_path: "weights.gguf".into(),
                length_decimal: weights.len().to_string(),
            },
            TorrentPathMappingEntry {
                torrent_path: "LICENSE".into(),
                artifact_path: "LICENSE".into(),
                length_decimal: notice.len().to_string(),
            },
        ],
        approved_metadata_urls: vec!["https://regents.sh/cloak/catalog/sm.torrent".into()],
        approved_origin_policy: OriginPolicy {
            allowed_https_origins: vec!["https://huggingface.co".into()],
            allow_approved_cdn_redirects: true,
        },
        allowed_discovery_policy: DiscoveryPolicy {
            approved_trackers: vec![],
            allow_dht: false,
            allow_pex: false,
            allow_lsd: false,
            allow_port_mapping: false,
        },
    };
    let rights = RedistributionRightsDecision {
        schema_version: 1,
        artifact_id: art_id,
        spdx_expression: "Apache-2.0".into(),
        source_gated: false,
        evidence_urls_and_revisions: vec![
            "https://huggingface.co/org/sm-audit/commit/593b5a2e04c8f3e4ee880263f93e0bd2901ad47f".into(),
        ],
        required_notice_paths: vec!["LICENSE".into()],
        allowed_scope: RedistributionScope::CuratedPublicSwarm,
        reviewer: "regents-release".into(),
        decision_revision: 1,
    };
    (weights, notice, torrent, art, binding, rights)
}

#[test]
fn derive_trust_badge_fails_closed_when_metadata_not_fresh() {
    let stale_tuf = AuthContext {
        verified_regents_tuf_targets: true,
        verified_publisher_key_id: None,
        metadata_version: 2,
        metadata_fresh: false,
        revoked_or_blocked: false,
    };
    assert_eq!(derive_trust_badge(&stale_tuf), TrustBadge::UnknownExternalInspectOnly);

    let stale_pub = AuthContext {
        verified_regents_tuf_targets: false,
        verified_publisher_key_id: Some("pub-1".into()),
        metadata_version: 2,
        metadata_fresh: false,
        revoked_or_blocked: false,
    };
    assert_eq!(derive_trust_badge(&stale_pub), TrustBadge::UnknownExternalInspectOnly);
}

#[test]
fn bencode_rejects_hybrid_file_tree_node_mixing_leaf_and_directory() {
    let root = Sha256::digest(b"hello");
    let mut raw = Vec::new();
    raw.extend_from_slice(b"d4:infod9:file treed1:ad0:d6:lengthi5e11:pieces root32:");
    raw.extend_from_slice(&root);
    raw.extend_from_slice(b"e1:bd0:d6:lengthi5e11:pieces root32:");
    raw.extend_from_slice(&root);
    raw.extend_from_slice(
        b"eeee5:filesld6:lengthi5e4:pathl1:aee12:meta versioni2e4:name4:test12:piece lengthi16384e6:pieces20:",
    );
    raw.extend_from_slice(&[0u8; 20]);
    raw.extend_from_slice(b"ee");
    assert!(parse_v1_torrent_bytes(&raw).is_err());
}

#[cfg(unix)]
#[test]
fn openface_pack_local_dir_rejects_symlinks_and_leaves_no_wedged_jobs() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("secret.txt");
    fs::write(&outside, b"top-secret").unwrap();
    let src = tmp.path().join("model-dir");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("LICENSE"), b"Apache-2.0").unwrap();
    std::os::unix::fs::symlink(&outside, src.join("model.gguf")).unwrap();

    assert!(collect_local_dir_for_packing(&src).is_err());
    let data_dir = tmp.path().join("data");
    let mgr = ShareRuntimeManager::default();
    assert!(mgr.pack_local_dir_for_sharing(&data_dir, &src, "org/sym", &"a".repeat(40), "Apache-2.0").is_err());
    let journal = ModelDistributionCoordinator::read_journal(&data_dir).unwrap();
    assert!(journal.leases.is_empty());
}

#[test]
fn tuf_hardening_torsion_keys_root_mismatch_rotation_raw_digests_and_chain_expiry() {
    let tmp = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let future_long = (now + chrono::Duration::days(30)).to_rfc3339();
    let future_short = (now + chrono::Duration::days(5)).to_rfc3339();
    let (r1, rk1) = kp(11);
    let (op1, opk1) = kp(12);
    let (_op2, opk2) = kp(13);

    // 1. Small-order Ed25519 torsion pubkey (0,1) rejected fail-closed.
    let torsion_key = TufKey {
        key_id: "torsion".into(),
        pubkey_ed25519_hex: format!("01{}", "00".repeat(31)),
    };
    let mut tkeys = BTreeMap::new();
    tkeys.insert("torsion".into(), torsion_key);
    let mut troles = BTreeMap::new();
    troles.insert("root".into(), TufRoleSpec { key_ids: vec!["torsion".into()], threshold: 1 });
    let bad_root = TufSignedEnvelope {
        signed: TufRootMetadata {
            spec_version: "1.0".into(),
            version: 1,
            expires: future_long.clone(),
            keys: tkeys,
            roles: troles,
        },
        signatures: vec![TufSignature {
            key_id: "torsion".into(),
            sig_b64: B64.encode([0u8; 64]),
        }],
    };
    assert!(matches!(TufMetadataStore::bootstrap_or_open(tmp.path(), bad_root, now), Err(TufError::InvalidKey(_))));

    // 2. Bootstrap valid root v1 and publish raw metadata with strict SHA-256/length refs.
    let mut keys = BTreeMap::new();
    keys.insert(rk1.key_id.clone(), rk1.clone());
    keys.insert(opk1.key_id.clone(), opk1.clone());
    let mut roles = BTreeMap::new();
    roles.insert("root".into(), TufRoleSpec { key_ids: vec![rk1.key_id.clone()], threshold: 1 });
    for role in ["timestamp", "snapshot", "targets"] {
        roles.insert(role.into(), TufRoleSpec { key_ids: vec![opk1.key_id.clone()], threshold: 1 });
    }
    let root1 = sign_env(
        "root",
        TufRootMetadata {
            spec_version: "1.0".into(),
            version: 1,
            expires: future_long.clone(),
            keys: keys.clone(),
            roles: roles.clone(),
        },
        &[(&rk1.key_id, &r1)],
    );
    let mut store = TufMetadataStore::bootstrap_or_open(tmp.path(), root1, now).unwrap();

    // Equal-version differing bundled root must be rejected on reopen.
    let (r_alt, rk_alt) = kp(19);
    let mut alt_keys = BTreeMap::new();
    alt_keys.insert(rk_alt.key_id.clone(), rk_alt.clone());
    let mut alt_roles = BTreeMap::new();
    alt_roles.insert("root".into(), TufRoleSpec { key_ids: vec![rk_alt.key_id.clone()], threshold: 1 });
    let root1_alt = sign_env(
        "root",
        TufRootMetadata {
            spec_version: "1.0".into(),
            version: 1,
            expires: future_long.clone(),
            keys: alt_keys,
            roles: alt_roles,
        },
        &[(&rk_alt.key_id, &r_alt)],
    );
    assert!(matches!(TufMetadataStore::bootstrap_or_open(tmp.path(), root1_alt, now), Err(TufError::Malformed(_))));

    let payload = b"hello-target";
    let mut tmap = BTreeMap::new();
    tmap.insert(
        "a.bin".into(),
        TufTargetHash {
            sha256: hex::encode(Sha256::digest(payload)),
            length_decimal: payload.len().to_string(),
        },
    );
    let tg_raw = serde_json::to_vec(&sign_env(
        "targets",
        TufTargetsMetadata {
            spec_version: "1.0".into(),
            version: 1,
            expires: future_long.clone(),
            targets: tmap,
        },
        &[(&opk1.key_id, &op1)],
    )).unwrap();
    let mut smeta = BTreeMap::new();
    smeta.insert(
        "targets.json".into(),
        TufMetaVersionRef {
            version: 1,
            sha256: Some(hex::encode(Sha256::digest(&tg_raw))),
            length: Some(tg_raw.len() as u64),
        },
    );
    let sn_raw = serde_json::to_vec(&sign_env(
        "snapshot",
        TufSnapshotMetadata {
            spec_version: "1.0".into(),
            version: 1,
            expires: future_long.clone(),
            meta: smeta,
        },
        &[(&opk1.key_id, &op1)],
    )).unwrap();
    let ts_raw = serde_json::to_vec(&sign_env(
        "timestamp",
        TufTimestampMetadata {
            spec_version: "1.0".into(),
            version: 1,
            expires: future_short,
            snapshot: TufMetaVersionRef {
                version: 1,
                sha256: Some(hex::encode(Sha256::digest(&sn_raw))),
                length: Some(sn_raw.len() as u64),
            },
        },
        &[(&opk1.key_id, &op1)],
    )).unwrap();

    // Tampering whitespace in targets_raw changes raw wire hash and MUST fail closed!
    let mut tg_padded = tg_raw.clone();
    tg_padded.push(b' ');
    assert!(matches!(
        store.update_metadata_raw(&ts_raw, &sn_raw, &tg_padded, None, now),
        Err(TufError::InconsistentSnapshot(_))
    ));
    store.update_metadata_raw(&ts_raw, &sn_raw, &tg_raw, None, now).unwrap();
    assert!(store.verify_target_bytes("a.bin", payload, now).is_ok());

    // Chain expiry: after timestamp expires (day +6), verify_target_bytes fails even though targets expires at day +30.
    assert!(matches!(
        store.verify_target_bytes("a.bin", payload, now + chrono::Duration::days(6)),
        Err(TufError::Expired { role: "timestamp", .. })
    ));

    // Operational key rotation clears cached operational metadata immediately.
    let mut keys2 = BTreeMap::new();
    keys2.insert(rk1.key_id.clone(), rk1.clone());
    keys2.insert(opk2.key_id.clone(), opk2.clone());
    let mut roles2 = roles;
    for role in ["timestamp", "snapshot", "targets"] {
        roles2.insert(role.into(), TufRoleSpec { key_ids: vec![opk2.key_id.clone()], threshold: 1 });
    }
    let root2 = sign_env(
        "root",
        TufRootMetadata {
            spec_version: "1.0".into(),
            version: 2,
            expires: future_long,
            keys: keys2,
            roles: roles2,
        },
        &[(&rk1.key_id, &r1)],
    );
    store.rotate_root(root2, now).unwrap();
    assert!(matches!(store.verify_target_bytes("a.bin", payload, now), Err(TufError::TargetNotFound(_))));
}

#[test]
fn coordinator_unconfirmed_stop_keeps_lease_completed_is_immutable_and_step2_rolls_back_pending_txs() {
    let (weights, notice, torrent, art, binding, rights) = simple_artifact();
    let tmp = tempfile::tempdir().unwrap();
    let mut c = ModelDistributionCoordinator::open(tmp.path()).unwrap();
    c.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
    let plan = c.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();

    // Step 2 hash mismatch cleans pending_txs and returns job to Downloading so fixing staged file commits cleanly.
    let job = c.start_install_job("idem-commit", &plan, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600).unwrap();
    fs::write(job.staging_dir.join("weights.gguf"), b"corrupt").unwrap();
    fs::write(job.staging_dir.join("LICENSE"), &notice).unwrap();
    assert!(matches!(c.commit_staged_job(&job.job_id, &art, &binding, &torrent, None), Err(CoordinatorError::HashMismatch(_))));
    assert!(c.journal.pending_txs.is_empty());
    assert_eq!(c.journal.jobs[&job.job_id].phase, TransferJobPhase::Downloading);
    fs::write(job.staging_dir.join("weights.gguf"), &weights).unwrap();
    let _ = c.commit_staged_job(&job.job_id, &art, &binding, &torrent, None).unwrap();
    assert_eq!(c.journal.jobs[&job.job_id].phase, TransferJobPhase::Completed);
    c.cancel_job(&job.job_id).unwrap();
    assert_eq!(c.journal.jobs[&job.job_id].phase, TransferJobPhase::Completed);

    // Unconfirmed stop transitions job to Failed while retaining lease-job until restart recovery.
    let tmp2 = tempfile::tempdir().unwrap();
    let mut c2 = ModelDistributionCoordinator::open(tmp2.path()).unwrap();
    c2.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
    let plan2 = c2.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
    let job2 = c2.start_install_job("idem-stop", &plan2, ModelTransferSource::P2pDownload, 100 << 20, true, 3600).unwrap();
    assert!(c2.record_job_stop(&job2.job_id, false, "unconfirmed").unwrap());
    assert_eq!(c2.journal.jobs[&job2.job_id].phase, TransferJobPhase::Failed);
    assert!(c2.journal.leases.contains_key(&format!("lease-job-{}", job2.job_id)));
    assert!(matches!(c2.discard_staging(&job2.job_id), Err(CoordinatorError::Conflict(_))));
    assert!(matches!(
        c2.start_install_job("idem-stop-2", &plan2, ModelTransferSource::P2pDownload, 100 << 20, true, 3600),
        Err(CoordinatorError::Conflict(_))
    ));
    drop(c2);

    // Restart recovery clears stale lease and allows a fresh job with confirmed stop to reuse idempotency key.
    let mut c3 = ModelDistributionCoordinator::open(tmp2.path()).unwrap();
    assert!(!c3.journal.leases.contains_key(&format!("lease-job-{}", job2.job_id)));
    let job3 = c3.start_install_job("idem-reuse", &plan2, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600).unwrap();
    assert!(c3.record_job_stop(&job3.job_id, true, "user stop").unwrap());
    assert!(!c3.journal.leases.contains_key(&format!("lease-job-{}", job3.job_id)));
    let job4 = c3.start_install_job("idem-reuse", &plan2, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600).unwrap();
    assert_ne!(job4.job_id, job3.job_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runtime_synced_policy_rejects_stale_private_cloud_start_call() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(ShareRuntimeManager::default());
    mgr.sync_policy(tmp.path(), SecurityProfile::LocalOnly, false).await.unwrap();
    let err = mgr
        .start_seed_for_install(
            tmp.path().to_path_buf(),
            "inst-none".into(),
            None,
            true,
            SecurityProfile::PrivateCloud,
            false,
            true,
        )
        .await
        .unwrap_err();
    assert!(
        err.contains("LocalOnly") || err.contains("blocked") || err.contains("Policy") || err.contains("P2P"),
        "unexpected err: {err}"
    );
    assert_eq!(ModelDistributionCoordinator::read_journal(tmp.path()).unwrap().security_profile, SecurityProfile::LocalOnly);
}
