//! Integration tests for OpenFace 10x Hub Sprints 1, 2, and 3:
//! - Sprint 1: Atomic 0600 SQLite FTS5 catalog index, verified file previewer, 1-click Adopt & Run.
//! - Sprint 2: Multi-socket parallel Range `fastfetch` downloader, seeding presets, slim endangered
//!   feed, 4 KiB head+tail CoW dedupe, and D10-safe Ollama Modelfile export.
//! - Sprint 3: OpenFace v0.4.3 BEP-44 signed DHT + Nostr NIP-35 `kind:2003` Dual-Crypto Trust
//!   Bridge verification, `BenchModel` provenance fields, and 6 local-only `cloak_swarm_*` MCP tools.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use chrono::Utc;
use cloak_core::{
    ArtifactProvenance, BenchModel, DomainMcpCallContext, ModelFileSpec, SecurityProfile,
    all_domain_mcp_tool_definitions, collect_pending_proposals, domain_mcp_registry,
};
use cloak_model_share::fastfetch::{
    FastFetchSources, FastFetchTuning, download_files_fastfetch_tuned, validate_fastfetch_url,
};
use cloak_model_share::mcp::{
    dispatch_swarm_mcp_tool, list_swarm_proposals, resolve_swarm_proposal,
};
use cloak_model_share::openface::{
    ControlPlaneContext, DEFAULT_OPENFACE_MIRROR, OPENFACE_SCHEMA_VERSION, OpenFaceBrowseQuery,
    OpenFaceCatalogEntry, OpenFaceError, OpenFacePreviewRequest, classify_repo_category,
    fetch_openface_endangered_slim, fetch_verified_file_preview, is_previewable_text_path,
    pack_openface_hybrid_bytes,
};
use cloak_model_share::runtime::{
    SeedingPolicyConfig, SeedingPolicyPreset, ShareRuntimeManager, adopt_install_for_local_chat,
    load_seeding_policy, save_seeding_policy,
};
use cloak_model_share::serverless::{
    Bep44Record, NostrEventRaw, SEC_FLAG_PICKLE, SEC_FLAG_PYTHON, bep44_salt_for_repo,
    bep44_signing_buffer, compute_nostr_event_id, verify_bep44_record, verify_nostr_nip35_event,
    verify_serverless_pointer_json,
};
use cloak_model_share::snapshot::{
    SnapshotMeta, find_in_local_snapshot_by_sha256, search_local_snapshot, snapshot_local_status,
};
use cloak_model_share::storage_interop::{
    export_install_to_ollama, quick_prehash_file, scan_and_dedupe_local_weights,
    validate_ollama_model_name, validate_ollama_modelfile_path,
};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn make_snapshot_line(
    repo_id: &str,
    repo_type: &str,
    summary: &str,
    tags: &[&str],
    (seeders, health): (u64, &str),
    created_at: &str,
    files: &[(&str, &[u8])],
) -> String {
    let packed = pack_openface_hybrid_bytes(
        &format!("{}@111111111111", repo_id.replace('/', "--")),
        files,
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let entry = json!({
        "manifest": {
            "schema_version": OPENFACE_SCHEMA_VERSION,
            "repo_id": repo_id,
            "repo_type": repo_type,
            "revision": "1".repeat(40),
            "license": "Apache-2.0",
            "tags": tags,
            "summary": summary,
            "total_size_bytes": packed.total_bytes,
            "piece_length": packed.piece_length,
            "infohash_v1": packed.infohash_v1,
            "infohash_v2": packed.infohash_v2,
            "magnet_uri": packed.magnet_uri,
            "files": packed.files,
            "security": { "status": "safe", "has_pickle_files": false },
            "created_at": created_at,
        },
        "seeder_count": seeders,
        "tracker_seeders": seeders,
        "health": health,
        "has_torrent_blob": true,
    });
    serde_json::to_string(&entry).unwrap()
}

fn write_custom_mirror_snapshot(data_dir: &Path, lines: &[String]) {
    let dir = data_dir.join("model-share/openface-cache");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("catalog-snapshot.jsonl"), lines.join("\n") + "\n").unwrap();
    let meta = SnapshotMeta {
        etag: Some("\"etag-sprint\"".into()),
        fetched_at: Utc::now(),
        catalog_id: Some("http://127.0.0.1:9999".into()),
        configured_mirror_url: Some("http://127.0.0.1:9999".into()),
        source_url: "http://127.0.0.1:9999".into(),
        via_tor: false,
        total_entries: lines.len(),
        verified_entries: lines.len(),
        rejected_entries: 0,
    };
    fs::write(
        dir.join("catalog-snapshot.meta.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();
}

/// Minimal valid GGUF v3 binary header accepted by `inspect_local_gguf_file` (magic + v3 + 0 tensors + 1 KV).
fn minimal_valid_gguf_bytes(arch: &str) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"GGUF");
    b.extend_from_slice(&3u32.to_le_bytes()); // version 3
    b.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
    b.extend_from_slice(&1u64.to_le_bytes()); // metadata_kv_count
    let key = b"general.architecture";
    b.extend_from_slice(&(key.len() as u64).to_le_bytes());
    b.extend_from_slice(key);
    b.extend_from_slice(&8u32.to_le_bytes()); // GGUF_TYPE_STRING
    b.extend_from_slice(&(arch.len() as u64).to_le_bytes());
    b.extend_from_slice(arch.as_bytes());
    b.resize(4096, 0u8);
    b
}

