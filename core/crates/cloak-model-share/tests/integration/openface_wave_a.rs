//! Wave A integration tests: BEP-52 `CompareCanonicalPaths` + `file tree` verification,
//! `v0.3.5` Ed25519 v2 witness hardening (`GHSA-fcjf-85w2-g7qf`), `.py` audit surfacing,
//! and `DataDirFsProbe` + same-volume atomic `rename` promotion.

use std::cmp::Ordering;
use std::fs;

use chrono::{SecondsFormat, Utc};
use cloak_core::{ModelTransferSource, SecurityProfile};
use cloak_model_share::bencode::{
    BencodeError, compare_canonical_paths, parse_v1_torrent_bytes, strip_top_level_nodes_field,
};
use cloak_model_share::coordinator::{ModelDistributionCoordinator, probe_data_dir_fs};
use cloak_model_share::openface::{
    DEFAULT_OPENFACE_MIRROR, MAX_OPENFACE_ATTESTATIONS, OPENFACE_DEFAULT_TRACKERS,
    OPENFACE_SCHEMA_VERSION, OpenFaceAttestation, OpenFaceCatalogEntry, OpenFaceManifest,
    OpenFaceWitnessCounts, audit_openface_entry, build_verified_package_from_parts,
    canonical_openface_manifest_digest, collect_local_dir_for_packing, count_openface_witnesses,
    display_witness_label, has_invalid_attestation, is_canonical_ed25519_point,
    pack_openface_hybrid_bytes, pack_openface_hybrid_files, parse_canonical_ed25519_pubkey,
    validate_openface_mirror_url, verify_openface_attestation,
};
use cloak_model_share::worker_ipc::share_worker_install_dirs;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

#[test]
fn bep52_compare_canonical_paths_matches_openface_v037_and_rejects_mismatched_tree() {
    assert_eq!(compare_canonical_paths("20231101.be/train-00000.parquet", "20231101.be-x-old/train-00000.parquet"), Ordering::Less);
    assert_eq!(compare_canonical_paths("a/z.bin", "a.txt"), Ordering::Less);
    assert_eq!(compare_canonical_paths("dir/sub/f.bin", "dir/sub-2/a.bin"), Ordering::Less);
    assert_eq!(compare_canonical_paths("dir/sub/f.bin", "dir/sub/f.bin"), Ordering::Equal);
    assert_eq!(OPENFACE_DEFAULT_TRACKERS[0], "udp://tracker.openface.co:6969/announce");

    let files: Vec<(&str, Vec<u8>)> = vec![
        ("20231101.be-x-old/train-00000-of-00001.parquet", vec![b'A'; 20_000]),
        ("20231101.be/train-00000-of-00002.parquet", vec![b'B'; 35_000]),
        ("20231101.be/train-00001-of-00002.parquet", vec![b'C'; 17_000]),
        ("20231101.be.txt", b"sibling file with prefix name".to_vec()),
        ("nested/x-1/a.bin", vec![b'D'; 1_000]),
        ("nested/x/z.bin", vec![b'E'; 1_000]),
        ("empty.txt", Vec::new()),
    ];
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, b)| (*p, b.as_slice())).collect();
    let trackers: Vec<String> = OPENFACE_DEFAULT_TRACKERS.iter().map(|s| (*s).to_string()).collect();
    let packed = pack_openface_hybrid_bytes("wikimedia--wikipedia@0cc40fd38f00", &refs, Some(16_384), &trackers, &[]).unwrap();
    assert!(packed.magnet_uri.contains("dn=wikimedia--wikipedia%400cc40fd38f00"));
    assert!(packed.magnet_uri.contains("tr=udp%3A%2F%2Ftracker.openface.co%3A6969%2Fannounce"));

    let expected_order = [
        "20231101.be/train-00000-of-00002.parquet",
        "20231101.be/train-00001-of-00002.parquet",
        "20231101.be-x-old/train-00000-of-00001.parquet",
        "20231101.be.txt",
        "empty.txt",
        "nested/x/z.bin",
        "nested/x-1/a.bin",
    ];
    let parsed = parse_v1_torrent_bytes(&packed.torrent_bytes).unwrap();
    let v1_paths: Vec<&str> = parsed.real_files().iter().map(|f| f.relative_path.as_str()).collect();
    assert_eq!(v1_paths, expected_order);

    // Disk collector + streaming packer must match in-memory packer bit-for-bit.
    let dir = tempfile::tempdir().unwrap();
    for (rel, data) in &files {
        let p = dir.path().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, data).unwrap();
    }
    let collected = collect_local_dir_for_packing(dir.path()).unwrap();
    assert_eq!(collected.iter().map(|(p, _, _)| p.as_str()).collect::<Vec<_>>(), expected_order);
    let streamed = pack_openface_hybrid_files("wikimedia--wikipedia@0cc40fd38f00", &collected, Some(16_384), &trackers, &[]).unwrap();
    assert_eq!((streamed.infohash_v1, streamed.infohash_v2), (packed.infohash_v1, packed.infohash_v2));

    // Hybrid torrent whose v1 `files` order disagrees with BEP-52 `file tree` must fail parsing.
    let mut mismatched = Vec::new();
    mismatched.extend_from_slice(b"d4:infod9:file treed1:ad1:bd0:d6:lengthi1e11:pieces root32:");
    mismatched.extend_from_slice(&[0x11u8; 32]);
    mismatched.extend_from_slice(b"eee3:a-xd1:bd0:d6:lengthi1e11:pieces root32:");
    mismatched.extend_from_slice(&[0x22u8; 32]);
    mismatched.extend_from_slice(b"eeee5:filesld6:lengthi1e4:pathl3:a-x1:beed6:lengthi1e4:pathl1:a1:beee12:meta versioni2e4:name4:demo12:piece lengthi16384e6:pieces20:");
    mismatched.extend_from_slice(&[0u8; 20]);
    mismatched.extend_from_slice(b"ee");
    assert!(matches!(parse_v1_torrent_bytes(&mismatched), Err(BencodeError::Malformed(_))));
}

