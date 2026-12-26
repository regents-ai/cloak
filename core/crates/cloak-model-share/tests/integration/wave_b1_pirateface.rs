//! Wave B1 & Pirate Face integration tests:
//! - Tor `.onion` control-plane URL validation, SSRF/private-IP blocking & witness key pinning
//! - Control-plane policy enforcement (`LocalOnly + via_tor` rejected, `OfflineSession` rejected)
//! - Bounded streaming gzip catalog snapshot decompression, gzip-bomb rejection,
//!   per-entry Ed25519 verification, offline zero-egress search, and reverse SHA-256 `find`
//! - Selective quant `--include` glob filtering, companion/LICENSE retention, subset
//!   `TransportBindingV1` validation, and non-BEP-47 boundary piece safety in `ReadOnlySeedStorage`
//! - Pirate Face piece length spec, quant labels, `raw.torrent` same-origin validation,
//!   cryptographic OpenFace snapshot cross-verification (anti-forgery), and tamper rejection.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::net::Ipv4Addr;
use std::time::Duration;

use chrono::Utc;
use cloak_core::SecurityProfile;
use cloak_model_share::bencode::{build_v1_torrent_bytes, parse_v1_torrent_bytes};
use cloak_model_share::contracts::{
    RedistributionScope, TrustBadge, validate_binding_against_torrent,
};
use cloak_model_share::openface::{
    ControlPlaneContext, DEFAULT_OPENFACE_MIRROR, OPENFACE_SCHEMA_VERSION, OPENFACE_TOR_ONION_HOST,
    OPENFACE_TOR_ONION_MIRROR, OpenFaceBrowseQuery, OpenFaceCatalogEntry, OpenFaceError,
    approved_openface_witness_keys, approved_openface_witness_keys_for_transport,
    build_verified_package_with_includes, check_control_plane_policy, is_valid_tor_v3_onion_host,
    match_glob_ci, mirror_url_is_tor_onion, pack_openface_hybrid_bytes, parse_gguf_shard_family,
    select_files_for_include_patterns, validate_openface_mirror_url,
    validate_openface_mirror_url_with_tor,
};
use cloak_model_share::pirateface::{
    DEFAULT_PIRATEFACE_API, PirateFaceFileRef, PirateFaceRepoLookup, RemoteLookupStatus,
    build_pirateface_verified_package_from_parts, canonical_pirateface_piece_length,
    find_sha256_provenance, pirateface_manifest_fingerprint, summarize_quant_label,
    validate_pirateface_api_url, validate_pirateface_api_url_with_tor,
    validate_pirateface_torrent_url, verify_pirateface_expected_identity,
};
use cloak_model_share::snapshot::{
    OFFICIAL_OPENFACE_CATALOG_ID, SnapshotMeta, VerifiedSnapshotManifest,
    decompress_snapshot_bounded, find_in_local_snapshot_by_sha256, logical_catalog_id,
    parse_and_verify_snapshot, search_local_snapshot, snapshot_matches_maker,
    snapshot_matches_spotlight, sync_openface_snapshot,
};
use cloak_model_share::transport::{RqbitTransport, TransferMode, TransferSessionSpec};
use flate2::Compression;
use flate2::write::GzEncoder;

#[test]
fn tor_onion_mirror_validation_and_witness_pinning_fail_closed() {
    assert!(is_valid_tor_v3_onion_host(OPENFACE_TOR_ONION_HOST));
    assert!(!is_valid_tor_v3_onion_host("short.onion"));
    assert!(!is_valid_tor_v3_onion_host("openface.co"));
    // Base32 excludes digits 0, 1, 8, 9.
    assert!(!is_valid_tor_v3_onion_host(&format!("{}.onion", "0".repeat(56))));

    assert!(mirror_url_is_tor_onion(Some(OPENFACE_TOR_ONION_MIRROR)));
    assert!(!mirror_url_is_tor_onion(Some(DEFAULT_OPENFACE_MIRROR)));

    // Clearnet path MUST reject `.onion` URLs and MUST NOT pin official witness keys for them.
    assert!(validate_openface_mirror_url(Some(OPENFACE_TOR_ONION_MIRROR)).is_err());
    assert!(validate_openface_mirror_url_with_tor(Some(OPENFACE_TOR_ONION_MIRROR), false).is_err());
    assert!(approved_openface_witness_keys(OPENFACE_TOR_ONION_MIRROR).is_empty());
    assert!(approved_openface_witness_keys_for_transport(OPENFACE_TOR_ONION_MIRROR, false).is_empty());

    // Tor-routed path accepts the official v3 `.onion` and pins the official witness keys.
    let validated = validate_openface_mirror_url_with_tor(Some(OPENFACE_TOR_ONION_MIRROR), true).unwrap();
    assert_eq!(validated, OPENFACE_TOR_ONION_MIRROR);
    let onion_keys = approved_openface_witness_keys_for_transport(OPENFACE_TOR_ONION_MIRROR, true);
    let clearnet_keys = approved_openface_witness_keys(DEFAULT_OPENFACE_MIRROR);
    assert!(!onion_keys.is_empty());
    assert_eq!(onion_keys, clearnet_keys);

    // An arbitrary third-party v3 `.onion` is allowed over Tor but receives zero pinned official keys.
    let other_onion = format!("http://{}.onion", "a".repeat(56));
    assert_eq!(
        validate_openface_mirror_url_with_tor(Some(&other_onion), true).unwrap(),
        other_onion
    );
    assert!(approved_openface_witness_keys_for_transport(&other_onion, true).is_empty());
}