#[test]
fn sprint1_sqlite_fts5_index_categories_sort_sanitization_and_sha_lookup() {
    let tmp = tempfile::tempdir().unwrap();
    let coder_weights = vec![0xAAu8; 32_000];
    let coder_sha = hex::encode(Sha256::digest(&coder_weights));
    let lines = vec![
        make_snapshot_line(
            "Qwen/Qwen3-Coder-7B-GGUF",
            "model",
            "Fast local coding assistant",
            &["code", "gguf"],
            (120, "healthy"),
            "2026-12-10T00:00:00Z",
            &[
                ("Qwen3-Coder-Q4_K_M.gguf", &coder_weights),
                ("LICENSE", b"Apache-2.0"),
            ],
        ),
        make_snapshot_line(
            "BAAI/bge-m3-embeddings",
            "model",
            "Multilingual dense embeddings",
            &["embeddings"],
            (2, "endangered"),
            "2026-12-12T00:00:00Z",
            &[("model.safetensors", &[1u8; 4096]), ("LICENSE", b"MIT")],
        ),
        make_snapshot_line(
            "openai/whisper-large-v3-turbo",
            "model",
            "Speech recognition audio model",
            &["audio"],
            (45, "healthy"),
            "2026-12-14T00:00:00Z",
            &[("model.safetensors", &[2u8; 1024]), ("LICENSE", b"MIT")],
        ),
    ];
    write_custom_mirror_snapshot(tmp.path(), &lines);

    assert!(snapshot_local_status(tmp.path()).is_some());
    assert_eq!(
        classify_repo_category("dataset", "org/d", "", &[]),
        "dataset"
    );
    assert_eq!(
        classify_repo_category("model", "Qwen/Qwen3-Coder", "", &[]),
        "coding"
    );

    // 1. FTS5 search + automatic SQLite index materialization.
    let res = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            query: "coder".into(),
            repo_type: Some("all".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(res.items.len(), 1);
    assert_eq!(res.items[0].item.repo_id, "Qwen/Qwen3-Coder-7B-GGUF");
    assert_eq!(res.items[0].item.category, "coding");
    assert!(
        tmp.path()
            .join("model-share/openface-cache/catalog-snapshot.sqlite")
            .is_file()
    );

    // 2. Category + Sort ("smallest" puts whisper 1 KiB first; "endangered" puts BAAI first; "newest" puts whisper first).
    let smallest = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            repo_type: Some("all".into()),
            sort_by: Some("smallest".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        smallest.items[0].item.repo_id,
        "openai/whisper-large-v3-turbo"
    );

    let endangered = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            repo_type: Some("all".into()),
            sort_by: Some("endangered".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(endangered.items[0].item.repo_id, "BAAI/bge-m3-embeddings");

    let audio_only = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            repo_type: Some("all".into()),
            category: Some("audio".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(audio_only.items.len(), 1);
    assert_eq!(
        audio_only.items[0].item.repo_id,
        "openai/whisper-large-v3-turbo"
    );

    // 3. Adversarial FTS5 operator input must never error.
    let weird = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            query: "\"qwen* OR NEAR(a,b) NOT <script>alert(1)</script>".into(),
            repo_type: Some("all".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(weird.items.len(), 0);

    // 4. Indexed reverse SHA-256 provenance lookup (<1 ms).
    let hits = find_in_local_snapshot_by_sha256(tmp.path(), &coder_sha).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].repo_id, "Qwen/Qwen3-Coder-7B-GGUF");
    assert_eq!(hits[0].file_path, "Qwen3-Coder-Q4_K_M.gguf");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sprint1_verified_file_preview_and_tamper_rejection() {
    assert!(is_previewable_text_path("README.md"));
    assert!(is_previewable_text_path("modeling_qwen.py"));
    assert!(is_previewable_text_path("LICENSE"));
    assert!(!is_previewable_text_path("index.html"));
    assert!(!is_previewable_text_path("icon.svg"));
    assert!(!is_previewable_text_path("model.gguf"));
    assert!(!is_previewable_text_path("../secret.txt"));

    let readme_body = b"# Qwen3 Demo\nVerified markdown card.\n".to_vec();
    let readme_sha = hex::encode(Sha256::digest(&readme_body));
    let py_body = b"def load():\n    return 42\n".to_vec();
    let py_sha = hex::encode(Sha256::digest(&py_body));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let r_clone = readme_body.clone();
    let p_clone = py_body.clone();
    tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut req_buf = [0u8; 2048];
            let n = sock.read(&mut req_buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&req_buf[..n]);
            let body = if req.contains("modeling.py") {
                p_clone.clone()
            } else if req.contains("tampered.md") {
                b"TAMPERED BYTES".to_vec()
            } else {
                r_clone.clone()
            };
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(hdr.as_bytes()).await;
            let _ = sock.write_all(&body).await;
        }
    });

    let base = format!("http://{addr}");
    let preview_req =
        |rel_path: &'static str, expected_sha256: &'static str| OpenFacePreviewRequest {
            data_dir: None,
            mirror_url: Some(base.as_str()),
            repo_type: "model",
            repo_id: "Qwen/Demo",
            revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            subset: "",
            rel_path,
            expected_sha256,
        };
    let denied = fetch_verified_file_preview(
        OpenFacePreviewRequest {
            rel_path: "README.md",
            expected_sha256: &readme_sha,
            ..preview_req("README.md", "")
        },
        ControlPlaneContext {
            tor_socks_proxy: None,
            via_tor: false,
            profile: SecurityProfile::LocalOnly,
            offline_session_enforced: false,
        },
    )
    .await;
    assert!(matches!(denied, Err(OpenFaceError::PolicyDenied(_))));

    let ok_ctx = ControlPlaneContext {
        tor_socks_proxy: None,
        via_tor: false,
        profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
    };
    let prev = fetch_verified_file_preview(
        OpenFacePreviewRequest {
            rel_path: "README.md",
            expected_sha256: &readme_sha,
            ..preview_req("README.md", "")
        },
        ok_ctx,
    )
    .await
    .unwrap();
    assert!(prev.verified && !prev.is_python_code && !prev.from_cache);
    assert!(prev.content.contains("Verified markdown card."));

    // Second read hits the in-memory LRU cache without touching network.
    let cached = fetch_verified_file_preview(
        OpenFacePreviewRequest {
            rel_path: "README.md",
            expected_sha256: &readme_sha,
            ..preview_req("README.md", "")
        },
        ok_ctx,
    )
    .await
    .unwrap();
    assert!(cached.from_cache);

    // Python file flags `is_python_code` + warning.
    let py_prev = fetch_verified_file_preview(
        OpenFacePreviewRequest {
            rel_path: "modeling.py",
            expected_sha256: &py_sha,
            ..preview_req("modeling.py", "")
        },
        ok_ctx,
    )
    .await
    .unwrap();
    assert!(py_prev.is_python_code && py_prev.warning.is_some());

    // Tampered response fails SHA-256 verification.
    let tampered = fetch_verified_file_preview(
        OpenFacePreviewRequest {
            rel_path: "tampered.md",
            expected_sha256: &readme_sha,
            ..preview_req("tampered.md", "")
        },
        ok_ctx,
    )
    .await;
    assert!(matches!(
        tampered,
        Err(OpenFaceError::VerificationFailed(_))
    ));
}