#[test]
fn ed25519_v2_witness_hardening_rejects_torsion_noncanonical_replay_and_audits_python() {
    let mut manifest: OpenFaceManifest = serde_json::from_value(serde_json::json!({
        "schema_version": OPENFACE_SCHEMA_VERSION, "repo_id": "org/py-model", "repo_type": "model",
        "revision": "a".repeat(40), "upstream_url": "https://huggingface.co/org/py-model",
        "license": "apache-2.0", "tier": 1, "total_size_bytes": 128, "piece_length": 16_384,
        "infohash_v1": "1".repeat(40), "infohash_v2": "2".repeat(64), "magnet_uri": "magnet:?xt=urn:btih:1",
        "files": [{"path": "modeling_custom.py", "size_bytes": 128, "sha256": "3".repeat(64), "pieces_root": "4".repeat(64), "format": "py"}],
        "security": {"status": "safe", "has_pickle_files": false}, "created_at": "2026-12-13T12:00:00Z"
    })).unwrap();
    let digest = canonical_openface_manifest_digest(&manifest).unwrap();

    // 1. Prove `ring 0.17.14` alone accepts keyless forgery under identity point (0,1) AND y = p+1,
    //    while Cloak strictly rejects both (`GHSA-fcjf-85w2-g7qf`).
    let mut id_pub = [0u8; 32];
    id_pub[0] = 0x01;
    let mut y_ge_p_pub = [0xffu8; 32];
    y_ge_p_pub[0] = 0xee;
    y_ge_p_pub[31] = 0x7f;
    let mut keyless_sig = [0u8; 64];
    keyless_sig[0] = 0x01;
    assert!(UnparsedPublicKey::new(&ED25519, &id_pub).verify(&digest, &keyless_sig).is_ok());
    assert!(UnparsedPublicKey::new(&ED25519, &y_ge_p_pub).verify(&digest, &keyless_sig).is_ok());

    for bad_pub in [id_pub, y_ge_p_pub, [0u8; 32]] {
        assert!(!is_canonical_ed25519_point(&bad_pub));
        assert!(parse_canonical_ed25519_pubkey(&hex::encode(bad_pub)).is_none());
        let att = OpenFaceAttestation {
            witness_id: "forged".into(), public_key_hex: hex::encode(bad_pub),
            signature_hex: hex::encode(keyless_sig), signature_v2_hex: None, signed_at: manifest.created_at,
        };
        assert!(!verify_openface_attestation(&manifest, &att));
        manifest.attestations = vec![att];
        assert!(has_invalid_attestation(&manifest));
        assert_eq!(count_openface_witnesses(&manifest, &[]), OpenFaceWitnessCounts::default());
    }

    // 2. Valid v2 domain-separated attestation verifies and cryptographically binds witness_id + signed_at.
    let key = Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap();
    let pk_hex = hex::encode(key.public_key().as_ref());
    let ts = manifest.created_at.to_rfc3339_opts(SecondsFormat::Secs, true);
    let msg_v2 = format!("openface-witness-v2\nopenface-ci-witness\n{ts}\n{}", hex::encode(digest));
    let good_v2 = OpenFaceAttestation {
        witness_id: "openface-ci-witness".into(), public_key_hex: pk_hex.clone(),
        signature_hex: hex::encode(key.sign(&digest).as_ref()),
        signature_v2_hex: Some(hex::encode(key.sign(msg_v2.as_bytes()).as_ref())),
        signed_at: manifest.created_at,
    };
    assert!(verify_openface_attestation(&manifest, &good_v2));
    assert_eq!(display_witness_label(&good_v2), "openface-ci-witness");

    let mut spoofed_id = good_v2.clone();
    spoofed_id.witness_id = "openface-epyc-datasets".into();
    assert!(!verify_openface_attestation(&manifest, &spoofed_id));
    let mut spoofed_ts = good_v2.clone();
    spoofed_ts.signed_at += chrono::Duration::seconds(1);
    assert!(!verify_openface_attestation(&manifest, &spoofed_ts));

    let v1_only = OpenFaceAttestation { signature_v2_hex: None, ..good_v2.clone() };
    assert!(display_witness_label(&v1_only).ends_with("(unverified v1 label)"));

    // 3. Any invalid attestation or >32 attestations fails closed.
    manifest.attestations = vec![good_v2.clone(), spoofed_id];
    assert!(has_invalid_attestation(&manifest));
    assert_eq!(count_openface_witnesses(&manifest, &[pk_hex.as_str()]), OpenFaceWitnessCounts::default());
    manifest.attestations = vec![good_v2.clone(); MAX_OPENFACE_ATTESTATIONS + 1];
    assert!(has_invalid_attestation(&manifest));
    assert_eq!(count_openface_witnesses(&manifest, &[pk_hex.as_str()]), OpenFaceWitnessCounts::default());

    // 4. Python code (`trust_remote_code`) surfaces even when mirror claims `status: "safe"`.
    manifest.attestations = vec![good_v2];
    let entry = OpenFaceCatalogEntry {
        manifest, seeder_count: 1, tracker_seeders: 1, tracker_leechers: 0,
        health: "vulnerable".into(), verified_witnesses: 1, has_torrent_blob: true,
    };
    let audited = audit_openface_entry(DEFAULT_OPENFACE_MIRROR, &entry);
    assert!(audited.has_python_code);
    assert_eq!(audited.python_warning_files, vec!["modeling_custom.py".to_string()]);
}

