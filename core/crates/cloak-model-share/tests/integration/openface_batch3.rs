//! OpenFace Batch 3 verification suite:
//! 1. Packing Standard v1.1 (`CANONICAL_PACKING.md` v1.1) golden vectors, piece-length curve,
//!    Section 3 exclusions, structural verification, Ed25519 CanonicalDigest, cross-seed ingest,
//!    and live `librqbit` loopback interop.
//! 2. Auxiliary `-imatrix.gguf` / draft / MTP filtering (OpenFace `v0.4.6` rules) across manifest
//!    auditing, shard family parsing, selective `--include` filtering, local packing reports,
//!    adoption for chat, Ollama export, and PirateFace quant labeling.
//! 3. Post-DNS IP pinning (SSRF / DNS-rebinding defense) across `fastfetch` and control-plane
//!    clients, redirect-hop re-pinning, and Tor/offline policy invariants.

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use chrono::Utc;
use cloak_core::{ModelFileSpec, SecurityProfile};
use cloak_model_share::bencode::parse_v1_torrent_bytes;
use cloak_model_share::fastfetch::{
    FastFetchSources, FastFetchTuning, build_pinned_fastfetch_client_with_addrs,
    download_files_fastfetch_tuned, resolve_and_pin_fastfetch_target,
};
use cloak_model_share::openface::{
    DEFAULT_OPENFACE_MIRROR, OPENFACE_SCHEMA_VERSION, OpenFaceAttestation, OpenFaceBrowseQuery,
    OpenFaceCatalogEntry, OpenFaceError, OpenFaceFileEntry, OpenFaceManifest,
    OpenFaceSecurityAudit, PACKING_VERSION_V1_0, PACKING_VERSION_V1_1, PackingProfile,
    approved_openface_witness_keys, audit_openface_entry, build_verified_package_from_parts,
    canonical_openface_manifest_digest, canonical_packing_v1_1_piece_length, canonical_repo_name,
    canonical_subset_name, collect_local_dir_for_packing_with_options, count_openface_witnesses,
    detect_torrent_packing_profile, fetch_openface_browse_with_options, is_auxiliary_gguf_path,
    is_runnable_gguf_weight_path, pack_openface_hybrid_bytes,
    pack_openface_hybrid_bytes_with_profile, pack_openface_hybrid_files_with_profile,
    parse_gguf_shard_family, select_files_for_include_patterns, should_exclude_from_pack_v1_1,
    validate_openface_mirror_url, verify_torrent_packing_profile,
};
use cloak_model_share::pirateface::{PirateFaceFileRef, summarize_quant_label};
use cloak_model_share::runtime::{ShareRuntimeManager, adopt_install_for_local_chat};
use cloak_model_share::storage_interop::{
    CrossSeedMatchedFile, export_install_to_ollama, scan_local_dirs_for_cross_seed,
};
use cloak_model_share::transport::{RqbitTransport, TransferMode, TransferSessionSpec};
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use url::Url;

fn minimal_valid_gguf_bytes(arch: &str) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"GGUF");
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(&1u64.to_le_bytes());
    b.extend_from_slice(&1u64.to_le_bytes());
    let key = b"general.architecture";
    b.extend_from_slice(&(key.len() as u64).to_le_bytes());
    b.extend_from_slice(key);
    b.extend_from_slice(&8u32.to_le_bytes());
    b.extend_from_slice(&(arch.len() as u64).to_le_bytes());
    b.extend_from_slice(arch.as_bytes());
    b.resize(4096, 0);
    b
}

// ---------------------------------------------------------------------------
// 1. Packing Standard v1.1 Golden Conformance Vectors (`spec/test_vectors.json`)
// ---------------------------------------------------------------------------