#[test]
fn control_plane_url_ssrf_and_pirateface_torrent_path_guards() {
    let ssrf_urls = [
        "https://169.254.169.254",
        "https://10.0.0.1",
        "https://172.16.0.1",
        "https://192.168.1.1",
        "https://100.64.0.1",
        "https://127.0.0.1",
        "https://[::1]",
        "https://localhost",
        "https://localhost.",
        "http://localhost.",
        "https://sub.localhost",
        "https://[::ffff:127.0.0.1]",
        "https://[::ffff:169.254.169.254]",
        "https://[::ffff:10.0.0.1]",
        "https://[fc00::1]",
        "https://[fe80::1]",
        "https://[2001:db8::1]",
        "https://router.local",
        "https://metadata.internal",
        "https://singlelabel",
    ];
    for url in ssrf_urls {
        assert!(
            validate_openface_mirror_url_with_tor(Some(url), false).is_err(),
            "openface clearnet must reject {url}"
        );
        assert!(
            validate_openface_mirror_url_with_tor(Some(url), true).is_err(),
            "openface Tor must reject {url}"
        );
        assert!(
            validate_pirateface_api_url_with_tor(Some(url), false).is_err(),
            "pirateface clearnet must reject {url}"
        );
        assert!(
            validate_pirateface_api_url_with_tor(Some(url), true).is_err(),
            "pirateface Tor must reject {url}"
        );
    }

    // Loopback `http://` is permitted ONLY for clearnet local tests, NEVER when `via_tor == true`.
    for loopback in ["http://127.0.0.1:8080", "http://[::1]:8080", "http://localhost:8080"] {
        assert!(validate_openface_mirror_url_with_tor(Some(loopback), false).is_ok());
        assert!(validate_pirateface_api_url_with_tor(Some(loopback), false).is_ok());
        assert!(
            validate_openface_mirror_url_with_tor(Some(loopback), true).is_err(),
            "openface Tor must reject loopback {loopback}"
        );
        assert!(
            validate_pirateface_api_url_with_tor(Some(loopback), true).is_err(),
            "pirateface Tor must reject loopback {loopback}"
        );
    }

    // Pirate Face API does not permit `.onion` URLs even when `via_tor == true`.
    assert!(validate_pirateface_api_url_with_tor(Some(OPENFACE_TOR_ONION_MIRROR), true).is_err());

    // `raw.torrent` relative path validation: accept strict same-origin `/api/torrents/<file>` only.
    let valid_tor = validate_pirateface_torrent_url(
        DEFAULT_PIRATEFACE_API,
        "/api/torrents/0123456789abcdef0123456789abcdef01234567.torrent",
    )
    .unwrap();
    assert_eq!(
        valid_tor,
        "https://pirateface.co/api/torrents/0123456789abcdef0123456789abcdef01234567.torrent"
    );
    let bad_rel_paths = [
        "//evil.example/api/torrents/a.torrent",
        "/api/torrents/../../etc/passwd",
        "/api/torrents/..%2fsecret",
        "/api/torrents/%2e%2e/secret",
        "/api/torrents/a.torrent@evil.example",
        "/api/torrents/a.torrent?token=1",
        "/api/torrents/a.torrent#frag",
        "/api/torrents/a\\b.torrent",
        "/api/torrents/a\nb.torrent",
        "/api/torrents/a b.torrent",
        "/api/torrents/",
        "/api/other/a.torrent",
        "https://evil.example/api/torrents/a.torrent",
    ];
    for rel in bad_rel_paths {
        assert!(
            validate_pirateface_torrent_url(DEFAULT_PIRATEFACE_API, rel).is_err(),
            "must reject unsafe Pirate Face torrent path '{rel}'"
        );
    }
}

#[test]
fn control_plane_policy_rejects_local_only_tor_and_offline_session() {
    // Strict LocalOnly (05fdec51) forbids BOTH Tor and clearnet HTTPS egress (offline snapshot remains usable).
    assert!(matches!(
        check_control_plane_policy(SecurityProfile::LocalOnly, false, true, "test"),
        Err(OpenFaceError::PolicyDenied(_))
    ));
    assert!(matches!(
        check_control_plane_policy(SecurityProfile::LocalOnly, false, false, "test"),
        Err(OpenFaceError::PolicyDenied(_))
    ));

    // AnonCloud forbids clearnet HTTPS while permitting Tor-routed (`socks5h://`) control-plane reads.
    assert!(matches!(
        check_control_plane_policy(SecurityProfile::AnonCloud, false, false, "test"),
        Err(OpenFaceError::PolicyDenied(_))
    ));
    assert!(check_control_plane_policy(SecurityProfile::AnonCloud, false, true, "test").is_ok());

    // PrivateCloud permits both clearnet and Tor control-plane reads.
    assert!(check_control_plane_policy(SecurityProfile::PrivateCloud, false, false, "test").is_ok());
    assert!(check_control_plane_policy(SecurityProfile::PrivateCloud, false, true, "test").is_ok());

    // Strict Offline Session blocks ALL control-plane network reads regardless of profile or Tor.
    for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud, SecurityProfile::PrivateCloud] {
        for via_tor in [false, true] {
            assert!(matches!(
                check_control_plane_policy(profile, true, via_tor, "test"),
                Err(OpenFaceError::PolicyDenied(_))
            ));
        }
    }
}