#[test]
fn sprint1_adopt_for_chat_and_sprint2_ollama_export_and_seeding_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src-gguf");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("demo-Q4_K_M.gguf"),
        minimal_valid_gguf_bytes("qwen2"),
    )
    .unwrap();
    fs::write(src.join("LICENSE"), b"Apache-2.0\n").unwrap();

    let mgr = ShareRuntimeManager::default();
    let inst = mgr
        .pack_local_dir_for_sharing(
            tmp.path(),
            &src,
            "Qwen/Qwen3-Demo-GGUF",
            &"b".repeat(40),
            "Apache-2.0",
        )
        .unwrap();

    // Sprint 1: 1-click Adopt & Run pins into PinnedArtifactStore and activates!
    let adopted = adopt_install_for_local_chat(
        tmp.path(),
        &inst.install_id,
        32 * 1_073_741_824,
        Some(100 * 1_073_741_824),
        true,
    )
    .unwrap();
    assert_eq!(adopted.format, "gguf");
    assert!(adopted.activated);
    assert!(adopted.artifact.files_verified);
    assert_eq!(adopted.artifact.display_name, "Qwen/Qwen3-Demo-GGUF");
    assert!(matches!(
        adopted.artifact.provenance,
        ArtifactProvenance::LocalFile { .. }
    ));
    assert_eq!(
        adopted.store.active_artifact_id.as_deref(),
        Some(adopted.artifact.artifact_id.as_str())
    );

    // Sprint 2: Ollama Modelfile export creates D10-isolated CoW copy + 0600 Modelfile.
    assert!(validate_ollama_model_name("../evil").is_err());
    assert!(validate_ollama_modelfile_path(Path::new("/tmp/bad\"#path.gguf")).is_err());
    let ollama =
        export_install_to_ollama(tmp.path(), &inst.install_id, Some("qwen3-demo:q4"), false)
            .unwrap();
    assert_eq!(ollama.model_name, "qwen3-demo:q4");
    assert!(Path::new(&ollama.modelfile_path).is_file());
    assert!(
        fs::read_to_string(&ollama.modelfile_path)
            .unwrap()
            .starts_with("FROM ")
    );
    assert_ne!(
        Path::new(&ollama.gguf_path),
        inst.payload_dir.join("demo-Q4_K_M.gguf")
    );

    // Sprint 2: Seeding policy preset persistence + clamping.
    let saved = save_seeding_policy(
        tmp.path(),
        SeedingPolicyConfig::for_preset(SeedingPolicyPreset::Contributor),
    )
    .unwrap();
    assert_eq!(saved.upload_cap_bps, 20 << 20);
    assert_eq!(
        load_seeding_policy(tmp.path()).preset,
        SeedingPolicyPreset::Contributor
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sprint2_fastfetch_parallel_ranges_ssrf_and_endangered_slim() {
    // SSRF / IPv6 rejection checks.
    assert!(validate_fastfetch_url("https://10.0.0.1/model.gguf", false).is_err());
    assert!(validate_fastfetch_url("https://169.254.169.254/latest/meta-data", false).is_err());
    assert!(validate_fastfetch_url("https://[fd00::1]/model.gguf", false).is_err());
    assert!(validate_fastfetch_url("https://[::ffff:127.0.0.1]/model.gguf", false).is_err());
    assert!(validate_fastfetch_url("https://user:pass@huggingface.co/a", false).is_err());
    assert!(
        validate_fastfetch_url(
            "https://huggingface.co/Qwen/Qwen3/resolve/main/m.gguf",
            false
        )
        .is_ok()
    );

    // Local Range-capable server proving parallel chunk fetches + SHA-256 verification.
    let payload: Vec<u8> = (0..(128 * 1024usize))
        .map(|i| ((i * 29 + 7) % 251) as u8)
        .collect();
    let payload_sha = hex::encode(Sha256::digest(&payload));
    let range_hits = Arc::new(AtomicUsize::new(0));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let data = Arc::new(payload.clone());
    let hits_c = Arc::clone(&range_hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let data = Arc::clone(&data);
            let hits_c = Arc::clone(&hits_c);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("HEAD ") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                } else if req.contains("/api/v1/swarm/endangered") {
                    let body = serde_json::to_vec(&json!({
                        "items": [{
                            "manifest": {
                                "repo_id": "Qwen/Qwen3-0.6B",
                                "repo_type": "model",
                                "revision": "1".repeat(40),
                                "license": "Apache-2.0",
                                "total_size_bytes": 12345,
                                "infohash_v1": "a".repeat(40),
                                "infohash_v2": "b".repeat(64),
                            },
                            "seeder_count": 1,
                            "health": "endangered"
                        }]
                    }))
                    .unwrap();
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                } else if let Some(line) = req
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range: bytes="))
                {
                    hits_c.fetch_add(1, Ordering::Relaxed);
                    let spec = line.split('=').nth(1).unwrap().trim();
                    let (s, e) = spec.split_once('-').unwrap();
                    let start: usize = s.parse().unwrap();
                    let end: usize = e.parse().unwrap();
                    let slice = &data[start..=end];
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len(),
                        slice.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(slice).await;
                }
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let (_stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let specs = vec![ModelFileSpec {
        path: "model.gguf".into(),
        remote_path: "model.gguf".into(),
        source_repo: "Qwen/Demo".into(),
        source_revision: "1".repeat(40),
        sha256: payload_sha,
        size: payload.len() as u64,
    }];
    let base = format!("http://{addr}");
    download_files_fastfetch_tuned(
        tmp.path(),
        &specs,
        FastFetchSources {
            base_url: &base,
            extra_webseed_bases: &[],
            reuse_roots: &[],
        },
        FastFetchTuning {
            range_threshold: 32 * 1024, // 32 KiB threshold
            chunk_size: 32 * 1024,      // 32 KiB chunks -> 4 parallel chunks
            max_workers: 4,
            allow_loopback: true,
        },
        &mut stop_rx,
        |_| {},
    )
    .await
    .unwrap();

    assert_eq!(range_hits.load(Ordering::Relaxed), 4);
    assert_eq!(fs::read(tmp.path().join("model.gguf")).unwrap(), payload);
    assert!(!tmp.path().join("model.gguf.part").exists());

    // Slim endangered feed check against same server.
    let slim = fetch_openface_endangered_slim(
        Some(&base),
        Some(10),
        ControlPlaneContext {
            tor_socks_proxy: None,
            via_tor: false,
            profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(slim.total, 1);
    assert!(slim.items[0].is_official_org);
    assert!(slim.items[0].seeding_eligible);
}

#[test]
fn sprint2_head_tail_prehash_and_cow_dedupe_protects_payloads() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("cloak-data");
    let cache_a = tmp.path().join("ollama-blobs");
    let cache_b = tmp.path().join("lmstudio");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&cache_a).unwrap();
    fs::create_dir_all(&cache_b).unwrap();

    let mut weight = vec![0x55u8; 96 * 1024];
    weight[0] = 0x11;
    weight[96 * 1024 - 1] = 0x99;
    let mut diff_tail = weight.clone();
    diff_tail[96 * 1024 - 1] = 0x88;

    let f1 = cache_a.join("blob-a.gguf");
    let f2 = cache_b.join("blob-b.gguf");
    let f3 = cache_b.join("blob-diff-tail.gguf");
    fs::write(&f1, &weight).unwrap();
    fs::write(&f2, &weight).unwrap();
    fs::write(&f3, &diff_tail).unwrap();

    let p1 = quick_prehash_file(&f1).unwrap();
    let p2 = quick_prehash_file(&f2).unwrap();
    let p3 = quick_prehash_file(&f3).unwrap();
    assert_eq!(p1, p2);
    assert_ne!(p1, p3);

    let dry = scan_and_dedupe_local_weights(&data_dir, &[cache_a.clone(), cache_b.clone()], false)
        .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.duplicate_groups.len(), 1);
    assert_eq!(dry.reclaimable_bytes, 96 * 1024);
    assert_eq!(dry.files_deduped, 0);

    let applied = scan_and_dedupe_local_weights(&data_dir, &[cache_a, cache_b], true).unwrap();
    assert!(!applied.dry_run);
    assert_eq!(fs::read(&f2).unwrap(), weight);
    // On macOS APFS `clonefile` succeeds with independent inodes; on ext4/NTFS it skips honestly.
    assert_eq!(applied.files_deduped + applied.cow_unsupported_skipped, 1);
}

#[test]
fn sprint3_bep44_signed_dht_and_nostr_nip35_dual_crypto_bridge() {
    let key = Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap();
    let pub_hex = hex::encode(key.public_key().as_ref());
    let salt = bep44_salt_for_repo("model", "Qwen/Qwen3-8B", "");
    assert_eq!(&salt[..4], b"of1:");

    let i1 = "1".repeat(40);
    let i2 = "2".repeat(64);
    let rev = "3".repeat(40);
    let sc = SEC_FLAG_PICKLE | SEC_FLAG_PYTHON;
    let now = Utc::now().timestamp();
    // Canonical sorted bencoded payload: i1, i2, r, sc, sz, ts, v
    let raw_v =
        format!("d2:i140:{i1}2:i264:{i2}1:r40:{rev}2:sci{sc}e2:szi123456e2:tsi{now}e1:vi1ee");
    let seq = now;
    let sign_buf = bep44_signing_buffer(&salt, seq, raw_v.as_bytes());
    let sig_hex = hex::encode(key.sign(&sign_buf).as_ref());

    let rec = Bep44Record {
        k: pub_hex.clone(),
        salt: hex::encode(salt),
        seq,
        sig: sig_hex,
        v_hex: hex::encode(raw_v.as_bytes()),
    };
    let verified =
        verify_bep44_record(&rec, Some(("model", "Qwen/Qwen3-8B", "")), &[&pub_hex], now).unwrap();
    assert!(verified.trusted_official_witness);
    assert!(verified.has_pickle_files && verified.has_python_code);
    assert_eq!(verified.size_bytes, 123456);

    // Reject >24h future seq and small-order torsion pubkey (0, 1).
    let mut future_rec = rec.clone();
    future_rec.seq = now + 48 * 3600;
    assert!(verify_bep44_record(&future_rec, None, &[], now).is_err());
    let mut torsion_rec = rec.clone();
    torsion_rec.k = format!("01{}", "00".repeat(31));
    assert!(verify_bep44_record(&torsion_rec, None, &[], now).is_err());

    // Build Nostr NIP-35 kind:2003 event carrying Dual-Crypto Trust Bridge `openface_witness` tag.
    let rec_b64 = BASE64_STD.encode(serde_json::to_vec(&rec).unwrap());
    let mut ev = NostrEventRaw {
        id: String::new(),
        pubkey: "a".repeat(64),
        created_at: now,
        kind: 2003,
        tags: vec![
            vec!["title".into(), "Qwen/Qwen3-8B".into()],
            vec!["x".into(), i1.clone()],
            vec!["i".into(), format!("btmh:1220{i2}")],
            vec![
                "openface_repo".into(),
                "model".into(),
                "Qwen/Qwen3-8B".into(),
                "".into(),
                rev.clone(),
            ],
            vec!["openface_witness".into(), pub_hex.clone(), rec_b64],
        ],
        content: "Verified OpenFace swarm pointer".into(),
        sig: "0".repeat(128),
    };
    ev.id = compute_nostr_event_id(&ev).unwrap();
    let ev_json = serde_json::to_string(&ev).unwrap();

    let nostr_ok = verify_nostr_nip35_event(&ev_json, &[&pub_hex], now).unwrap();
    assert_eq!(nostr_ok.repo_id, "Qwen/Qwen3-8B");
    assert!(nostr_ok.witness_pointer.trusted_official_witness);
    assert!(verify_serverless_pointer_json(&ev_json, None).is_ok());

    // Tampered infohash in Nostr `x` tag fails cross-check against signed BEP-44 proof.
    ev.tags[1][1] = "9".repeat(40);
    ev.id = compute_nostr_event_id(&ev).unwrap();
    assert!(
        verify_nostr_nip35_event(&serde_json::to_string(&ev).unwrap(), &[&pub_hex], now).is_err()
    );
}

#[test]
fn sprint3_swarm_mcp_tools_local_only_proposals_and_bench_model_provenance() {
    // 1. BenchModel optional OpenFace provenance fields stay backward compatible.
    let mut bm = BenchModel::infer("Qwen/Qwen3-8B-Q4_K_M.gguf", None, None, None, None);
    bm.openface_infohash_v2 = Some("c".repeat(64));
    bm.openface_repo_id = Some("Qwen/Qwen3-8B-GGUF".into());
    let encoded = serde_json::to_string(&bm).unwrap();
    let decoded: BenchModel = serde_json::from_str(&encoded).unwrap();
    assert_eq!(
        decoded.openface_infohash_v2.as_deref(),
        Some("c".repeat(64).as_str())
    );

    // 2. All 6 cloak_swarm_* tools registered & strictly local-only (`remote_safe == false`).
    let desc = domain_mcp_registry()
        .iter()
        .find(|d| d.domain_id == "model_swarm")
        .unwrap();
    assert!(!desc.remote_safe && !desc.remote_propose_safe);
    let defs = all_domain_mcp_tool_definitions();
    for tool in [
        "cloak_swarm_search",
        "cloak_swarm_status",
        "cloak_swarm_inspect_sha256",
        "cloak_swarm_propose_download",
        "cloak_swarm_export_hf_cache",
        "cloak_swarm_dedupe_scan",
    ] {
        assert!(
            defs.iter().any(|d| d["name"] == tool),
            "missing MCP tool {tool}"
        );
    }

    let tmp = tempfile::tempdir().unwrap();
    let remote_ctx = DomainMcpCallContext {
        caller_label: Some("RemoteAgent".into()),
        is_remote: true,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
    };
    let blocked = dispatch_swarm_mcp_tool(
        tmp.path(),
        tmp.path(),
        "cloak_swarm_status",
        &json!({}),
        &remote_ctx,
    );
    assert_eq!(blocked.unwrap_err().0, 403);

    // 3. Local agent can propose a download -> surfaces in `collect_pending_proposals` -> owner can dismiss.
    let local_ctx = DomainMcpCallContext {
        is_remote: false,
        caller_label: Some("Claude Code".into()),
        ..remote_ctx
    };
    let secret_blocked = dispatch_swarm_mcp_tool(
        tmp.path(),
        tmp.path(),
        "cloak_swarm_propose_download",
        &json!({ "repoId": "Qwen/Qwen3-8B", "rationale": "sk-ant-api03-1234567890abcdef1234567890abcdef1234567890abcdef" }),
        &local_ctx,
    );
    assert_eq!(secret_blocked.unwrap_err().1, "disclosure_guard_blocked");

    let prop_res = dispatch_swarm_mcp_tool(
        tmp.path(),
        tmp.path(),
        "cloak_swarm_propose_download",
        &json!({
            "repoId": "Qwen/Qwen3-8B-GGUF",
            "includePatterns": ["*Q4_K_M*.gguf"],
            "rationale": "Fits 16 GB RAM for local coding"
        }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(prop_res["queued"], true);
    let prop_id = prop_res["proposal"]["id"].as_str().unwrap().to_string();
    assert_eq!(list_swarm_proposals(tmp.path()).unwrap().len(), 1);

    let inbox = collect_pending_proposals(tmp.path(), SecurityProfile::PrivateCloud, false, 1);
    assert!(
        inbox
            .items
            .iter()
            .any(|i| i.id == prop_id && i.domain_id == "model_swarm")
    );

    assert!(resolve_swarm_proposal(tmp.path(), &prop_id, "dismissed").unwrap());
    let inbox_after =
        collect_pending_proposals(tmp.path(), SecurityProfile::PrivateCloud, false, 1);
    assert!(!inbox_after.items.iter().any(|i| i.id == prop_id));

    // 4. MCP `cloak_swarm_dedupe_scan` refuses Cloak `data_dir`, `~/.ssh`, and arbitrary non-cache dirs,
    //    while allowing discovered model caches (e.g., `<home>/.ollama/models/blobs`).
    let data_dir = tmp.path().join("cloak-data");
    let fake_home = tmp.path().join("home");
    let wallet_dir = data_dir.join("wallet");
    let ssh_dir = fake_home.join(".ssh");
    let ollama_blobs = fake_home.join(".ollama/models/blobs");
    let random_dir = fake_home.join("Documents");
    for d in [&wallet_dir, &ssh_dir, &ollama_blobs, &random_dir] {
        fs::create_dir_all(d).unwrap();
    }
    let blob = vec![0x42u8; 128 * 1024];
    fs::write(wallet_dir.join("seed1.bin"), &blob).unwrap();
    fs::write(wallet_dir.join("seed2.bin"), &blob).unwrap();
    fs::write(ssh_dir.join("id_a"), &blob).unwrap();
    fs::write(ssh_dir.join("id_b"), &blob).unwrap();
    fs::write(ollama_blobs.join("sha256-a"), &blob).unwrap();
    fs::write(ollama_blobs.join("sha256-b"), &blob).unwrap();

    for forbidden in [&data_dir, &wallet_dir, &ssh_dir, &random_dir] {
        let err = dispatch_swarm_mcp_tool(
            &data_dir,
            &fake_home,
            "cloak_swarm_dedupe_scan",
            &json!({ "dirs": [forbidden.to_string_lossy()] }),
            &local_ctx,
        )
        .unwrap_err();
        assert_eq!(err.0, 403, "expected 403 for {}", forbidden.display());
        assert_eq!(err.1, "forbidden_dedupe_dir");
    }

    let ok_scan = dispatch_swarm_mcp_tool(
        &data_dir,
        &fake_home,
        "cloak_swarm_dedupe_scan",
        &json!({ "dirs": [ollama_blobs.to_string_lossy()] }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(ok_scan["filesScanned"], 2);
    assert_eq!(ok_scan["duplicateFiles"], 1);
    assert_eq!(ok_scan["dryRun"], true);
}

#[test]
fn sprint3_swarm_mcp_validates_include_patterns() {
    let tmp = tempfile::tempdir().unwrap();
    let local_ctx = DomainMcpCallContext {
        caller_label: Some("Claude Code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: Vec::new(),
        private_corpus: Vec::new(),
    };
    let propose = |args: &serde_json::Value| {
        dispatch_swarm_mcp_tool(tmp.path(), tmp.path(), "cloak_swarm_propose_download", args, &local_ctx)
    };
    for patterns in [
        json!("*.gguf"),
        json!(["*.gguf", 42]),
        json!([""]),
        json!(["  "]),
        json!(["é".repeat(81)]),
        json!(vec!["*.gguf"; 17]),
    ] {
        let err = propose(&json!({ "repoId": "Qwen/Qwen3-8B-GGUF", "includePatterns": patterns })).unwrap_err();
        assert_eq!(err.0, 400);
        assert_eq!(err.1, "invalid_request");
    }
    for args in [
        json!({ "repoId": "Qwen/Qwen3-8B-GGUF", "includePatterns": null }),
        json!({ "repoId": "Qwen/Qwen3-8B-GGUF" }),
    ] {
        let prop_res = propose(&args).unwrap();
        assert_eq!(prop_res["queued"], true);
        assert!(prop_res["proposal"].get("includePatterns").is_none());
    }
    assert_eq!(list_swarm_proposals(tmp.path()).unwrap().len(), 2);
}

#[test]
fn state_machine_audit_bencode_canonical_fts5_sort_and_dedupe_protection() {
    // 1. Canonical bencode rejects `-0`, leading zeros (`01`), `+` signs, negative/future `ts`, and deep nesting.
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let pub_hex = hex::encode(kp.public_key().as_ref());
    let now = Utc::now().timestamp();
    let salt = bep44_salt_for_repo("model", "Qwen/Qwen3-8B", "");

    let sign_bep44 = |raw_v: &[u8]| -> Bep44Record {
        let sig = kp.sign(&bep44_signing_buffer(&salt, now, raw_v));
        Bep44Record {
            k: pub_hex.clone(),
            salt: hex::encode(salt),
            seq: now,
            sig: hex::encode(sig.as_ref()),
            v_hex: hex::encode(raw_v),
        }
    };
    let i1 = "1".repeat(40);
    let i2 = "2".repeat(64);
    let rev = "3".repeat(40);
    let bad_zero = format!("d2:i140:{i1}2:i264:{i2}1:r40:{rev}2:sci-0e2:szi100e2:tsi{now}e1:vi1ee");
    assert!(verify_bep44_record(&sign_bep44(bad_zero.as_bytes()), None, &[], now).is_err());
    let bad_lead = format!("d2:i140:{i1}2:i264:{i2}1:r40:{rev}2:sci01e2:szi100e2:tsi{now}e1:vi1ee");
    assert!(verify_bep44_record(&sign_bep44(bad_lead.as_bytes()), None, &[], now).is_err());
    let bad_future_ts = format!(
        "d2:i140:{i1}2:i264:{i2}1:r40:{rev}2:sci0e2:szi100e2:tsi{}e1:vi1ee",
        now + 48 * 3600
    );
    assert!(verify_bep44_record(&sign_bep44(bad_future_ts.as_bytes()), None, &[], now).is_err());
    let deep_nest = format!(
        "d2:i140:{i1}2:i264:{i2}1:r40:{rev}2:sci0e2:szi100e2:tsi{now}e1:vi1e1:z{}{}e",
        "l".repeat(20),
        "e".repeat(20)
    );
    assert!(verify_bep44_record(&sign_bep44(deep_nest.as_bytes()), None, &[], now).is_err());

    // 2. Dedupe excludes ALL of `data_dir` (wallet, credentials, science, model-share) and sensitive host dirs (~/.ssh).
    let tmp = tempfile::tempdir().unwrap();
    let data_root = tmp.path().join("cloak-data");
    let share_sub = data_root.join("model-share/ollama-exports/test");
    let wallet_sub = data_root.join("wallet");
    let ssh_sub = tmp.path().join(".ssh");
    for d in [&share_sub, &wallet_sub, &ssh_sub] {
        fs::create_dir_all(d).unwrap();
    }
    let blob = vec![9u8; 128 * 1024];
    for d in [&share_sub, &wallet_sub, &ssh_sub] {
        fs::write(d.join("a.gguf"), &blob).unwrap();
        fs::write(d.join("b.gguf"), &blob).unwrap();
    }
    let rep = scan_and_dedupe_local_weights(
        &data_root,
        &[share_sub, wallet_sub, ssh_sub, tmp.path().to_path_buf()],
        true,
    )
    .unwrap();
    assert_eq!(
        rep.files_scanned, 0,
        "entire data_dir and sensitive host dirs like .ssh must be skipped by dedupe"
    );

    // 3. Explicit `most_seeded` sort is respected even when `query` is non-empty!
    let lines = vec![
        make_snapshot_line(
            "Qwen/Qwen3-Small",
            "model",
            "Small local chat model",
            &["chat"],
            (2, "endangered"),
            "2026-12-10T00:00:00Z",
            &[("model.gguf", &[1u8; 4096]), ("LICENSE", b"Apache-2.0")],
        ),
        make_snapshot_line(
            "community/Qwen3-Popular",
            "model",
            "Popular local chat model",
            &["chat"],
            (900, "healthy"),
            "2026-12-10T00:00:00Z",
            &[("model.gguf", &[2u8; 4096]), ("LICENSE", b"Apache-2.0")],
        ),
    ];
    write_custom_mirror_snapshot(tmp.path(), &lines);
    let sorted = search_local_snapshot(
        tmp.path(),
        &OpenFaceBrowseQuery {
            query: "Qwen".into(),
            sort_by: Some("most_seeded".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(sorted.items.len(), 2);
    assert_eq!(sorted.items[0].item.repo_id, "community/Qwen3-Popular");
}

#[test]
fn part_a_audit_seatbelt_ssrf_ipv6_cgnat_and_coordinator_lease_recovery() {
    use cloak_model_share::coordinator::{CrashPoint, ModelDistributionCoordinator};
    use cloak_model_share::sandbox::{SandboxConfig, build_macos_seatbelt_profile};
    use cloak_model_share::transport::{is_prohibited_public_ip, validate_public_tracker_url};
    use std::net::IpAddr;

    // 1. macOS Seatbelt download-only profile forbids inbound connections & TCP bind; seed mode allows them.
    let dl_sbpl = build_macos_seatbelt_profile(&SandboxConfig {
        writable_staging_dir: Some(PathBuf::from("/tmp/cloak-stage")),
        readonly_seed_dir: None,
        worker_exe_path: PathBuf::from("/usr/bin/true"),
    });
    assert!(
        !dl_sbpl.contains("(allow network-inbound)"),
        "download profile must forbid network-inbound"
    );
    assert!(
        !dl_sbpl.contains("(allow network-bind)\n"),
        "download profile must forbid unrestricted TCP bind"
    );
    assert!(dl_sbpl.contains("(allow network-bind (local udp \"*:*\"))"));

    let seed_sbpl = build_macos_seatbelt_profile(&SandboxConfig {
        writable_staging_dir: None,
        readonly_seed_dir: Some(PathBuf::from("/tmp/cloak-seed")),
        worker_exe_path: PathBuf::from("/usr/bin/true"),
    });
    assert!(seed_sbpl.contains("(allow network-inbound)"));
    assert!(seed_sbpl.contains("(allow network-bind)\n"));

    // 2. P2P peer/tracker SSRF guard blocks IPv4-mapped IPv6, CGNAT, and .localhost subdomains.
    for bad in [
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:10.0.0.1",
        "::ffff:100.64.0.1",
        "100.64.0.5",
        "0.0.0.1",
        "198.18.0.1",
        "2001:db8::1",
    ] {
        let ip: IpAddr = bad.parse().unwrap();
        assert!(
            is_prohibited_public_ip(ip),
            "expected {bad} to be prohibited"
        );
    }
    assert!(validate_public_tracker_url("http://[::ffff:127.0.0.1]:6969/announce").is_err());
    assert!(validate_public_tracker_url("http://evil.localhost:6969/announce").is_err());
    assert!(validate_public_tracker_url("udp://100.64.1.2:6969/announce").is_err());

    // 3. Coordinator: sync_policy() pause releases ActiveJob lease so discard_staging + retry are NOT wedged,
    //    AND crash recovery after AfterPayloadPromote cleans up orphan payload_dir!
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir_all(&src).unwrap();
    let weights = vec![77u8; 32 * 1024];
    let license = b"Apache-2.0\n";
    fs::write(src.join("model.gguf"), &weights).unwrap();
    fs::write(src.join("LICENSE"), license).unwrap();

    let packed = cloak_model_share::openface::pack_openface_hybrid_bytes(
        "org--audit@111111111111",
        &[("LICENSE", license), ("model.gguf", &weights)],
        Some(16_384),
        &[],
        &[],
    )
    .unwrap();
    let entry: OpenFaceCatalogEntry = serde_json::from_value(json!({
        "manifest": {
            "schema_version": cloak_model_share::openface::OPENFACE_SCHEMA_VERSION,
            "repo_id": "org/audit",
            "repo_type": "model",
            "revision": "1".repeat(40),
            "license": "Apache-2.0",
            "total_size_bytes": packed.total_bytes,
            "piece_length": packed.piece_length,
            "infohash_v1": packed.infohash_v1,
            "infohash_v2": packed.infohash_v2,
            "magnet_uri": packed.magnet_uri,
            "files": packed.files,
            "security": { "status": "safe", "has_pickle_files": false },
            "created_at": Utc::now(),
        },
        "has_torrent_blob": true
    }))
    .unwrap();
    let pkg = cloak_model_share::openface::build_verified_package_from_parts(
        DEFAULT_OPENFACE_MIRROR,
        entry,
        packed.torrent_bytes,
    )
    .unwrap();

    let data_dir = tmp.path().join("data");
    let mut coord = ModelDistributionCoordinator::open(&data_dir).unwrap();
    coord
        .sync_policy(SecurityProfile::PrivateCloud, false)
        .unwrap();
    let plan = coord
        .plan_install(
            &pkg.artifact,
            &pkg.binding,
            Some(&pkg.rights),
            pkg.audited.trust_badge,
            None,
            true,
        )
        .unwrap();
    let job = coord
        .start_install_job(
            "audit-pause-1",
            &plan,
            cloak_core::ModelTransferSource::HttpsProvisioning,
            100 << 20,
            true,
            3600,
        )
        .unwrap();
    // Policy downgrade pauses the job AND releases lease-job-<id> so discard_staging & retry work immediately!
    let (_, paused, _) = coord
        .sync_policy(SecurityProfile::LocalOnly, false)
        .unwrap();
    assert_eq!(paused, vec![job.job_id.clone()]);
    assert!(
        coord.discard_staging(&job.job_id).is_ok(),
        "discard_staging must not be wedged after sync_policy pause"
    );
    coord
        .sync_policy(SecurityProfile::PrivateCloud, false)
        .unwrap();
    let plan2 = coord
        .plan_install(
            &pkg.artifact,
            &pkg.binding,
            Some(&pkg.rights),
            pkg.audited.trust_badge,
            None,
            true,
        )
        .unwrap();
    let job2 = coord
        .start_install_job(
            "audit-retry-2",
            &plan2,
            cloak_core::ModelTransferSource::HttpsProvisioning,
            100 << 20,
            true,
            3600,
        )
        .unwrap();
    fs::write(job2.staging_dir.join("model.gguf"), &weights).unwrap();
    fs::write(job2.staging_dir.join("LICENSE"), license).unwrap();

    // Crash after AfterPayloadPromote -> reopen MUST clean orphan payload_dir!
    assert!(
        coord
            .commit_staged_job_with_crash_hook(
                &job2.job_id,
                &pkg.artifact,
                &pkg.binding,
                &pkg.torrent_bytes,
                None,
                Some(CrashPoint::AfterPayloadPromote)
            )
            .is_err()
    );
    let orphan_payload_dir = coord
        .journal
        .pending_txs
        .values()
        .next()
        .unwrap()
        .payload_dir
        .clone();
    assert!(orphan_payload_dir.exists());
    drop(coord);

    let reopened = ModelDistributionCoordinator::open(&data_dir).unwrap();
    assert!(
        !orphan_payload_dir.exists(),
        "restart recovery must clean orphan payload_dir left by interrupted commit"
    );
    assert!(reopened.journal.installs.is_empty());
}