#[test]
fn data_dir_fs_probe_and_same_volume_atomic_rename_promotion() {
    let tmp = tempfile::tempdir().unwrap();
    let probe = probe_data_dir_fs(tmp.path());
    #[cfg(unix)]
    assert!(probe.probed);
    assert!(probe.supports_hard_links);

    let weights = vec![0x5Au8; 32_768];
    let notice = b"Apache-2.0\n";
    let packed = pack_openface_hybrid_bytes("org--rename@111111111111", &[("LICENSE", notice), ("weights.gguf", &weights)], Some(16_384), &[], &[]).unwrap();
    let entry: OpenFaceCatalogEntry = serde_json::from_value(serde_json::json!({ "manifest": {
        "schema_version": OPENFACE_SCHEMA_VERSION, "repo_id": "org/rename", "repo_type": "model",
        "revision": "1".repeat(40), "license": "Apache-2.0", "total_size_bytes": packed.total_bytes,
        "piece_length": packed.piece_length, "infohash_v1": packed.infohash_v1, "infohash_v2": packed.infohash_v2,
        "magnet_uri": packed.magnet_uri, "files": packed.files,
        "security": { "status": "safe", "has_pickle_files": false }, "created_at": Utc::now(),
    }, "has_torrent_blob": true })).unwrap();
    let pkg = build_verified_package_from_parts(DEFAULT_OPENFACE_MIRROR, entry, packed.torrent_bytes).unwrap();

    let mut coord = ModelDistributionCoordinator::open(tmp.path()).unwrap();
    #[cfg(unix)]
    assert!(coord.fs_probe().probed);
    coord.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
    let plan = coord.plan_install(&pkg.artifact, &pkg.binding, Some(&pkg.rights), pkg.audited.trust_badge, None, true).unwrap();
    let job = coord.start_install_job("rename-1", &plan, ModelTransferSource::HttpsProvisioning, 1 << 30, true, 3600).unwrap();
    let staged_weights = job.staging_dir.join("weights.gguf");
    fs::write(&staged_weights, &weights).unwrap();
    fs::write(job.staging_dir.join("LICENSE"), notice).unwrap();
    #[cfg(unix)]
    let staged_inode = {
        use std::os::unix::fs::MetadataExt as _;
        fs::metadata(&staged_weights).unwrap().ino()
    };

    let inst = coord.commit_staged_job(&job.job_id, &pkg.artifact, &pkg.binding, &pkg.torrent_bytes, None).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(fs::metadata(inst.payload_dir.join("weights.gguf")).unwrap().ino(), staged_inode);
        assert_eq!(fs::metadata(inst.runtime_view_dir.join("weights.gguf")).unwrap().ino(), staged_inode);
    }
    assert_eq!(fs::read(inst.runtime_view_dir.join("weights.gguf")).unwrap(), weights);
}