#[test]
fn snapshot_gzip_bomb_guard_verification_offline_search_and_sha256_find() {
    let payload = b"{\"hello\":\"openface\"}\n";
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(payload).unwrap();
    let gz = enc.finish().unwrap();
    assert_eq!(decompress_snapshot_bounded(&gz, 1024).unwrap(), payload);

    // A highly compressible 64 KiB stream must be rejected under a 4 KiB decompressed safety cap.
    let mut bomb_enc = GzEncoder::new(Vec::new(), Compression::best());
    bomb_enc.write_all(&vec![0u8; 64 * 1024]).unwrap();
    let bomb = bomb_enc.finish().unwrap();
    assert!(bomb.len() < 1024);
    assert!(matches!(
        decompress_snapshot_bounded(&bomb, 4096),
        Err(OpenFaceError::InvalidPayload(_))
    ));
    assert!(matches!(
        decompress_snapshot_bounded(&vec![b'a'; 5000], 4096),
        Err(OpenFaceError::InvalidPayload(_))
    ));

    let q4_bytes = vec![0x42u8; 20_000];
    let packed_safe = pack_openface_hybrid_bytes(
        "org--inkling-2@111111111111",
        &[("LICENSE", b"Apache-2.0\n"), ("Inkling-Q4_K_M.gguf", &q4_bytes)],
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let packed_py = pack_openface_hybrid_bytes(
        "org--py-risk@222222222222",
        &[("modeling_custom.py", b"print('hi')\n"), ("weights.bin", &[0x11u8; 512])],
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let target_sha = packed_safe
        .files
        .iter()
        .find(|f| f.path == "Inkling-Q4_K_M.gguf")
        .unwrap()
        .sha256
        .clone();

    let safe_line = serde_json::to_string(&serde_json::json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_id": "org/inkling-2",
            "repo_type": "model",
            "revision": "1".repeat(40),
            "upstream_url": "https://huggingface.co/org/inkling-2",
            "license": "Apache-2.0",
            "tier": 1,
            "summary": "Fast local coding model",
            "total_size_bytes": packed_safe.total_bytes,
            "piece_length": packed_safe.piece_length,
            "infohash_v1": packed_safe.infohash_v1,
            "infohash_v2": packed_safe.infohash_v2,
            "magnet_uri": packed_safe.magnet_uri,
            "files": packed_safe.files,
            "security": { "status": "safe", "has_pickle_files": false },
            "created_at": Utc::now()
        },
        "seeder_count": 2,
        "tracker_seeders": 2,
        "health": "endangered",
        "has_torrent_blob": true
    }))
    .unwrap();
    let py_line = serde_json::to_string(&serde_json::json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_id": "org/py-risk",
            "repo_type": "model",
            "revision": "2".repeat(40),
            "upstream_url": "https://huggingface.co/org/py-risk",
            "license": "MIT",
            "tier": 1,
            "summary": "Legacy pickle + python code",
            "total_size_bytes": packed_py.total_bytes,
            "piece_length": packed_py.piece_length,
            "infohash_v1": packed_py.infohash_v1,
            "infohash_v2": packed_py.infohash_v2,
            "magnet_uri": packed_py.magnet_uri,
            "files": packed_py.files,
            "security": { "status": "safe", "has_pickle_files": false },
            "created_at": Utc::now()
        },
        "seeder_count": 50,
        "tracker_seeders": 50,
        "health": "healthy",
        "has_torrent_blob": true
    }))
    .unwrap();
    let ndjson = format!("{safe_line}\n{py_line}\n");

    // Official OpenFace mirror MUST reject unsigned entries fail-closed.
    assert!(matches!(
        parse_and_verify_snapshot(ndjson.as_bytes(), DEFAULT_OPENFACE_MIRROR, false),
        Err(OpenFaceError::VerificationFailed(_))
    ));

    // Write local snapshot for a custom test mirror to exercise offline search + reverse SHA-256 find.
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("model-share/openface-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), ndjson.as_bytes()).unwrap();
    let meta = SnapshotMeta {
        etag: Some("\"etag-test\"".into()),
        fetched_at: Utc::now(),
        catalog_id: None,
        configured_mirror_url: None,
        source_url: "https://mirror.example.test".into(),
        via_tor: false,
        total_entries: 2,
        verified_entries: 2,
        rejected_entries: 0,
    };
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();

    // `safe_only: true` hides the `.py`/`.bin` repo and finds `org/inkling-2`.
    let res = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            query: "inkling".into(),
            health: Some("endangered".into()),
            safe_only: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(res.items.len(), 1);
    assert_eq!(res.items[0].item.repo_id, "org/inkling-2");

    // Reverse SHA-256 lookup matches exact file & repo; malformed hex fails closed.
    let hits = find_in_local_snapshot_by_sha256(tmp.path(), &target_sha).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].repo_id, "org/inkling-2");
    assert_eq!(hits[0].file_path, "Inkling-Q4_K_M.gguf");
    assert!(find_in_local_snapshot_by_sha256(tmp.path(), "not-a-sha256").is_err());
}

#[test]
fn selective_quant_include_patterns_and_subset_binding_validation() {
    assert!(match_glob_ci("*Q4_K_M*.gguf", "Inkling-2-Mini-q4_k_m.GGUF"));
    assert!(!match_glob_ci("*Q4_K_M*.gguf", "Inkling-2-Mini-Q8_0.gguf"));

    let q4 = vec![0x44u8; 20_000];
    let q8 = vec![0x88u8; 40_000];
    let mmproj = vec![0x22u8; 8_000];
    let files: Vec<(&str, &[u8])> = vec![
        ("Inkling-Q4_K_M.gguf", &q4),
        ("Inkling-Q8_0.gguf", &q8),
        ("LICENSE", b"Apache-2.0\n"),
        ("README.md", b"# Inkling\n"),
        ("config.json", b"{}"),
        ("mmproj-BF16.gguf", &mmproj),
        ("tokenizer.json", b"{}"),
    ];
    let all_paths: Vec<String> = files.iter().map(|(p, _)| (*p).to_string()).collect();

    let selected = select_files_for_include_patterns(&all_paths, &["*Q4_K_M*.gguf".into()]).unwrap();
    assert!(selected.contains("Inkling-Q4_K_M.gguf"));
    assert!(selected.contains("mmproj-BF16.gguf"));
    assert!(selected.contains("config.json"));
    assert!(selected.contains("tokenizer.json"));
    assert!(selected.contains("LICENSE"));
    assert!(selected.contains("README.md"));
    assert!(!selected.contains("Inkling-Q8_0.gguf"));

    // Unmatched pattern MUST fail closed.
    assert!(matches!(
        select_files_for_include_patterns(&all_paths, &["*IQ2_XXS*.gguf".into()]),
        Err(OpenFaceError::InvalidPayload(_))
    ));

    // Build a partial OpenFace package and confirm subset binding validation + index mapping.
    let packed = pack_openface_hybrid_bytes(
        "org--inkling-multi@333333333333",
        &files,
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let entry: OpenFaceCatalogEntry = serde_json::from_value(serde_json::json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_id": "org/inkling-multi",
            "repo_type": "model",
            "revision": "3".repeat(40),
            "license": "Apache-2.0",
            "total_size_bytes": packed.total_bytes,
            "piece_length": packed.piece_length,
            "infohash_v1": packed.infohash_v1,
            "infohash_v2": packed.infohash_v2,
            "magnet_uri": packed.magnet_uri,
            "files": packed.files,
            "security": { "status": "safe", "has_pickle_files": false },
            "created_at": Utc::now()
        },
        "has_torrent_blob": true
    }))
    .unwrap();

    let pkg = build_verified_package_with_includes(
        DEFAULT_OPENFACE_MIRROR,
        entry,
        packed.torrent_bytes,
        &["*Q4_K_M*.gguf".into()],
        false,
    )
    .unwrap();
    assert!(pkg.binding.group_id.starts_with("openface-selected-"));
    assert!(pkg.artifact.files.iter().any(|f| f.path == "Inkling-Q4_K_M.gguf"));
    assert!(pkg.artifact.files.iter().any(|f| f.path == "LICENSE"));
    assert!(!pkg.artifact.files.iter().any(|f| f.path == "Inkling-Q8_0.gguf"));
    let indices = pkg.selected_file_indices.as_ref().expect("partial package sets selected_file_indices");
    assert_eq!(indices.len(), pkg.artifact.files.len());
    for &idx in indices {
        assert!(!pkg.parsed_torrent.files[idx].is_padding);
        assert_ne!(pkg.parsed_torrent.files[idx].relative_path, "Inkling-Q8_0.gguf");
    }
    validate_binding_against_torrent(&pkg.binding, &pkg.artifact, &pkg.parsed_torrent).unwrap();

    // Tampering a mapped file length MUST fail `validate_binding_against_torrent`.
    let mut bad_binding = pkg.binding.clone();
    bad_binding.torrent_to_artifact_path_mapping[0].length_decimal = "999999".into();
    assert!(validate_binding_against_torrent(&bad_binding, &pkg.artifact, &pkg.parsed_torrent).is_err());
}