#[test]
fn packing_standard_v1_0_and_v1_1_match_all_official_golden_vectors() {
    // Vector 1: v1.0 prefix-collision-directories
    let v1 = pack_openface_hybrid_bytes(
        "wikimedia--wikipedia@deadbeef1234",
        &[
            (
                "20231101.be-x-old/train-00000.parquet",
                b"belarusian-taraskievica-shard\n",
            ),
            (
                "20231101.be/train-00000.parquet",
                b"belarusian-standard-shard\n",
            ),
            ("README.md", b"# Wikipedia Snapshot\n"),
        ],
        None,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(v1.packing_version, PACKING_VERSION_V1_0);
    assert_eq!(v1.piece_length, 262_144);
    assert_eq!(v1.infohash_v1, "4c503926912c07f85a763847dc7eb6b2ad8433eb");
    assert_eq!(
        v1.infohash_v2,
        "8eae61c5aa5cc027acef54a31b4ad882aa6b8ff794603b244361f4e435fe6f36"
    );
    let p1 = parse_v1_torrent_bytes(&v1.torrent_bytes).unwrap();
    verify_torrent_packing_profile(&p1, PackingProfile::V1_0).unwrap();
    assert!(verify_torrent_packing_profile(&p1, PackingProfile::V1_1).is_err());

    // Vector 2: v1.0 sibling-dir-vs-file-and-padding
    let v2 = pack_openface_hybrid_bytes(
        "openface--vector-sibling@0123456789ab",
        &[
            ("a.txt", b"sibling file after directory a/\n"),
            ("a/z.bin", b"nested file inside directory a/\n"),
            ("sub-old/weight.bin", b"hyphenated dir after sub/\n"),
            ("sub/weight.bin", b"prefix dir before sub-old/\n"),
        ],
        None,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(v2.infohash_v1, "1490d9d07e3628f970f435d5d042b9a700ffebd4");
    assert_eq!(
        v2.infohash_v2,
        "970d452cbd09e54fc0978408f807628b16251d5813f173b9b081a5460e365545"
    );

    // Vector 3: v1.0 trailing-zero-byte-files
    let v3 = pack_openface_hybrid_bytes(
        "openface--vector-empty@abcdef012345",
        &[
            ("00-empty-leading.txt", b""),
            ("01-weights.safetensors", b"openface-non-empty-payload"),
            ("99-empty-trailing.txt", b""),
        ],
        None,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(v3.infohash_v1, "2a33962afd64f239fe7b60d6af5cbe5f283ae2da");
    assert_eq!(
        v3.infohash_v2,
        "8de742ada4fabbbca38b7725d6ccb48a92f52135da82b204c74d036c387c38fc"
    );

    // Vector 5: Packing Standard v1.1 multi-file golden vector (indexed .pad/<n>-<len> incl. final file)
    let big_b = vec![b'x'; 16_385];
    let v5 = pack_openface_hybrid_bytes_with_profile(
        &canonical_repo_name(
            "unsloth/Qwen4-35B-A3B-GGUF",
            "3ef64303abd00000000000000000000000000000",
        ),
        &[("a.txt", b"hello"), ("a/b", &big_b)],
        PackingProfile::V1_1,
        None,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(v5.packing_version, PACKING_VERSION_V1_1);
    assert_eq!(v5.piece_length, 262_144);
    assert_eq!(v5.infohash_v1, "74315edc8eadb7c1473b4d10134190175f932a36");
    assert_eq!(
        v5.infohash_v2,
        "d0ec013e7d72f63c5e181f81e1d0defffdb2a0343fb1d72621c678af412d0815"
    );
    assert_eq!(v5.files[0].path, "a/b");
    assert_eq!(
        v5.files[0].pieces_root,
        "5d7e3b4a9671335a93efe56675ef83c9c3ff053ee0bf575edda7b7af8f7d39b1"
    );
    let p5 = parse_v1_torrent_bytes(&v5.torrent_bytes).unwrap();
    assert_eq!(p5.raw_info_length, 477);
    assert_eq!(p5.padding_file_count, 2);
    let pad_paths: Vec<&str> = p5
        .files
        .iter()
        .filter(|f| f.is_padding)
        .map(|f| f.relative_path.as_str())
        .collect();
    assert_eq!(pad_paths, vec![".pad/1-245759", ".pad/2-262139"]);
    verify_torrent_packing_profile(&p5, PackingProfile::V1_1).unwrap();
    assert_eq!(detect_torrent_packing_profile(&p5), PackingProfile::V1_1);
    assert!(verify_torrent_packing_profile(&p5, PackingProfile::V1_0).is_err());

    // Streamed file packing must match in-memory v1.1 packing byte-for-byte.
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("a")).unwrap();
    fs::write(tmp.path().join("a/b"), &big_b).unwrap();
    fs::write(tmp.path().join("a.txt"), b"hello").unwrap();
    let v5_streamed = pack_openface_hybrid_files_with_profile(
        &v5.name,
        &[
            ("a.txt".into(), tmp.path().join("a.txt"), 5),
            ("a/b".into(), tmp.path().join("a/b"), big_b.len() as u64),
        ],
        PackingProfile::V1_1,
        None,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(v5_streamed.infohash_v1, v5.infohash_v1);
    assert_eq!(v5_streamed.infohash_v2, v5.infohash_v2);

    // Vector 6: Packing Standard v1.1 single-file golden vector (zero .pad entries, unpadded v1 SHA-1)
    let v6 = pack_openface_hybrid_bytes_with_profile(
        "bartowski--single-gguf@123456789abc",
        &[(
            "model-Q4_K_M.gguf",
            b"packing-standard-v1.1-single-file-payload\n",
        )],
        PackingProfile::V1_1,
        None,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(v6.piece_length, 262_144);
    assert_eq!(v6.infohash_v1, "eada3abb3398ca4d5619fa51584db235fc7d80a6");
    assert_eq!(
        v6.infohash_v2,
        "8793f686cf8aec2134233b1c4eb854e10c9d013d898378e7c130445036ebecf7"
    );
    let p6 = parse_v1_torrent_bytes(&v6.torrent_bytes).unwrap();
    assert_eq!(p6.raw_info_length, 269);
    assert_eq!(p6.padding_file_count, 0);
    verify_torrent_packing_profile(&p6, PackingProfile::V1_1).unwrap();
}

#[test]
fn packing_standard_v1_1_piece_curve_exclusions_digest_and_verification() {
    // §4 Piece-length boundary curve
    assert_eq!(canonical_packing_v1_1_piece_length(0), 256 * 1024);
    assert_eq!(canonical_packing_v1_1_piece_length(524_288_000), 256 * 1024);
    assert_eq!(canonical_packing_v1_1_piece_length(524_288_001), 512 * 1024);
    assert_eq!(
        canonical_packing_v1_1_piece_length(67_108_864_000),
        32 * 1024 * 1024
    );
    assert_eq!(
        canonical_packing_v1_1_piece_length(67_108_864_001),
        64 * 1024 * 1024
    );
    assert_eq!(
        canonical_packing_v1_1_piece_length(3_825_205_248_000),
        64 * 1024 * 1024
    );
    assert_eq!(
        canonical_packing_v1_1_piece_length(3_825_205_248_001),
        128 * 1024 * 1024
    );
    assert_eq!(
        canonical_packing_v1_1_piece_length(7_650_410_496_001),
        256 * 1024 * 1024
    );
    assert_eq!(
        canonical_packing_v1_1_piece_length(u64::MAX),
        256 * 1024 * 1024
    );

    // §2 Canonical naming
    assert_eq!(
        canonical_subset_name(
            "org/repo",
            "Q4_K_M",
            "0123456789abcdef0123456789abcdef01234567"
        ),
        "org--repo--Q4_K_M@0123456789ab"
    );
    assert_eq!(
        canonical_subset_name("org/repo", "", "0123456789abcdef0123456789abcdef01234567"),
        "org--repo@0123456789ab"
    );

    // §3 Exclusions
    for excluded in [
        ".git/HEAD",
        "sub/.git/config",
        ".DS_Store",
        "nested/.hidden",
        "pkg/__pycache__/mod.pyc",
        "id_rsa",
        "id_rsa.pub",
        "Thumbs.db",
        "openface.manifest.v1.json",
        "cert.pem",
        "priv.KEY",
        "model.gguf.part",
        "download.tmp",
        "weights.incomplete",
        "repo.openface.torrent",
    ] {
        assert!(
            should_exclude_from_pack_v1_1(excluded),
            "should exclude {excluded}"
        );
    }
    for kept in [
        "config.json",
        "README.md",
        "model-Q4_K_M.gguf",
        "sub/weights.safetensors",
    ] {
        assert!(!should_exclude_from_pack_v1_1(kept), "should keep {kept}");
    }

    // Packing v1.1 manifest packing_version is covered by Ed25519 CanonicalDigest.
    let packed_v1_1 = pack_openface_hybrid_bytes_with_profile(
        "org--digest-v11@111111111111",
        &[
            ("LICENSE", b"MIT\n"),
            ("model-Q4_K_M.gguf", &vec![5u8; 20_000]),
        ],
        PackingProfile::V1_1,
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let key = Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap();
    let pub_hex = hex::encode(key.public_key().as_ref());
    let mut manifest = OpenFaceManifest {
        schema_version: OPENFACE_SCHEMA_VERSION.into(),
        packing_version: PACKING_VERSION_V1_1.into(),
        repo_id: "org/digest-v11".into(),
        repo_type: "model".into(),
        revision: "1".repeat(40),
        subset: String::new(),
        include_prefixes: vec![],
        part_index: 0,
        part_total: 0,
        upstream_url: "https://huggingface.co/org/digest-v11".into(),
        license: "MIT".into(),
        tier: 1,
        tags: vec![],
        summary: String::new(),
        total_size_bytes: packed_v1_1.total_bytes,
        piece_length: packed_v1_1.piece_length,
        infohash_v1: packed_v1_1.infohash_v1.clone(),
        infohash_v2: packed_v1_1.infohash_v2.clone(),
        magnet_uri: packed_v1_1.magnet_uri.clone(),
        webseeds: vec![],
        trackers: vec![],
        files: packed_v1_1.files.clone(),
        security: OpenFaceSecurityAudit::for_local_paths(["LICENSE", "model-Q4_K_M.gguf"]),
        attestations: vec![],
        created_at: Utc::now(),
    };
    let d_v11 = canonical_openface_manifest_digest(&manifest).unwrap();
    manifest.attestations.push(OpenFaceAttestation {
        witness_id: "test-v11-witness".into(),
        public_key_hex: pub_hex.clone(),
        signature_hex: hex::encode(key.sign(&d_v11).as_ref()),
        signature_v2_hex: None,
        signed_at: manifest.created_at,
    });
    let counts = count_openface_witnesses(&manifest, &[pub_hex.as_str()]);
    assert_eq!(counts.valid_signatures, 1);
    assert_eq!(counts.trusted_witnesses, 1);

    // Changing packing_version invalidates the Ed25519 signature immediately.
    let mut tampered = manifest.clone();
    tampered.packing_version = PACKING_VERSION_V1_0.into();
    assert_eq!(
        count_openface_witnesses(&tampered, &[pub_hex.as_str()]).valid_signatures,
        0
    );

    // Building a verified package with a v1.0 torrent while manifest declares 1.1 is rejected.
    let packed_v1_0 = pack_openface_hybrid_bytes(
        "org--digest-v11@111111111111",
        &[
            ("LICENSE", b"MIT\n"),
            ("model-Q4_K_M.gguf", &vec![5u8; 20_000]),
        ],
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let mut mismatched = manifest.clone();
    mismatched.infohash_v1 = packed_v1_0.infohash_v1;
    mismatched.infohash_v2 = packed_v1_0.infohash_v2;
    let entry_mismatch = OpenFaceCatalogEntry {
        manifest: mismatched,
        seeder_count: 1,
        tracker_seeders: 1,
        tracker_leechers: 0,
        health: "healthy".into(),
        verified_witnesses: 0,
        has_torrent_blob: true,
    };
    assert!(
        build_verified_package_from_parts(
            DEFAULT_OPENFACE_MIRROR,
            entry_mismatch,
            packed_v1_0.torrent_bytes,
        )
        .is_err(),
        "manifest declaring packing_version 1.1 must reject a v1.0-padded torrent"
    );

    // Official v0.5.0 HTTPS mirror domains (.fi, .cx) are recognized for witness keys & mirror URLs.
    for mirror in [
        "https://openface.co",
        "https://openface.fi",
        "https://openface.cx",
    ] {
        assert_eq!(validate_openface_mirror_url(Some(mirror)).unwrap(), mirror);
        assert!(!approved_openface_witness_keys(mirror).is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packing_standard_v1_1_interops_with_librqbit_and_cross_seed_ingest() {
    let cfg = br#"{"architectures":["Qwen3ForCausalLM"]}"#.to_vec();
    let weights: Vec<u8> = (0..40_000usize)
        .map(|i| ((i * 29 + 7) % 251) as u8)
        .collect();
    let lic = b"Apache-2.0\n".to_vec();
    let rev = "2".repeat(40);
    let packed = pack_openface_hybrid_bytes_with_profile(
        &canonical_repo_name("org/qwen-v11", &rev),
        &[
            ("config.json", &cfg),
            ("LICENSE", &lic),
            ("model-Q4_K_M.gguf", &weights),
        ],
        PackingProfile::V1_1,
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let parsed = parse_v1_torrent_bytes(&packed.torrent_bytes).unwrap();
    assert_eq!(
        parsed.padding_file_count, 3,
        "v1.1 multi-file pads all 3 unaligned files"
    );
    verify_torrent_packing_profile(&parsed, PackingProfile::V1_1).unwrap();

    // 1. Live librqbit loopback transfer (zero upload, no .pad on disk).
    let seed_dir = tempfile::tempdir().unwrap();
    fs::write(seed_dir.path().join("config.json"), &cfg).unwrap();
    fs::write(seed_dir.path().join("LICENSE"), &lic).unwrap();
    fs::write(seed_dir.path().join("model-Q4_K_M.gguf"), &weights).unwrap();
    let seeder = RqbitTransport::start_session(TransferSessionSpec {
        mode: TransferMode::ReadOnlySeed,
        torrent_bytes: packed.torrent_bytes.clone(),
        target_dir: seed_dir.path().to_path_buf(),
        initial_peers: vec![],
        approved_trackers: vec![],
        allow_dht: false,
        upload_limit_bps: None,
        download_limit_bps: None,
        seed_listen_addr: Some((Ipv4Addr::LOCALHOST, 0).into()),
        allow_loopback_peers_for_test: true,
        only_files: None,
    })
    .await
    .unwrap();
    for _ in 0..80 {
        if seeder.stats().finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let dl_dir = tempfile::tempdir().unwrap();
    let dl = RqbitTransport::start_session(TransferSessionSpec {
        mode: TransferMode::DownloadNoUpload,
        torrent_bytes: packed.torrent_bytes.clone(),
        target_dir: dl_dir.path().to_path_buf(),
        initial_peers: vec![seeder.listen_addr().unwrap()],
        approved_trackers: vec![],
        allow_dht: false,
        upload_limit_bps: None,
        download_limit_bps: None,
        seed_listen_addr: None,
        allow_loopback_peers_for_test: true,
        only_files: None,
    })
    .await
    .unwrap();
    let stats = dl
        .wait_until_completed(Duration::from_secs(20))
        .await
        .unwrap();
    assert!(stats.finished && stats.uploaded_bytes == 0);
    assert_eq!(
        fs::read(dl_dir.path().join("model-Q4_K_M.gguf")).unwrap(),
        weights
    );
    assert!(!dl_dir.path().join(".pad").exists());
    dl.stop().await;
    seeder.stop().await;

    // 2. Cross-seed scan + ingest for a v1.1 snapshot entry (also ignores any stray .pad dir).
    let data_dir = tempfile::tempdir().unwrap();
    let cache_dir = data_dir.path().join("model-share/openface-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let entry = OpenFaceCatalogEntry {
        manifest: OpenFaceManifest {
            schema_version: OPENFACE_SCHEMA_VERSION.into(),
            packing_version: PACKING_VERSION_V1_1.into(),
            repo_id: "org/qwen-v11".into(),
            repo_type: "model".into(),
            revision: rev,
            subset: String::new(),
            include_prefixes: vec![],
            part_index: 0,
            part_total: 0,
            upstream_url: "https://huggingface.co/org/qwen-v11".into(),
            license: "Apache-2.0".into(),
            tier: 1,
            tags: vec![],
            summary: String::new(),
            total_size_bytes: packed.total_bytes,
            piece_length: packed.piece_length,
            infohash_v1: packed.infohash_v1.clone(),
            infohash_v2: packed.infohash_v2.clone(),
            magnet_uri: packed.magnet_uri.clone(),
            webseeds: vec![],
            trackers: vec![],
            files: packed.files.clone(),
            security: OpenFaceSecurityAudit::for_local_paths([
                "LICENSE",
                "config.json",
                "model-Q4_K_M.gguf",
            ]),
            attestations: vec![],
            created_at: Utc::now(),
        },
        seeder_count: 1,
        tracker_seeders: 1,
        tracker_leechers: 0,
        health: "endangered".into(),
        verified_witnesses: 0,
        has_torrent_blob: true,
    };
    let line = serde_json::to_string(&entry).unwrap();
    fs::write(
        cache_dir.join("catalog-snapshot.jsonl"),
        format!("{line}\n"),
    )
    .unwrap();
    let meta = serde_json::json!({
        "sourceUrl": "https://community-mirror.example",
        "viaTor": false,
        "fetchedAt": Utc::now(),
        "totalEntries": 1,
        "verifiedEntries": 1,
        "rejectedEntries": 0,
    });
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();

    // Put a decoy `.pad` dir inside seed_dir to confirm cross-seed walker skips `.pad/`.
    fs::create_dir_all(seed_dir.path().join(".pad")).unwrap();
    fs::write(seed_dir.path().join(".pad/1-1234"), vec![0u8; 1234]).unwrap();

    let scan = scan_local_dirs_for_cross_seed(
        data_dir.path(),
        &[seed_dir.path().to_path_buf()],
        Some(1_024),
    )
    .unwrap();
    assert_eq!(scan.matches.len(), 1);
    assert!(scan.matches[0].full_match);

    let mgr = ShareRuntimeManager::default();
    let matched: Vec<CrossSeedMatchedFile> = scan.matches[0].matched_files.clone();
    let ingest = mgr
        .ingest_cross_seed_repo(data_dir.path(), &packed.infohash_v2, &matched)
        .unwrap();
    assert_eq!(ingest.infohash_v1, packed.infohash_v1);
    assert_eq!(ingest.files_ingested, 3);
}

// ---------------------------------------------------------------------------
// 2. Auxiliary `-imatrix.gguf` Filtering (`openface v0.4.6` rules)
// ---------------------------------------------------------------------------

#[test]
fn auxiliary_imatrix_filtering_across_manifest_shards_packing_adopt_and_pirateface() {
    // Direct helper verification
    assert!(is_auxiliary_gguf_path("Qwen3-30B-imatrix.gguf"));
    assert!(is_auxiliary_gguf_path("Qwen3-30B-BF16-imatrix.gguf"));
    assert!(is_auxiliary_gguf_path("imatrix.gguf"));
    assert!(is_auxiliary_gguf_path("MTP/dflash-head.gguf"));
    assert!(is_auxiliary_gguf_path("draft-0.6B-Q8_0.gguf"));
    assert!(is_auxiliary_gguf_path("model-control-vector.gguf"));
    assert!(is_auxiliary_gguf_path("model-vocab.gguf"));
    assert!(!is_auxiliary_gguf_path("Qwen3-30B-Q4_K_M-imatrix.gguf"));
    assert!(!is_auxiliary_gguf_path(
        "DeepSeek-R1-IQ3_XXS-imatrix-00001-of-00003.gguf"
    ));
    assert!(is_runnable_gguf_weight_path(
        "Qwen3-30B-Q4_K_M-imatrix.gguf"
    ));
    assert!(!is_runnable_gguf_weight_path("Qwen3-30B-BF16-imatrix.gguf"));
    assert!(!is_runnable_gguf_weight_path("mmproj-model-f16.gguf"));

    // Split shard family parser: skips calibration imatrix, preserves quantized imatrix shards!
    assert_eq!(
        parse_gguf_shard_family("DeepSeek-R1-Q4_K_M-imatrix-00001-of-00003.gguf"),
        Some(("deepseek-r1-q4_k_m-imatrix".into(), 1, 3))
    );
    assert_eq!(
        parse_gguf_shard_family("DeepSeek-R1-BF16-imatrix-00001-of-00003.gguf"),
        None
    );

    // Selective `--include` filtering skips calibration `-imatrix.gguf` & MTP sidecars on broad globs
    let all_paths: Vec<String> = [
        "LICENSE",
        "config.json",
        "Qwen3-BF16.gguf",
        "Qwen3-BF16-imatrix.gguf",
        "Qwen3-Q4_K_M-imatrix.gguf",
        "MTP/dflash-BF16.gguf",
        "mmproj-BF16.gguf",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let sel_bf16 = select_files_for_include_patterns(&all_paths, &["*BF16*".into()]).unwrap();
    assert!(sel_bf16.contains("Qwen3-BF16.gguf"));
    assert!(sel_bf16.contains("mmproj-BF16.gguf"));
    assert!(!sel_bf16.contains("Qwen3-BF16-imatrix.gguf"));
    assert!(!sel_bf16.contains("MTP/dflash-BF16.gguf"));

    let sel_all_gguf = select_files_for_include_patterns(&all_paths, &["*.gguf".into()]).unwrap();
    assert!(sel_all_gguf.contains("Qwen3-Q4_K_M-imatrix.gguf"));
    assert!(!sel_all_gguf.contains("Qwen3-BF16-imatrix.gguf"));

    // Explicit `audit_openface_entry` reports runnable weights vs filtered auxiliary GGUF counts
    let entry = OpenFaceCatalogEntry {
        manifest: OpenFaceManifest {
            schema_version: OPENFACE_SCHEMA_VERSION.into(),
            packing_version: PACKING_VERSION_V1_1.into(),
            repo_id: "bartowski/Qwen3-Demo-GGUF".into(),
            repo_type: "model".into(),
            revision: "3".repeat(40),
            subset: String::new(),
            include_prefixes: vec![],
            part_index: 0,
            part_total: 0,
            upstream_url: "https://huggingface.co/bartowski/Qwen3-Demo-GGUF".into(),
            license: "Apache-2.0".into(),
            tier: 1,
            tags: vec![],
            summary: String::new(),
            total_size_bytes: 1000,
            piece_length: 262_144,
            infohash_v1: "a".repeat(40),
            infohash_v2: "b".repeat(64),
            magnet_uri: String::new(),
            webseeds: vec![],
            trackers: vec![],
            files: vec![
                OpenFaceFileEntry {
                    path: "Qwen3-Q4_K_M-imatrix.gguf".into(),
                    size_bytes: 500,
                    sha256: "1".repeat(64),
                    pieces_root: String::new(),
                    format: "gguf".into(),
                },
                OpenFaceFileEntry {
                    path: "Qwen3-BF16-imatrix.gguf".into(),
                    size_bytes: 200,
                    sha256: "2".repeat(64),
                    pieces_root: String::new(),
                    format: "gguf".into(),
                },
                OpenFaceFileEntry {
                    path: "MTP/dflash-head.gguf".into(),
                    size_bytes: 200,
                    sha256: "3".repeat(64),
                    pieces_root: String::new(),
                    format: "gguf".into(),
                },
                OpenFaceFileEntry {
                    path: "LICENSE".into(),
                    size_bytes: 100,
                    sha256: "4".repeat(64),
                    pieces_root: String::new(),
                    format: "raw".into(),
                },
            ],
            security: OpenFaceSecurityAudit::for_local_paths(["LICENSE"]),
            attestations: vec![],
            created_at: Utc::now(),
        },
        seeder_count: 5,
        tracker_seeders: 5,
        tracker_leechers: 1,
        health: "healthy".into(),
        verified_witnesses: 0,
        has_torrent_blob: true,
    };
    let audited = audit_openface_entry(DEFAULT_OPENFACE_MIRROR, &entry);
    assert_eq!(audited.packing_version, PACKING_VERSION_V1_1);
    assert_eq!(audited.runnable_weight_count, 1);
    assert_eq!(audited.auxiliary_gguf_filtered_count, 2);

    // PirateFace quant label summarizes quantized imatrix weights while skipping calibration files.
    let pf_label = summarize_quant_label(&[
        PirateFaceFileRef {
            path: "model-BF16-imatrix.gguf".into(),
            sha256: "a".repeat(64),
        },
        PirateFaceFileRef {
            path: "model-Q4_K_M-imatrix.gguf".into(),
            sha256: "b".repeat(64),
        },
        PirateFaceFileRef {
            path: "mmproj-F16.gguf".into(),
            sha256: "c".repeat(64),
        },
    ]);
    assert_eq!(pf_label, "Q4_K_M");

    // Local dir packing with v1.1 + exclude_auxiliary_gguf: filters calibration `-imatrix.gguf`,
    // keeps quantized imatrix weight, refuses secret files, and flows through pack -> adopt -> ollama!
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("model-Q4_K_M-imatrix.gguf"),
        minimal_valid_gguf_bytes("qwen2"),
    )
    .unwrap();
    fs::write(
        src.join("model-BF16-imatrix.gguf"),
        minimal_valid_gguf_bytes("qwen2"),
    )
    .unwrap();
    fs::write(src.join("imatrix.gguf"), minimal_valid_gguf_bytes("qwen2")).unwrap();
    fs::write(src.join(".DS_Store"), b"junk").unwrap();
    fs::write(src.join("LICENSE"), b"Apache-2.0\n").unwrap();

    let report =
        collect_local_dir_for_packing_with_options(&src, PackingProfile::V1_1, true).unwrap();
    assert_eq!(report.packing_profile, PackingProfile::V1_1);
    assert_eq!(
        report.excluded_auxiliary_gguf,
        vec![
            "imatrix.gguf".to_string(),
            "model-BF16-imatrix.gguf".to_string()
        ]
    );
    assert_eq!(report.excluded_non_canonical_count, 1);
    let kept_names: Vec<&str> = report.files.iter().map(|(p, _, _)| p.as_str()).collect();
    assert_eq!(kept_names, vec!["LICENSE", "model-Q4_K_M-imatrix.gguf"]);

    // Packing via ShareRuntimeManager produces a Packing v1.1 torrent without auxiliary GGUFs,
    // and both adopt_install_for_local_chat & export_install_to_ollama select the quantized imatrix model!
    let data_dir = tmp.path().join("data");
    let mgr = ShareRuntimeManager::default();
    let inst = mgr
        .pack_local_dir_for_sharing(
            &data_dir,
            &src,
            "org/imatrix-demo",
            &"4".repeat(40),
            "Apache-2.0",
        )
        .unwrap();
    let meta_bytes = fs::read(&inst.metainfo_path).unwrap();
    let parsed_meta = parse_v1_torrent_bytes(&meta_bytes).unwrap();
    verify_torrent_packing_profile(&parsed_meta, PackingProfile::V1_1).unwrap();
    assert_eq!(parsed_meta.real_files().len(), 2);

    let adopted =
        adopt_install_for_local_chat(&data_dir, &inst.install_id, 32 << 30, Some(100 << 30), true)
            .unwrap();
    assert_eq!(adopted.format, "gguf");
    assert!(adopted.runtime_path.ends_with("model-Q4_K_M-imatrix.gguf"));

    let ollama =
        export_install_to_ollama(&data_dir, &inst.install_id, Some("imatrix-demo:q4"), false)
            .unwrap();
    assert!(ollama.gguf_path.ends_with("model-Q4_K_M-imatrix.gguf"));

    // Secret guard must still refuse private keys / .env even under v1.1!
    let secret_dir = tmp.path().join("with-secret");
    fs::create_dir_all(&secret_dir).unwrap();
    fs::write(secret_dir.join("model.gguf"), b"ok").unwrap();
    fs::write(secret_dir.join("id_rsa"), b"SECRET").unwrap();
    assert!(
        collect_local_dir_for_packing_with_options(&secret_dir, PackingProfile::V1_1, true)
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// 3. Post-DNS IP Pinning & Redirect Re-Pinning (SSRF / DNS-Rebinding Defense)
// ---------------------------------------------------------------------------

fn spawn_http_test_server(
    handler: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let hits_bg = Arc::clone(&hits);
    let stop_bg = Arc::clone(&stop);
    let handler = Arc::new(handler);
    thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    if let Ok(n) = stream.read(&mut buf)
                        && n > 0
                    {
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let resp = handler(&req);
                        let _ = stream.write_all(&resp);
                        let _ = stream.flush();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://127.0.0.1:{}", addr.port()), hits, stop)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_dns_ip_pinning_blocks_dns_rebinding_and_pins_redirects_and_honors_tor_policy() {
    let public_url =
        Url::parse("https://cdn.huggingface.co/org/repo/resolve/abc/model.gguf").unwrap();

    // Public domain resolving to any private/loopback/link-local/metadata/CGNAT/tunnel/mapped IP MUST fail,
    // even if `allow_loopback == true`!
    let forbidden_ips: Vec<IpAddr> = vec![
        Ipv4Addr::new(127, 0, 0, 1).into(),
        Ipv4Addr::new(10, 0, 0, 5).into(),
        Ipv4Addr::new(172, 16, 0, 1).into(),
        Ipv4Addr::new(192, 168, 1, 1).into(),
        Ipv4Addr::new(169, 254, 169, 254).into(),
        Ipv4Addr::new(100, 64, 0, 1).into(),
        Ipv4Addr::new(0, 0, 0, 0).into(),
        Ipv4Addr::new(198, 18, 0, 1).into(),
        Ipv6Addr::LOCALHOST.into(),
        "fe80::1".parse::<Ipv6Addr>().unwrap().into(),
        "fd00:ec2::254".parse::<Ipv6Addr>().unwrap().into(),
        "2002:7f00:1::1".parse::<Ipv6Addr>().unwrap().into(),
        "2001:0::1".parse::<Ipv6Addr>().unwrap().into(),
        "::ffff:127.0.0.1".parse::<Ipv6Addr>().unwrap().into(),
        "::ffff:169.254.169.254".parse::<Ipv6Addr>().unwrap().into(),
    ];
    for ip in forbidden_ips {
        let res = build_pinned_fastfetch_client_with_addrs(
            &public_url,
            &[SocketAddr::new(ip, 443)],
            true,
        );
        assert!(
            matches!(res, Err(OpenFaceError::InvalidMirror(_))),
            "rebound public host -> {ip} must be blocked with InvalidMirror"
        );
    }

    // Mixed resolution (1 public + 1 private) must still fail closed (reject the whole target).
    let mixed = build_pinned_fastfetch_client_with_addrs(
        &public_url,
        &[
            SocketAddr::new(Ipv4Addr::new(93, 184, 216, 34).into(), 443),
            SocketAddr::new(Ipv4Addr::new(10, 0, 0, 1).into(), 443),
        ],
        false,
    );
    assert!(matches!(mixed, Err(OpenFaceError::InvalidMirror(_))));

    // Clean public IP resolution succeeds and returns a pinned client.
    let ok = build_pinned_fastfetch_client_with_addrs(
        &public_url,
        &[SocketAddr::new(Ipv4Addr::new(93, 184, 216, 34).into(), 443)],
        false,
    );
    assert!(ok.is_ok());

    // Cloud metadata hosts are blocked even when `allow_loopback == true`.
    assert!(
        resolve_and_pin_fastfetch_target(
            "https://metadata.google.internal/computeMetadata/v1/",
            true
        )
        .await
        .is_err()
    );
    assert!(
        resolve_and_pin_fastfetch_target("https://169.254.169.254/latest/meta-data/", true)
            .await
            .is_err()
    );

    // Live pinned loopback download across a safe 302 redirect hop!
    let payload: Vec<u8> = (0..12_000usize).map(|i| ((i * 17) % 251) as u8).collect();
    let payload_sha = hex::encode(Sha256::digest(&payload));
    let payload_srv = payload.clone();
    let (final_base, final_hits, stop_final) = spawn_http_test_server(move |req| {
        let is_head = req.starts_with("HEAD ");
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nConnection: close\r\n\r\n",
            payload_srv.len()
        )
        .into_bytes();
        if !is_head {
            resp.extend_from_slice(&payload_srv);
        }
        resp
    });
    let redirect_target = format!("{final_base}/org/demo/resolve/{}/model.bin", "5".repeat(40));
    let redir_loc = redirect_target.clone();
    let (redir_base, redir_hits, stop_redir) = spawn_http_test_server(move |_| {
        format!("HTTP/1.1 302 Found\r\nLocation: {redir_loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes()
    });
    let spec = ModelFileSpec {
        path: "model.bin".into(),
        remote_path: "model.bin".into(),
        source_repo: "org/demo".into(),
        source_revision: "5".repeat(40),
        sha256: payload_sha,
        size: payload.len() as u64,
    };
    let dl_tmp = tempfile::tempdir().unwrap();
    let (_stop_tx, mut stop_rx) = watch::channel(false);
    download_files_fastfetch_tuned(
        dl_tmp.path(),
        std::slice::from_ref(&spec),
        FastFetchSources {
            base_url: &redir_base,
            extra_webseed_bases: &[],
            reuse_roots: &[],
        },
        FastFetchTuning {
            range_threshold: u64::MAX,
            chunk_size: 4096,
            max_workers: 2,
            allow_loopback: true,
        },
        &mut stop_rx,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(fs::read(dl_tmp.path().join("model.bin")).unwrap(), payload);
    assert!(redir_hits.load(Ordering::SeqCst) >= 1 && final_hits.load(Ordering::SeqCst) >= 1);
    stop_final.store(true, Ordering::Relaxed);
    stop_redir.store(true, Ordering::Relaxed);

    // Redirect hop targeting cloud metadata IMDS MUST be rejected immediately!
    let (evil_base, _evil_hits, stop_evil) = spawn_http_test_server(|_| {
        b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
    });
    let evil_tmp = tempfile::tempdir().unwrap();
    let err = download_files_fastfetch_tuned(
        evil_tmp.path(),
        &[spec],
        FastFetchSources {
            base_url: &evil_base,
            extra_webseed_bases: &[],
            reuse_roots: &[],
        },
        FastFetchTuning {
            range_threshold: u64::MAX,
            chunk_size: 4096,
            max_workers: 1,
            allow_loopback: true,
        },
        &mut stop_rx,
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, OpenFaceError::InvalidMirror(_)),
        "redirect to 169.254.169.254 must fail with InvalidMirror (got {err:?})"
    );
    stop_evil.store(true, Ordering::Relaxed);

    // Tor/offline control-plane policy invariant: `via_tor = true` without Tor MUST fail PolicyDenied
    // (never fall back to clearnet DNS or unproxied HTTP) and LocalOnly blocks Tor & clearnet.
    let tor_missing = fetch_openface_browse_with_options(
        &OpenFaceBrowseQuery::default(),
        SecurityProfile::AnonCloud,
        false,
        None,
        true,
    )
    .await;
    assert!(matches!(tor_missing, Err(OpenFaceError::PolicyDenied(_))));

    let local_only_denied = fetch_openface_browse_with_options(
        &OpenFaceBrowseQuery::default(),
        SecurityProfile::LocalOnly,
        false,
        Some("socks5h://127.0.0.1:9050"),
        true,
    )
    .await;
    assert!(matches!(
        local_only_denied,
        Err(OpenFaceError::PolicyDenied(_))
    ));
}