#[test]
fn ghsa_cwwp_ipv6_ssrf_and_torrent_nodes_stripping_and_pack_secret_guard() {
    // GHSA-cwwp-h393-7c44: reject 6to4 (2002::/16), Teredo (2001::/32), and non-global IPv6 outside 2000::/3.
    for blocked in [
        "https://[2002:7f00:1::1]",
        "https://[2001:0000:4136:e378:8000:63bf:3fff:fdd2]",
        "https://[2001:db8::1]",
        "https://[4000::1]",
        "https://[fd00:ec2::254]",
        "https://[fe80::1]",
    ] {
        assert!(validate_openface_mirror_url(Some(blocked)).is_err(), "expected SSRF rejection for {blocked}");
    }
    assert!(validate_openface_mirror_url(Some("https://[2606:4700::1]")).is_ok());

    // Stripping root `nodes` preserves exact raw `info` bytes and both v1 & v2 infohashes.
    let packed = pack_openface_hybrid_bytes("org--nodes@111111111111", &[("model.gguf", b"weights-payload")], Some(16_384), &[], &[]).unwrap();
    let pl_marker = b"12:piece layers";
    let pl_pos = packed.torrent_bytes.windows(pl_marker.len()).position(|w| w == pl_marker).unwrap();
    let mut with_nodes = Vec::with_capacity(packed.torrent_bytes.len() + 32);
    with_nodes.extend_from_slice(&packed.torrent_bytes[..pl_pos]);
    with_nodes.extend_from_slice(b"5:nodesll9:127.0.0.1i6881eee");
    with_nodes.extend_from_slice(&packed.torrent_bytes[pl_pos..]);
    let before = parse_v1_torrent_bytes(&with_nodes).unwrap();
    let stripped = strip_top_level_nodes_field(&with_nodes).unwrap();
    assert_eq!(stripped, packed.torrent_bytes, "stripping root nodes must restore exact canonical metainfo");
    let after = parse_v1_torrent_bytes(&stripped).unwrap();
    assert_eq!(after.infohash_v1, before.infohash_v1);
    assert_eq!(after.infohash_v2, before.infohash_v2);
    assert_eq!(after.raw_info_sha256, before.raw_info_sha256);

    // PirateFace v0.3.1 #413: refuse packing secret/private-key files fail-closed and skip __pycache__.
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("weights.gguf"), b"ok").unwrap();
    fs::create_dir_all(dir.path().join("__pycache__")).unwrap();
    fs::write(dir.path().join("__pycache__/mod.cpython-312.pyc"), b"pyc").unwrap();
    let clean = collect_local_dir_for_packing(dir.path()).unwrap();
    assert_eq!(clean.len(), 1);
    assert_eq!(clean[0].0, "weights.gguf");
    for secret in ["id_rsa", "id_ed25519", "server.pem", "private.key", ".env", ".env.production"] {
        let sdir = tempfile::tempdir().unwrap();
        fs::write(sdir.path().join("weights.gguf"), b"ok").unwrap();
        fs::write(sdir.path().join(secret), b"secret-bytes").unwrap();
        let err = collect_local_dir_for_packing(sdir.path()).unwrap_err().to_string();
        assert!(err.contains("sensitive key or secret"), "expected secret refusal for {secret}, got: {err}");
    }
}

#[test]
fn windows_share_worker_install_dirs_resolve_bundled_binaries_in_release_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let install_dir = tmp.path().join("Regents Cloak");
    let exe = install_dir.join("regents-cloak.exe");
    let bundled = install_dir.join("binaries").join("cloak-share-worker.exe");
    let env_decoy = tmp.path().join("decoy-worker.exe");
    fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    fs::write(&exe, b"exe").unwrap();
    fs::write(&bundled, b"signed-worker").unwrap();
    fs::write(&env_decoy, b"decoy").unwrap();

    let win_dirs = share_worker_install_dirs("windows");
    assert_eq!(win_dirs.first().copied(), Some("binaries"));
    let resolved = cloak_core::resolve_sidecar_path(
        Some(&exe),
        Some(&env_decoy),
        Some(tmp.path()),
        None,
        &["cloak-share-worker.exe"],
        win_dirs,
        &["core/target/release"],
        false,
        true,
    );
    assert_eq!(resolved, Some(bundled));
}