#[test]
fn pirateface_trust_badge_requires_cryptographic_snapshot_equivalence() {
    assert_eq!(canonical_pirateface_piece_length(0), 256 * 1024);
    assert_eq!(canonical_pirateface_piece_length(100 * 1024 * 1024), 256 * 1024);
    let ten_gib = 10u64 * 1024 * 1024 * 1024;
    let piece_10g = canonical_pirateface_piece_length(ten_gib);
    assert!(piece_10g.is_power_of_two());
    assert!(ten_gib.div_ceil(piece_10g) <= 2_000);
    assert_eq!(canonical_pirateface_piece_length(1024u64 * 1024 * 1024 * 1024), 256 * 1024 * 1024);

    assert_eq!(validate_pirateface_api_url(None).unwrap(), DEFAULT_PIRATEFACE_API);
    assert_eq!(validate_pirateface_api_url(Some("http://127.0.0.1:8080/")).unwrap(), "http://127.0.0.1:8080");
    assert!(validate_pirateface_api_url(Some("http://pirateface.co")).is_err());
    assert!(validate_pirateface_api_url(Some("https://user:pass@pirateface.co")).is_err());

    let label = summarize_quant_label(&[
        PirateFaceFileRef { path: "Qwen3-8B-Instruct-Q4_K_M.gguf".into(), sha256: "a".repeat(64) },
        PirateFaceFileRef { path: "Qwen3-8B-Instruct-Q8_0.gguf".into(), sha256: "b".repeat(64) },
        PirateFaceFileRef { path: "mmproj-BF16.gguf".into(), sha256: "c".repeat(64) },
    ]);
    assert_eq!(label, "Q4_K_M · Q8_0");

    let q4 = vec![0x31u8; 20_000];
    let q8 = vec![0x32u8; 24_000];
    let packed = pack_openface_hybrid_bytes(
        "OBLITERATUS--Inkling-2-Mini-OBLITERATED@444444444444",
        &[
            ("Inkling-2-Mini-Q4_K_M.gguf", &q4),
            ("Inkling-2-Mini-Q8_0.gguf", &q8),
            ("LICENSE", b"Apache-2.0\n"),
        ],
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let parsed = parse_v1_torrent_bytes(&packed.torrent_bytes).unwrap();
    let file_refs: Vec<PirateFaceFileRef> = packed
        .files
        .iter()
        .map(|f| PirateFaceFileRef { path: f.path.clone(), sha256: f.sha256.clone() })
        .collect();
    let verified_manifest = VerifiedSnapshotManifest {
        repo_id: "OBLITERATUS/Inkling-2-Mini-OBLITERATED".into(),
        revision: "4".repeat(40),
        infohash_v1: parsed.infohash_v1.clone(),
        locally_verified_witnesses: 2,
        verified_witness_labels: vec!["openface-witness-1".into(), "openface-epyc-datasets".into()],
        file_sha256s: packed
            .files
            .iter()
            .map(|f| (f.path.clone(), f.sha256.to_ascii_lowercase()))
            .collect::<BTreeMap<_, _>>(),
    };

    // `/api/home` Spotlight & Maker cross-checks require exact infohash / revision, never `repo_id` alone.
    assert!(snapshot_matches_spotlight(std::slice::from_ref(&verified_manifest), &verified_manifest.repo_id, &parsed.infohash_v1));
    assert!(!snapshot_matches_spotlight(std::slice::from_ref(&verified_manifest), &verified_manifest.repo_id, &"f".repeat(40)));
    assert!(snapshot_matches_maker(std::slice::from_ref(&verified_manifest), &verified_manifest.repo_id, &"4".repeat(40)));
    assert!(!snapshot_matches_maker(std::slice::from_ref(&verified_manifest), &verified_manifest.repo_id, &"5".repeat(40)));

    let mut lookup = PirateFaceRepoLookup {
        api_base: DEFAULT_PIRATEFACE_API.into(),
        repo_id: "OBLITERATUS/Inkling-2-Mini-OBLITERATED".into(),
        revision: "4".repeat(40),
        source: "pirateface".into(),
        status: "ready".into(),
        license: Some("Apache-2.0".into()),
        seeders: 121,
        leechers: 8,
        infohash: parsed.infohash_v1.clone(),
        magnet: packed.magnet_uri.clone(),
        torrent_url: Some(format!("{DEFAULT_PIRATEFACE_API}/api/torrents/{}.torrent", parsed.infohash_v1)),
        hf_backed: true,
        active_quant: Some("gguf".into()),
        files: file_refs,
        quants: Vec::new(),
        pickle_warning_files: Vec::new(),
        has_python_code: false,
        python_warning_files: Vec::new(),
        seeding_eligible: true,
        // Even if caller flips this bool to true, `build_pirateface_verified_package_from_parts`
        // MUST verify against `verified_snapshot_manifests` cryptographically!
        openface_witness_verified: true,
        is_official_org: false,
        typosquat_of: None,
        manifest_fingerprint: String::new(),
        note: String::new(),
    };

    // 1. Without a matching local OpenFace snapshot manifest -> stays `CommunityCatalogSha256Verified` with 0 witnesses.
    let unattested = build_pirateface_verified_package_from_parts(
        &lookup,
        packed.torrent_bytes.clone(),
        &[],
        Some("Apache-2.0"),
        &[],
    )
    .unwrap();
    assert_eq!(unattested.audited.trust_badge, TrustBadge::CommunityCatalogSha256Verified);
    assert_eq!(unattested.audited.locally_verified_witnesses, 0);
    assert_eq!(unattested.audited.valid_signature_count, 0);
    assert_eq!(unattested.rights.allowed_scope, RedistributionScope::CuratedPublicSwarm);
    validate_binding_against_torrent(&unattested.binding, &unattested.artifact, &unattested.parsed_torrent).unwrap();

    // 2. Exact `(repo_id, revision, infohash_v1, file SHA-256s)` match promotes to `OpenFaceWitnessAttested`.
    let attested = build_pirateface_verified_package_from_parts(
        &lookup,
        packed.torrent_bytes.clone(),
        &[],
        Some("Apache-2.0"),
        std::slice::from_ref(&verified_manifest),
    )
    .unwrap();
    assert_eq!(attested.audited.trust_badge, TrustBadge::OpenFaceWitnessAttested);
    assert_eq!(attested.audited.locally_verified_witnesses, 2);
    assert_eq!(attested.audited.valid_signature_count, 2);
    assert_eq!(attested.audited.verified_witness_labels.len(), 2);

    // 3. Selective quant subset matching exact `(repo_id, revision, selected file SHA-256s)` promotes cleanly.
    let partial = build_pirateface_verified_package_from_parts(
        &lookup,
        packed.torrent_bytes.clone(),
        &["*Q4_K_M*.gguf".into()],
        None,
        std::slice::from_ref(&verified_manifest),
    )
    .unwrap();
    assert_eq!(partial.audited.trust_badge, TrustBadge::OpenFaceWitnessAttested);
    assert_eq!(partial.audited.locally_verified_witnesses, 2);
    assert_eq!(partial.rights.allowed_scope, RedistributionScope::DownloadOnlyNoSeeding);
    assert!(partial.selected_file_indices.is_some());
    assert!(!partial.artifact.files.iter().any(|f| f.path == "Inkling-2-Mini-Q8_0.gguf"));
    validate_binding_against_torrent(&partial.binding, &partial.artifact, &partial.parsed_torrent).unwrap();

    // 4. Forged revision under a known OpenFace `repo_id` MUST NOT mint `OpenFaceWitnessAttested`.
    let mut forged_rev = lookup.clone();
    forged_rev.revision = "5".repeat(40);
    let rev_res = build_pirateface_verified_package_from_parts(
        &forged_rev,
        packed.torrent_bytes.clone(),
        &[],
        Some("Apache-2.0"),
        std::slice::from_ref(&verified_manifest),
    )
    .unwrap();
    assert_eq!(rev_res.audited.trust_badge, TrustBadge::CommunityCatalogSha256Verified);
    assert_eq!(rev_res.audited.locally_verified_witnesses, 0);

    // 5. Trojanized weights (altered file SHA-256) under a known OpenFace `repo_id` + matching revision
    //    MUST stay `CommunityCatalogSha256Verified` with 0 witnesses.
    let trojan_q4 = vec![0x99u8; 20_000];
    let trojan_packed = pack_openface_hybrid_bytes(
        "OBLITERATUS--Inkling-2-Mini-OBLITERATED@444444444444",
        &[
            ("Inkling-2-Mini-Q4_K_M.gguf", &trojan_q4),
            ("Inkling-2-Mini-Q8_0.gguf", &q8),
            ("LICENSE", b"Apache-2.0\n"),
        ],
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let trojan_lookup = PirateFaceRepoLookup {
        infohash: trojan_packed.infohash_v1.clone(),
        files: trojan_packed
            .files
            .iter()
            .map(|f| PirateFaceFileRef { path: f.path.clone(), sha256: f.sha256.clone() })
            .collect(),
        ..lookup.clone()
    };
    let trojan_res = build_pirateface_verified_package_from_parts(
        &trojan_lookup,
        trojan_packed.torrent_bytes,
        &["*Q4_K_M*.gguf".into()],
        Some("Apache-2.0"),
        std::slice::from_ref(&verified_manifest),
    )
    .unwrap();
    assert_eq!(trojan_res.audited.trust_badge, TrustBadge::CommunityCatalogSha256Verified);
    assert_eq!(trojan_res.audited.locally_verified_witnesses, 0);

    // 6. Full-repo torrent with altered `infohash_v1` MUST NOT mint `OpenFaceWitnessAttested`.
    let mut diff_ih_manifest = verified_manifest;
    diff_ih_manifest.infohash_v1 = "9".repeat(40);
    let diff_ih_res = build_pirateface_verified_package_from_parts(
        &lookup,
        packed.torrent_bytes.clone(),
        &[],
        Some("Apache-2.0"),
        &[diff_ih_manifest],
    )
    .unwrap();
    assert_eq!(diff_ih_res.audited.trust_badge, TrustBadge::CommunityCatalogSha256Verified);
    assert_eq!(diff_ih_res.audited.locally_verified_witnesses, 0);

    // 7. Infohash mismatch, missing file SHA-256, and short revision still fail closed.
    let mut bad_ih = lookup.clone();
    bad_ih.infohash = "f".repeat(40);
    assert!(matches!(
        build_pirateface_verified_package_from_parts(&bad_ih, packed.torrent_bytes.clone(), &[], Some("Apache-2.0"), &[]),
        Err(OpenFaceError::VerificationFailed(_))
    ));
    let mut missing_sha = lookup.clone();
    missing_sha.files.pop();
    assert!(matches!(
        build_pirateface_verified_package_from_parts(&missing_sha, packed.torrent_bytes.clone(), &[], Some("Apache-2.0"), &[]),
        Err(OpenFaceError::VerificationFailed(_))
    ));
    lookup.revision = "main".into();
    assert!(matches!(
        build_pirateface_verified_package_from_parts(&lookup, packed.torrent_bytes, &[], Some("Apache-2.0"), &[]),
        Err(OpenFaceError::VerificationFailed(_))
    ));
}

#[tokio::test]
async fn readonly_seed_storage_never_advertises_incomplete_boundary_pieces() {
    // Non-BEP-47 v1 torrent where `selected.gguf` (20,000 B) and `unselected.gguf` (20,000 B)
    // share piece 1 (`16,384..32,768`). Only `selected.gguf` is present on disk.
    let selected_bytes = vec![0xA5u8; 20_000];
    let unselected_bytes = vec![0x5Au8; 20_000];
    let torrent = build_v1_torrent_bytes(
        "boundary-test",
        &[("selected.gguf", &selected_bytes), ("unselected.gguf", &unselected_bytes)],
        16_384,
        None,
    )
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("selected.gguf"), &selected_bytes).unwrap();

    let session = RqbitTransport::start_session(TransferSessionSpec {
        mode: TransferMode::ReadOnlySeed,
        torrent_bytes: torrent,
        target_dir: dir.path().to_path_buf(),
        initial_peers: Vec::new(),
        approved_trackers: Vec::new(),
        allow_dht: false,
        upload_limit_bps: None,
        download_limit_bps: None,
        seed_listen_addr: Some((Ipv4Addr::LOCALHOST, 0).into()),
        allow_loopback_peers_for_test: true,
        only_files: Some(vec![0]),
    })
    .await
    .unwrap();

    // Wait briefly for initial hash check to verify piece 0 while rejecting boundary piece 1.
    let mut observed = session.stats();
    for _ in 0..40 {
        observed = session.stats();
        if observed.downloaded_bytes >= 16_384 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(observed.total_bytes, 20_000);
    assert!(
        observed.downloaded_bytes <= 16_384,
        "ReadOnlySeedStorage must not claim incomplete boundary piece (got {} bytes)",
        observed.downloaded_bytes
    );
    assert!(!observed.finished);
    session.stop().await;
}

#[test]
fn finding_25_split_gguf_shard_family_expansion_and_completeness() {
    assert_eq!(
        parse_gguf_shard_family("Model-Q4_K_M-00001-of-00003.gguf"),
        Some(("model-q4_k_m".into(), 1, 3))
    );
    assert_eq!(
        parse_gguf_shard_family("Q4_K_M/Model-Q4_K_M-00002-of-00003.GGUF"),
        Some(("q4_k_m/model-q4_k_m".into(), 2, 3))
    );
    assert_eq!(parse_gguf_shard_family("mmproj-model-00001-of-00002.gguf"), None);
    assert_eq!(parse_gguf_shard_family("imatrix-00001-of-00002.gguf"), None);
    assert_eq!(parse_gguf_shard_family("Model-Q4_K_M-00000-of-00003.gguf"), None);
    assert_eq!(parse_gguf_shard_family("Model-Q4_K_M-00004-of-00003.gguf"), None);
    assert_eq!(parse_gguf_shard_family("Model-Q4_K_M-00001-of-00001.gguf"), None);
    assert_eq!(parse_gguf_shard_family("Model-Q4_K_M.gguf"), None);

    let paths = vec![
        "Model-Q4_K_M-00001-of-00003.gguf".to_string(),
        "Model-Q4_K_M-00002-of-00003.gguf".to_string(),
        "Model-Q4_K_M-00003-of-00003.gguf".to_string(),
        "Model-Q8_0.gguf".to_string(),
        "mmproj-model-F16.gguf".to_string(),
        "config.json".to_string(),
        "LICENSE".to_string(),
    ];
    // Selecting ONLY shard 1 MUST automatically include shards 2 & 3 plus companions/LICENSE,
    // while excluding unrelated quants (`Model-Q8_0.gguf`).
    let selected = select_files_for_include_patterns(
        &paths,
        &["Model-Q4_K_M-00001-of-00003.gguf".to_string()],
    )
    .unwrap();
    assert!(selected.contains("Model-Q4_K_M-00001-of-00003.gguf"));
    assert!(selected.contains("Model-Q4_K_M-00002-of-00003.gguf"));
    assert!(selected.contains("Model-Q4_K_M-00003-of-00003.gguf"));
    assert!(selected.contains("mmproj-model-F16.gguf"));
    assert!(selected.contains("config.json"));
    assert!(selected.contains("LICENSE"));
    assert!(!selected.contains("Model-Q8_0.gguf"));

    // Missing sibling shard (2 of 3 absent) MUST fail closed.
    let incomplete_paths = vec![
        "Model-Q4_K_M-00001-of-00003.gguf".to_string(),
        "Model-Q4_K_M-00003-of-00003.gguf".to_string(),
        "LICENSE".to_string(),
    ];
    assert!(matches!(
        select_files_for_include_patterns(
            &incomplete_paths,
            &["Model-Q4_K_M-00001-of-00003.gguf".to_string()],
        ),
        Err(OpenFaceError::VerificationFailed(_))
    ));
}

#[tokio::test]
async fn finding_23_failover_mirror_snapshot_reopens_offline_under_primary() {
    assert_eq!(logical_catalog_id("https://openface.co", false), OFFICIAL_OPENFACE_CATALOG_ID);
    assert_eq!(logical_catalog_id("https://us.mirror.openface.co", false), OFFICIAL_OPENFACE_CATALOG_ID);
    assert_eq!(logical_catalog_id("https://nl.mirror.openface.co/", false), OFFICIAL_OPENFACE_CATALOG_ID);
    assert_eq!(logical_catalog_id("https://se.mirror.openface.co", false), OFFICIAL_OPENFACE_CATALOG_ID);
    assert_eq!(logical_catalog_id(OPENFACE_TOR_ONION_MIRROR, true), OFFICIAL_OPENFACE_CATALOG_ID);
    assert_ne!(
        logical_catalog_id("https://mirror-a.example.test", false),
        logical_catalog_id("https://mirror-b.example.test", false)
    );

    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("model-share/openface-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let offline_ctx = ControlPlaneContext {
        tor_socks_proxy: None,
        via_tor: false,
        profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
    };

    // 1. Snapshot written after failover to `us.mirror.openface.co` (even legacy meta without `catalog_id`)
    //    MUST reopen offline when the configured primary mirror is `https://openface.co`.
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), b"").unwrap();
    let failover_meta = SnapshotMeta {
        etag: Some("\"etag-us\"".into()),
        fetched_at: Utc::now(),
        catalog_id: None,
        configured_mirror_url: None,
        source_url: "https://us.mirror.openface.co".into(),
        via_tor: false,
        total_entries: 0,
        verified_entries: 0,
        rejected_entries: 0,
    };
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&failover_meta).unwrap(),
    )
    .unwrap();
    let reopened = sync_openface_snapshot(
        tmp.path(),
        Some(DEFAULT_OPENFACE_MIRROR),
        false,
        true,
        offline_ctx,
    )
    .await
    .unwrap();
    assert!(reopened.from_cache);
    assert_eq!(reopened.catalog_id, OFFICIAL_OPENFACE_CATALOG_ID);
    assert_eq!(reopened.source_url, "https://us.mirror.openface.co");

    // 2. Snapshot written over the official Tor `.onion` mirror also reopens offline under primary.
    let onion_meta = SnapshotMeta {
        etag: Some("\"etag-onion\"".into()),
        fetched_at: Utc::now(),
        catalog_id: Some(OFFICIAL_OPENFACE_CATALOG_ID.into()),
        configured_mirror_url: Some(OPENFACE_TOR_ONION_MIRROR.into()),
        source_url: OPENFACE_TOR_ONION_MIRROR.into(),
        via_tor: true,
        total_entries: 0,
        verified_entries: 0,
        rejected_entries: 0,
    };
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&onion_meta).unwrap(),
    )
    .unwrap();
    let reopened_onion = sync_openface_snapshot(
        tmp.path(),
        Some(DEFAULT_OPENFACE_MIRROR),
        false,
        true,
        offline_ctx,
    )
    .await
    .unwrap();
    assert!(reopened_onion.from_cache);
    assert!(reopened_onion.via_tor);
    assert_eq!(reopened_onion.source_url, OPENFACE_TOR_ONION_MIRROR);

    // 3. Matching the failover cache MUST still run strict official Ed25519 witness verification
    //    (rejecting unsigned entries with VerificationFailed, not silently skipping them).
    let unsigned_entry = serde_json::to_string(&serde_json::json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_type": "model",
            "repo_id": "org/unsigned-failover",
            "revision": "a".repeat(40),
            "upstream_url": "https://huggingface.co/org/unsigned-failover",
            "license": "Apache-2.0",
            "tier": 1,
            "summary": "Unsigned failover verification test",
            "piece_length": 16384,
            "total_size_bytes": 16,
            "infohash_v1": "b".repeat(40),
            "infohash_v2": "c".repeat(64),
            "magnet_uri": format!("magnet:?xt=urn:btih:{}", "b".repeat(40)),
            "files": [{ "path": "model.gguf", "size_bytes": 16, "sha256": "d".repeat(64) }],
            "security": { "status": "safe", "has_pickle_files": false, "pickle_files": [] },
            "created_at": Utc::now(),
            "attestations": []
        },
        "health": "healthy",
        "has_torrent_blob": true
    }))
    .unwrap();
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), unsigned_entry.as_bytes()).unwrap();
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&failover_meta).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        sync_openface_snapshot(tmp.path(), Some(DEFAULT_OPENFACE_MIRROR), false, true, offline_ctx).await,
        Err(OpenFaceError::VerificationFailed(_))
    ));

    // 4. Unrelated custom third-party mirrors MUST NOT match each other's cached snapshots.
    let custom_meta = SnapshotMeta {
        etag: None,
        fetched_at: Utc::now(),
        catalog_id: None,
        configured_mirror_url: None,
        source_url: "https://mirror-a.example.test".into(),
        via_tor: false,
        total_entries: 0,
        verified_entries: 0,
        rejected_entries: 0,
    };
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), b"").unwrap();
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&custom_meta).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        sync_openface_snapshot(
            tmp.path(),
            Some("https://mirror-b.example.test"),
            false,
            true,
            offline_ctx
        )
        .await,
        Err(OpenFaceError::PolicyDenied(_))
    ));
}

