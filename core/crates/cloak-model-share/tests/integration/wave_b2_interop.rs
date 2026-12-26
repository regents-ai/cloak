//! Wave B2 deterministic regression tests (`B4` native `--hf-cache` export, `B5` D10-safe CoW
//! cross-seeding scanner & isolated ingest, `B6` OpenFace v0.4.0 Official Orgs + typosquat guard,
//! and v0.4.0 `official_only` + search relevance ranking).

use std::fs;
use std::path::Path;

use chrono::Utc;
use cloak_model_share::coordinator::ModelDistributionCoordinator;
use cloak_model_share::openface::{
    OPENFACE_SCHEMA_VERSION, OpenFaceBrowseQuery, OpenFaceError, pack_openface_hybrid_bytes,
};
use cloak_model_share::orgs::{
    OFFICIAL_ORGS, check_typosquat, is_official_org, org_skeleton, typosquat_target,
};
use cloak_model_share::runtime::ShareRuntimeManager;
use cloak_model_share::snapshot::{SnapshotMeta, search_local_snapshot};
use cloak_model_share::storage_interop::{
    DEFAULT_MIN_ANCHOR_BYTES, export_install_to_hf_cache, hf_repo_cache_folder,
    is_shared_tokenizer_or_metadata, scan_local_dirs_for_cross_seed,
};
use sha2::{Digest, Sha256};

fn make_snapshot_line(
    repo_id: &str,
    revision: &str,
    license: &str,
    seeder_count: u64,
    health: &str,
    files: &[(&str, &[u8])],
) -> (String, String, String) {
    let torrent_name = format!("{}@{}", repo_id.replace('/', "--"), &revision[..12]);
    let packed = pack_openface_hybrid_bytes(&torrent_name, files, Some(16_384), &[], &[]).unwrap();
    let has_pickle = files.iter().any(|(p, _)| p.ends_with(".bin") || p.ends_with(".pkl"));
    let line = serde_json::to_string(&serde_json::json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_id": repo_id,
            "repo_type": "model",
            "revision": revision,
            "upstream_url": format!("https://huggingface.co/{repo_id}"),
            "license": license,
            "tier": 1,
            "summary": format!("Fixture {repo_id}"),
            "total_size_bytes": packed.total_bytes,
            "piece_length": packed.piece_length,
            "infohash_v1": packed.infohash_v1,
            "infohash_v2": packed.infohash_v2,
            "magnet_uri": packed.magnet_uri,
            "files": packed.files,
            "security": { "status": if has_pickle { "warning" } else { "safe" }, "has_pickle_files": has_pickle },
            "created_at": Utc::now()
        },
        "seeder_count": seeder_count,
        "tracker_seeders": seeder_count,
        "health": health,
        "has_torrent_blob": true
    }))
    .unwrap();
    (line, packed.infohash_v1, packed.infohash_v2)
}