#[test]
fn finding_20_pirateface_download_binds_inspected_revision_and_fingerprint() {
    let files_a = vec![
        PirateFaceFileRef { path: "model-Q4_K_M.gguf".into(), sha256: "1".repeat(64) },
        PirateFaceFileRef { path: "LICENSE".into(), sha256: "2".repeat(64) },
    ];
    let files_reordered = vec![
        PirateFaceFileRef { path: "LICENSE".into(), sha256: "2".repeat(64) },
        PirateFaceFileRef { path: "model-Q4_K_M.gguf".into(), sha256: "1".repeat(64) },
    ];
    let rev = "a".repeat(40);
    let ih = "b".repeat(40);
    let fp = pirateface_manifest_fingerprint("org/model", &rev, &ih, &files_a);
    assert_eq!(fp, pirateface_manifest_fingerprint("org/model", &rev, &ih, &files_reordered));

    let lookup = PirateFaceRepoLookup {
        api_base: DEFAULT_PIRATEFACE_API.into(),
        repo_id: "org/model".into(),
        revision: rev.clone(),
        source: "pirateface".into(),
        status: "ready".into(),
        license: Some("Apache-2.0".into()),
        seeders: 100,
        leechers: 5,
        infohash: ih.clone(),
        magnet: format!("magnet:?xt=urn:btih:{ih}"),
        torrent_url: Some(format!("{DEFAULT_PIRATEFACE_API}/api/torrents/{ih}.torrent")),
        hf_backed: true,
        active_quant: Some("q4_k_m".into()),
        files: files_a,
        quants: Vec::new(),
        pickle_warning_files: Vec::new(),
        has_python_code: false,
        python_warning_files: Vec::new(),
        seeding_eligible: true,
        openface_witness_verified: false,
        is_official_org: false,
        typosquat_of: None,
        manifest_fingerprint: fp.clone(),
        note: String::new(),
    };

    verify_pirateface_expected_identity(&lookup, Some(&rev), Some(&ih), Some(&fp)).unwrap();

    // Revision drift fails closed with CatalogChanged.
    let mut drifted_rev = lookup.clone();
    drifted_rev.revision = "c".repeat(40);
    assert_eq!(
        verify_pirateface_expected_identity(&drifted_rev, Some(&rev), Some(&ih), Some(&fp)),
        Err(OpenFaceError::CatalogChanged)
    );

    // Infohash drift fails closed with CatalogChanged.
    let mut drifted_ih = lookup.clone();
    drifted_ih.infohash = "d".repeat(40);
    assert_eq!(
        verify_pirateface_expected_identity(&drifted_ih, Some(&rev), Some(&ih), Some(&fp)),
        Err(OpenFaceError::CatalogChanged)
    );

    // File SHA-256 inventory drift (same revision & infohash) fails closed with CatalogChanged.
    let mut drifted_files = lookup.clone();
    drifted_files.files[0].sha256 = "9".repeat(64);
    drifted_files.manifest_fingerprint = pirateface_manifest_fingerprint(
        &drifted_files.repo_id,
        &drifted_files.revision,
        &drifted_files.infohash,
        &drifted_files.files,
    );
    assert_eq!(
        verify_pirateface_expected_identity(&drifted_files, Some(&rev), Some(&ih), Some(&fp)),
        Err(OpenFaceError::CatalogChanged)
    );
}

#[tokio::test]
async fn finding_22_and_19_sha256_provenance_distinguishes_skipped_policy_and_unavailable() {
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("model-share/openface-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let target_sha = "7".repeat(64);
    let line = serde_json::to_string(&serde_json::json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_type": "model",
            "repo_id": "org/local-provenance",
            "revision": "a".repeat(40),
            "upstream_url": "https://huggingface.co/org/local-provenance",
            "license": "Apache-2.0",
            "tier": 1,
            "summary": "Local provenance fixture",
            "piece_length": 16384,
            "total_size_bytes": 1024,
            "infohash_v1": "b".repeat(40),
            "infohash_v2": "c".repeat(64),
            "magnet_uri": format!("magnet:?xt=urn:btih:{}", "b".repeat(40)),
            "files": [{ "path": "model-Q4_K_M.gguf", "size_bytes": 1024, "sha256": target_sha }],
            "security": { "status": "safe", "has_pickle_files": false, "pickle_files": [] },
            "created_at": Utc::now(),
            "attestations": []
        },
        "seeder_count": 5,
        "tracker_seeders": 5,
        "health": "healthy",
        "has_torrent_blob": true
    }))
    .unwrap();
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), line.as_bytes()).unwrap();
    let meta = SnapshotMeta {
        etag: None,
        fetched_at: Utc::now(),
        catalog_id: None,
        configured_mirror_url: None,
        source_url: "https://mirror.example.test".into(),
        via_tor: false,
        total_entries: 1,
        verified_entries: 1,
        rejected_entries: 0,
    };
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();

    // 1. Offline-only inspect (`include_pirateface: false`) MUST skip Pirate Face even in PrivateCloud.
    let online_ctx = ControlPlaneContext {
        tor_socks_proxy: None,
        via_tor: false,
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
    };
    let skipped = find_sha256_provenance(tmp.path(), &target_sha, false, None, online_ctx)
        .await
        .unwrap();
    assert_eq!(skipped.pirateface_status, RemoteLookupStatus::Skipped);
    assert!(skipped.pirateface_error.is_none());
    assert_eq!(skipped.openface_hits.len(), 1);
    assert!(skipped.pirateface_hits.is_empty());

    // 2. Policy denial preserves local hits and reports `PolicyDenied` rather than empty `Ok`.
    let offline_ctx = ControlPlaneContext {
        tor_socks_proxy: None,
        via_tor: false,
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: true,
    };
    let denied = find_sha256_provenance(tmp.path(), &target_sha, true, None, offline_ctx)
        .await
        .unwrap();
    assert_eq!(denied.pirateface_status, RemoteLookupStatus::PolicyDenied);
    assert!(denied.pirateface_error.as_deref().is_some_and(|e| !e.is_empty()));
    assert_eq!(denied.openface_hits.len(), 1);

    // 3. Unreachable remote endpoint (instant ECONNREFUSED on closed loopback SOCKS port) reports
    //    `Unavailable` with error details instead of being swallowed into empty `Ok`.
    let closed_port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let proxy = format!("socks5h://127.0.0.1:{closed_port}");
    let unreachable_ctx = ControlPlaneContext {
        tor_socks_proxy: Some(&proxy),
        via_tor: true,
        profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
    };
    let unavailable = find_sha256_provenance(tmp.path(), &target_sha, true, None, unreachable_ctx)
        .await
        .unwrap();
    assert_eq!(unavailable.pirateface_status, RemoteLookupStatus::Unavailable);
    assert!(unavailable.pirateface_error.as_deref().is_some_and(|e| !e.is_empty()));
    assert_eq!(unavailable.openface_hits.len(), 1);
}