fn write_test_snapshot(data_dir: &Path, lines: &[String]) {
    let cache_dir = data_dir.join("model-share/openface-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let ndjson = format!("{}\n", lines.join("\n"));
    fs::write(cache_dir.join("catalog-snapshot.jsonl"), ndjson.as_bytes()).unwrap();
    let meta = SnapshotMeta {
        etag: Some("\"wave-b2-test\"".into()),
        fetched_at: Utc::now(),
        catalog_id: None,
        configured_mirror_url: None,
        source_url: "https://mirror.example.test".into(),
        via_tor: false,
        total_entries: lines.len(),
        verified_entries: lines.len(),
        rejected_entries: 0,
    };
    fs::write(
        cache_dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();
}

#[test]
fn orgs_allowlist_and_homoglyph_typosquat_guard() {
    assert!(OFFICIAL_ORGS.len() >= 75);

    // Exact official orgs (case-insensitive) are recognized and never flagged as typosquats.
    for repo in [
        "Qwen/Qwen3-8B",
        "qwen/qwen3-8b",
        "meta-llama/Llama-3.3-70B-Instruct",
        "deepseek-ai/DeepSeek-R1",
        "mistralai/Mistral-Small-3.1",
        "google/gemma-3-27b-it",
        "thinkingmachines/Inkling-2-Mini",
        "unsloth/Qwen3-8B-GGUF",
    ] {
        assert!(is_official_org(repo), "expected official org for {repo}");
        assert_eq!(check_typosquat(repo), None, "official org must not flag typosquat: {repo}");
    }

    // ASCII homoglyphs, separator spoofing, and `rn -> m` folding.
    assert_eq!(org_skeleton("rnicrosoft"), org_skeleton("microsoft"));
    assert_eq!(typosquat_target("g00gle/gemma-3"), Some("google".into()));
    assert_eq!(typosquat_target("rnicrosoft/phi-4"), Some("microsoft".into()));
    assert_eq!(typosquat_target("deepseek_ai/DeepSeek-R1"), Some("deepseek-ai".into()));
    assert_eq!(typosquat_target("meta_llama/Llama-3"), Some("meta-llama".into()));

    // Cyrillic & Greek confusable homoglyphs.
    assert_eq!(typosquat_target("Q\u{051D}en/Qwen3-8B"), Some("Qwen".into()));
    assert_eq!(typosquat_target("g\u{043E}\u{043E}gle/gemma"), Some("google".into()));
    assert_eq!(typosquat_target("\u{039C}eta-llama/Llama-3"), Some("meta-llama".into()));

    // `<official>official` suffix impersonation.
    assert_eq!(typosquat_target("qwen-official/Qwen3-8B"), Some("Qwen".into()));
    assert_eq!(typosquat_target("deepseek-ai-official/R1"), Some("deepseek-ai".into()));

    // Bounded Levenshtein catches close typos without flagging unrelated community publishers.
    assert_eq!(typosquat_target("qween/Qwen3-8B"), Some("Qwen".into()));
    assert_eq!(typosquat_target("mistra1ai/Mistral"), Some("mistralai".into()));
    assert_eq!(typosquat_target("meta-lama/Llama-3"), Some("meta-llama".into()));

    assert!(!is_official_org("my-custom-lab/model-v1"));
    assert_eq!(typosquat_target("my-custom-lab/model-v1"), None);
    assert!(!is_official_org("LYSIOS/Inkling-2-Mini-OBLITERATED"));
    assert_eq!(typosquat_target("LYSIOS/Inkling-2-Mini-OBLITERATED"), None);
}

#[test]
fn v040_snapshot_official_only_filter_and_search_ranking() {
    let tmp = tempfile::tempdir().unwrap();
    let (fork_line, _, _) = make_snapshot_line(
        "community-fork/qwen-pickle-fork",
        &"1".repeat(40),
        "Apache-2.0",
        500,
        "healthy",
        &[("pytorch_model.bin", b"pickle-bytes"), ("LICENSE", b"Apache-2.0\n")],
    );
    let (official_line, _, _) = make_snapshot_line(
        "Qwen/Qwen3-8B-Instruct",
        &"2".repeat(40),
        "Apache-2.0",
        10,
        "healthy",
        &[("model.safetensors", b"clean-weights"), ("LICENSE", b"Apache-2.0\n")],
    );
    let (squat_line, _, _) = make_snapshot_line(
        "qwen-official/Qwen3-8B-Fake",
        &"3".repeat(40),
        "Apache-2.0",
        200,
        "healthy",
        &[("model.safetensors", b"fake-weights"), ("LICENSE", b"Apache-2.0\n")],
    );
    write_test_snapshot(tmp.path(), &[fork_line, official_line, squat_line]);

    // 1. `official_only: true` returns ONLY the verified official org.
    let official = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            query: "qwen".into(),
            official_only: true,
            safe_only: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(official.items.len(), 1);
    assert_eq!(official.items[0].item.repo_id, "Qwen/Qwen3-8B-Instruct");
    assert!(official.items[0].item.is_official_org);
    assert_eq!(official.items[0].item.typosquat_of, None);

    // 2. Searching `query: "qwen"` boosts exact official clean org above higher-seeder forks/typosquats.
    let ranked = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            query: "qwen".into(),
            official_only: false,
            safe_only: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ranked.items.len(), 3);
    assert_eq!(ranked.items[0].item.repo_id, "Qwen/Qwen3-8B-Instruct");
    let squat = ranked.items.iter().find(|r| r.item.repo_id == "qwen-official/Qwen3-8B-Fake").unwrap();
    assert!(!squat.item.is_official_org);
    assert_eq!(squat.item.typosquat_of.as_deref(), Some("Qwen"));
}

#[test]
fn b4_hf_cache_export_cow_layout_and_symlink_refusal() {
    assert_eq!(hf_repo_cache_folder("model", "Qwen/Qwen3-8B").unwrap(), "models--Qwen--Qwen3-8B");
    assert_eq!(hf_repo_cache_folder("dataset", "org/ds").unwrap(), "datasets--org--ds");
    assert!(hf_repo_cache_folder("model", "../escape/repo").is_err());

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("cloak-data");
    let ext_cache = tmp.path().join("external-models");
    let hub_dir = tmp.path().join("hf-hub");
    fs::create_dir_all(ext_cache.join("repo/sub")).unwrap();

    let weight_bytes = vec![0x5Au8; (DEFAULT_MIN_ANCHOR_BYTES as usize) + 65_536];
    let sub_cfg_bytes = b"{\"arch\":\"qwen3\"}\n".to_vec();
    let lic_bytes = b"Apache-2.0\n".to_vec();
    let rev = "a".repeat(40);

    fs::write(ext_cache.join("repo/model.safetensors"), &weight_bytes).unwrap();
    fs::write(ext_cache.join("repo/sub/config.json"), &sub_cfg_bytes).unwrap();
    fs::write(ext_cache.join("repo/LICENSE"), &lic_bytes).unwrap();

    let (line, _, infohash_v2) = make_snapshot_line(
        "Qwen/Qwen3-ExportTest",
        &rev,
        "Apache-2.0",
        12,
        "healthy",
        &[
            ("LICENSE", &lic_bytes),
            ("model.safetensors", &weight_bytes),
            ("sub/config.json", &sub_cfg_bytes),
        ],
    );
    write_test_snapshot(&data_dir, &[line]);

    // Stage and commit a real verified bundle via `scan` + `ingest_cross_seed_repo`.
    let scan = scan_local_dirs_for_cross_seed(&data_dir, std::slice::from_ref(&ext_cache), None).unwrap();
    assert_eq!(scan.matches.len(), 1);
    assert!(scan.matches[0].full_match);
    let mgr = ShareRuntimeManager::default();
    let ingested = mgr
        .ingest_cross_seed_repo(&data_dir, &infohash_v2, &scan.matches[0].matched_files)
        .unwrap();

    let journal = ModelDistributionCoordinator::read_journal(&data_dir).unwrap();
    let inst = &journal.installs[&ingested.install_id];

    // Export into standard Hugging Face Hub cache layout.
    let exported = export_install_to_hf_cache(&data_dir, &ingested.install_id, Some(&hub_dir), false).unwrap();
    assert_eq!(exported.repo_id, "Qwen/Qwen3-ExportTest");
    assert_eq!(exported.revision, rev);
    assert_eq!(exported.files_written, 3);
    assert!(exported.ref_updated);

    let repo_dir = hub_dir.join("models--Qwen--Qwen3-ExportTest");
    let ref_main = repo_dir.join("refs/main");
    assert_eq!(fs::read_to_string(&ref_main).unwrap(), rev);

    let weight_sha = hex::encode(Sha256::digest(&weight_bytes));
    let blob_weight = repo_dir.join("blobs").join(&weight_sha);
    let snap_weight = repo_dir.join("snapshots").join(&rev).join("model.safetensors");
    let snap_cfg = repo_dir.join("snapshots").join(&rev).join("sub/config.json");
    assert_eq!(fs::read(&snap_weight).unwrap(), weight_bytes);
    assert_eq!(fs::read(&snap_cfg).unwrap(), sub_cfg_bytes);

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // D10: Exported blob MUST NOT be hard-linked to Cloak's `payload_dir`.
        let src_ino = fs::metadata(inst.payload_dir.join("model.safetensors")).unwrap().ino();
        let dst_ino = fs::metadata(&blob_weight).unwrap().ino();
        assert_ne!(src_ino, dst_ino, "HF cache blob must have an independent inode (never hard-linked)");

        // Snapshot entries MUST use portable relative symlinks to `blobs/<sha256>`.
        assert_eq!(
            fs::read_link(&snap_weight).unwrap(),
            Path::new(&format!("../../blobs/{weight_sha}"))
        );
        let cfg_sha = hex::encode(Sha256::digest(&sub_cfg_bytes));
        assert_eq!(
            fs::read_link(&snap_cfg).unwrap(),
            Path::new(&format!("../../../blobs/{cfg_sha}"))
        );
    }

    // Corrupting a pre-existing same-size blob in HF cache gets detected & repaired on re-export.
    let mut corrupted = weight_bytes.clone();
    corrupted[0] ^= 0xFF;
    fs::write(&blob_weight, &corrupted).unwrap();
    let repaired = export_install_to_hf_cache(&data_dir, &ingested.install_id, Some(&hub_dir), false).unwrap();
    assert_eq!(repaired.files_written, 3);
    assert_eq!(fs::read(&blob_weight).unwrap(), weight_bytes);

    // `preserve_existing_ref: true` keeps an existing valid 40-hex `refs/main`.
    let other_rev = "b".repeat(40);
    fs::write(&ref_main, &other_rev).unwrap();
    let preserved = export_install_to_hf_cache(&data_dir, &ingested.install_id, Some(&hub_dir), true).unwrap();
    assert!(!preserved.ref_updated);
    assert_eq!(fs::read_to_string(&ref_main).unwrap(), other_rev);

    // Symlink-overwrite attacks on `blobs/<sha>` and `refs/main` MUST fail closed.
    #[cfg(unix)]
    {
        let decoy = tmp.path().join("decoy.txt");
        fs::write(&decoy, b"decoy").unwrap();
        fs::remove_file(&blob_weight).unwrap();
        std::os::unix::fs::symlink(&decoy, &blob_weight).unwrap();
        assert!(matches!(
            export_install_to_hf_cache(&data_dir, &ingested.install_id, Some(&hub_dir), false),
            Err(OpenFaceError::VerificationFailed(_))
        ));
        fs::remove_file(&blob_weight).unwrap();

        fs::remove_file(&ref_main).unwrap();
        std::os::unix::fs::symlink(&decoy, &ref_main).unwrap();
        assert!(matches!(
            export_install_to_hf_cache(&data_dir, &ingested.install_id, Some(&hub_dir), false),
            Err(OpenFaceError::VerificationFailed(_))
        ));
        fs::remove_file(&ref_main).unwrap();
    }

    // Tampering with Cloak's payload fails closed before touching HF cache.
    let payload_cfg = inst.payload_dir.join("sub/config.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&payload_cfg, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(&payload_cfg, b"{\"arch\":\"tampered\"}").unwrap();
    assert!(matches!(
        export_install_to_hf_cache(&data_dir, &ingested.install_id, Some(&hub_dir), false),
        Err(OpenFaceError::VerificationFailed(_))
    ));
}

#[test]
fn b5_cross_seed_scan_anchor_guard_hash_cache_and_cow_ingest() {
    assert!(is_shared_tokenizer_or_metadata("tokenizer.json", 4_000_000));
    assert!(is_shared_tokenizer_or_metadata("sub/config.json", 1_024));
    assert!(!is_shared_tokenizer_or_metadata("model-Q4_K_M.gguf", DEFAULT_MIN_ANCHOR_BYTES));

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("cloak-data");
    let ext_cache = tmp.path().join("external-ai-cache");
    fs::create_dir_all(ext_cache.join("qwen-local")).unwrap();
    fs::create_dir_all(ext_cache.join("restricted-local")).unwrap();

    // Shared 1.1 MiB tokenizer.json shared across two repos (tests shared-tokenizer anchor guard!).
    let shared_tokenizer = vec![b'T'; (DEFAULT_MIN_ANCHOR_BYTES as usize) + 100_000];
    let qwen_weight = vec![0x33u8; (DEFAULT_MIN_ANCHOR_BYTES as usize) + 128_000];
    let sibling_weight = vec![0x77u8; (DEFAULT_MIN_ANCHOR_BYTES as usize) + 128_000];
    let restricted_weight = vec![0x99u8; (DEFAULT_MIN_ANCHOR_BYTES as usize) + 192_000];
    let lic_apache = b"Apache-2.0\n";
    let lic_other = b"Custom-Proprietary\n";

    let (qwen_line, _, qwen_v2) = make_snapshot_line(
        "Qwen/Qwen3-CrossSeed-Permissive",
        &"1".repeat(40),
        "Apache-2.0",
        4,
        "healthy",
        &[
            ("LICENSE", lic_apache),
            ("tokenizer.json", &shared_tokenizer),
            ("weights.gguf", &qwen_weight),
        ],
    );
    let (sibling_line, _, _) = make_snapshot_line(
        "community/Unrelated-Sibling",
        &"2".repeat(40),
        "MIT",
        8,
        "healthy",
        &[
            ("tokenizer.json", &shared_tokenizer),
            ("other.gguf", &sibling_weight),
        ],
    );
    let (restricted_line, _, restricted_v2) = make_snapshot_line(
        "restricted/NonPermissive-Model",
        &"3".repeat(40),
        "other",
        2,
        "endangered",
        &[
            ("LICENSE", lic_other),
            ("locked.gguf", &restricted_weight),
        ],
    );
    write_test_snapshot(&data_dir, &[qwen_line, sibling_line, restricted_line]);

    // Populate external cache with `Qwen` + `restricted` (but NOT `community/Unrelated-Sibling`'s weight).
    let ext_qwen_weight = ext_cache.join("qwen-local/weights.gguf");
    fs::write(&ext_qwen_weight, &qwen_weight).unwrap();
    fs::write(ext_cache.join("qwen-local/tokenizer.json"), &shared_tokenizer).unwrap();
    fs::write(ext_cache.join("qwen-local/LICENSE"), lic_apache).unwrap();
    fs::write(ext_cache.join("restricted-local/locked.gguf"), &restricted_weight).unwrap();
    fs::write(ext_cache.join("restricted-local/LICENSE"), lic_other).unwrap();

    // First scan hashes candidate files and skips `community/Unrelated-Sibling` despite shared 1.1 MiB `tokenizer.json`.
    let scan1 = scan_local_dirs_for_cross_seed(&data_dir, std::slice::from_ref(&ext_cache), None).unwrap();
    assert_eq!(scan1.matches.len(), 2);
    assert!(scan1.stats.files_hashed >= 5);
    assert_eq!(scan1.stats.cache_hits, 0);
    assert!(
        !scan1.matches.iter().any(|m| m.repo_id == "community/Unrelated-Sibling"),
        "shared tokenizer.json must never anchor an unrelated sibling repo"
    );

    let qwen_match = scan1.matches.iter().find(|m| m.repo_id == "Qwen/Qwen3-CrossSeed-Permissive").unwrap();
    assert!(qwen_match.full_match);
    assert!(qwen_match.seeding_eligible);
    assert!(qwen_match.is_official_org);
    assert!(!qwen_match.already_installed);

    let restricted_match = scan1.matches.iter().find(|m| m.repo_id == "restricted/NonPermissive-Model").unwrap();
    assert!(restricted_match.full_match);
    assert!(!restricted_match.seeding_eligible);

    // Second scan hits persistent 0600 hash cache with zero re-hashing.
    let scan2 = scan_local_dirs_for_cross_seed(&data_dir, std::slice::from_ref(&ext_cache), None).unwrap();
    assert_eq!(scan2.stats.files_hashed, 0);
    assert!(scan2.stats.cache_hits >= 5);

    // Non-permissive SPDX repo MUST be refused fail-closed on ingest.
    let mgr = ShareRuntimeManager::default();
    assert!(matches!(
        mgr.ingest_cross_seed_repo(&data_dir, &restricted_v2, &restricted_match.matched_files),
        Err(OpenFaceError::PolicyDenied(_))
    ));

    // Permissive official repo stages via D10-safe CoW clone & commits cleanly.
    let ingested = mgr
        .ingest_cross_seed_repo(&data_dir, &qwen_v2, &qwen_match.matched_files)
        .unwrap();
    assert_eq!(ingested.repo_id, "Qwen/Qwen3-CrossSeed-Permissive");
    assert_eq!(ingested.files_ingested, 3);
    assert!(ingested.seeding_eligible);

    // D10 Inode Isolation Proof: mutating the external cache file after ingest MUST NOT alter Cloak's payload!
    let expected_sha = hex::encode(Sha256::digest(&qwen_weight));
    fs::write(&ext_qwen_weight, vec![0xEEu8; qwen_weight.len()]).unwrap();
    let journal = ModelDistributionCoordinator::read_journal(&data_dir).unwrap();
    let committed_payload = journal.installs[&ingested.install_id].payload_dir.join("weights.gguf");
    let committed_sha = hex::encode(Sha256::digest(fs::read(&committed_payload).unwrap()));
    assert_eq!(committed_sha, expected_sha, "external mutation must never corrupt Cloak's isolated CoW payload");

    // Subsequent scan marks the repo `already_installed == true`.
    let scan3 = scan_local_dirs_for_cross_seed(&data_dir, std::slice::from_ref(&ext_cache), None).unwrap();
    let qwen_after = scan3.matches.iter().find(|m| m.repo_id == "Qwen/Qwen3-CrossSeed-Permissive");
    // Note: ext_qwen_weight was mutated above so it no longer matches; restore it and verify `already_installed`.
    assert!(qwen_after.is_none());
    fs::write(&ext_qwen_weight, &qwen_weight).unwrap();
    let scan4 = scan_local_dirs_for_cross_seed(&data_dir, std::slice::from_ref(&ext_cache), None).unwrap();
    let qwen_restored = scan4.matches.iter().find(|m| m.repo_id == "Qwen/Qwen3-CrossSeed-Permissive").unwrap();
    assert!(qwen_restored.already_installed);
}