#[test]
fn finding_13_local_snapshot_pagination_reaches_rows_beyond_25() {
    let tmp = tempfile::tempdir().unwrap();
    let cache_dir = tmp.path().join("model-share/openface-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let mut lines = Vec::with_capacity(60);
    for i in 1..=60u64 {
        let h1 = format!("{i:040x}");
        let h2 = format!("{i:064x}");
        let line = serde_json::to_string(&serde_json::json!({
            "manifest": {
                "schema_version": OPENFACE_SCHEMA_VERSION,
                "repo_type": "model",
                "repo_id": format!("org/model-{i:03}"),
                "revision": h1,
                "upstream_url": format!("https://huggingface.co/org/model-{i:03}"),
                "license": "Apache-2.0",
                "tier": 1,
                "summary": format!("Model {i}"),
                "piece_length": 16384,
                "total_size_bytes": 1024 * i,
                "infohash_v1": h1,
                "infohash_v2": h2,
                "magnet_uri": format!("magnet:?xt=urn:btih:{h1}"),
                "files": [{ "path": "model.gguf", "size_bytes": 1024 * i, "sha256": h2 }],
                "security": { "status": "safe", "has_pickle_files": false, "pickle_files": [] },
                "created_at": Utc::now(),
                "attestations": []
            },
            "seeder_count": 100 - i,
            "tracker_seeders": 100 - i,
            "health": "healthy",
            "has_torrent_blob": true
        }))
        .unwrap();
        lines.push(line);
    }
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), lines.join("\n").as_bytes()).unwrap();
    let meta = SnapshotMeta {
        etag: None,
        fetched_at: Utc::now(),
        catalog_id: None,
        configured_mirror_url: None,
        source_url: "https://mirror.example.test".into(),
        via_tor: false,
        total_entries: 60,
        verified_entries: 60,
        rejected_entries: 0,
    };
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();

    let p1 = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery { limit: Some(25), offset: Some(0), ..Default::default() },
    )
    .unwrap();
    assert_eq!((p1.items.len(), p1.total, p1.next_offset, p1.has_more), (25, 60, Some(25), true));

    let p2 = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery { limit: Some(25), offset: Some(25), ..Default::default() },
    )
    .unwrap();
    assert_eq!((p2.items.len(), p2.total, p2.next_offset, p2.has_more), (25, 60, Some(50), true));

    let p3 = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery { limit: Some(25), offset: Some(50), ..Default::default() },
    )
    .unwrap();
    assert_eq!((p3.items.len(), p3.total, p3.next_offset, p3.has_more), (10, 60, Some(60), false));

    let mut all_ids = std::collections::BTreeSet::new();
    for row in p1.items.into_iter().chain(p2.items).chain(p3.items) {
        all_ids.insert(row.item.repo_id);
    }
    assert_eq!(all_ids.len(), 60);
}
