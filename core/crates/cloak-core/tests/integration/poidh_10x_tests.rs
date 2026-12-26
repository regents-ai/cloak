use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use cloak_core::poidh::{
    PoidhError, PoidhExecuteTxRequest, PoidhFeedFilter, PoidhFeedSort, PoidhMcpContext,
    PoidhNetwork, PoidhOpStatus, PoidhPinProofRequest, PoidhPinningProvider, PoidhPrepareTxRequest,
    PoidhRpcPolicy, PoidhTxAction, clear_poidh_pinning_config, create_poidh_wallet,
    decode_chainlink_eth_usd_round, dismiss_prepared_poidh_op, dispatch_poidh_mcp_tool,
    execute_prepared_poidh_tx, fetch_poidh_bounties_feed, fetch_poidh_claim_media, list_poidh_ops,
    pin_scrubbed_proof_for_claim, poidh_pinning_status, preflight_proof_file,
    prepare_poidh_tx_proposal, save_poidh_draft, save_poidh_pinning_config,
    shield_step1_transfer_base_eth_tor, sniff_safe_raster_mime, validate_resolved_media_addrs,
};
use cloak_core::{
    PendingProposalStatus, PolicyDimensions, PolicyEpochStore, SecurityProfile,
    collect_pending_proposals,
};
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[test]
fn poidh_10x_media_magic_byte_sniffing_rejects_svg_html_and_scripts() {
    assert_eq!(
        sniff_safe_raster_mime(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00]),
        Some("image/png")
    );
    assert_eq!(
        sniff_safe_raster_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
        Some("image/jpeg")
    );
    assert_eq!(sniff_safe_raster_mime(b"GIF89a..."), Some("image/gif"));
    assert_eq!(
        sniff_safe_raster_mime(b"RIFF\x10\x00\x00\x00WEBPxxxx"),
        Some("image/webp")
    );
    // Active/vector/web payloads must be hard-rejected.
    assert_eq!(
        sniff_safe_raster_mime(
            b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>"
        ),
        None
    );
    assert_eq!(
        sniff_safe_raster_mime(b"<!DOCTYPE html><html></html>"),
        None
    );
    assert_eq!(sniff_safe_raster_mime(b"%PDF-1.7\n"), None);
}

#[test]
fn poidh_10x_chainlink_eth_usd_decoder_guards_negative_zero_and_valid() {
    let mut valid = [0u8; 160];
    // answer = 3420_50000000 ($3,420.50 with 8 decimals)
    let answer: u128 = 342_050_000_000;
    valid[48..64].copy_from_slice(&answer.to_be_bytes());
    let updated_at: u64 = 1_797_300_000;
    valid[120..128].copy_from_slice(&updated_at.to_be_bytes());
    let (price, ts) = decode_chainlink_eth_usd_round(&valid).unwrap();
    assert!((price - 3420.5).abs() < 1e-6);
    assert_eq!(ts, updated_at);

    // Negative int256 (two's complement MSB set) must fail.
    let mut negative = valid;
    negative[32] = 0xFF;
    assert!(matches!(
        decode_chainlink_eth_usd_round(&negative),
        Err(PoidhError::RpcDecode(_))
    ));

    // Zero price must fail.
    let mut zero = valid;
    zero[32..64].fill(0);
    assert!(matches!(
        decode_chainlink_eth_usd_round(&zero),
        Err(PoidhError::RpcDecode(_))
    ));
}

#[test]
fn poidh_10x_pinning_config_seals_owner_only_and_enforces_loopback_kubo() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();

    assert!(!poidh_pinning_status(data_dir).configured);

    // Non-loopback Kubo endpoint must be rejected.
    assert!(matches!(
        save_poidh_pinning_config(
            data_dir,
            PoidhPinningProvider::LocalKubo,
            None,
            Some("https://evil.example:5001")
        ),
        Err(PoidhError::UnsafeProofUrl(_))
    ));

    // Valid loopback Kubo succeeds and reports configured without leaking credentials.
    let st = save_poidh_pinning_config(
        data_dir,
        PoidhPinningProvider::LocalKubo,
        None,
        Some("http://127.0.0.1:5001"),
    )
    .unwrap();
    assert!(st.configured);
    assert_eq!(st.provider, Some(PoidhPinningProvider::LocalKubo));

    // Clear removes pinning.seal cleanly.
    let cleared = clear_poidh_pinning_config(data_dir).unwrap();
    assert!(!cleared.configured);

    // Pinata JWT rejects whitespace / too short and seals valid JWT cleanly.
    assert!(
        save_poidh_pinning_config(
            data_dir,
            PoidhPinningProvider::PinataJwt,
            Some("short"),
            None
        )
        .is_err()
    );
    let pinata = save_poidh_pinning_config(
        data_dir,
        PoidhPinningProvider::PinataJwt,
        Some("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.testtokenpayload"),
        None,
    )
    .unwrap();
    assert!(pinata.configured);
    assert_eq!(pinata.provider, Some(PoidhPinningProvider::PinataJwt));
}

#[tokio::test]
async fn poidh_10x_feed_etag_media_unwrapping_and_proposal_inbox_e2e() {
    let feed_hits = Arc::new(AtomicUsize::new(0));
    let feed_hits_c = Arc::clone(&feed_hits);

    let png_bytes: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
    let png_c = png_bytes.clone();

    let app = Router::new()
        .route(
            "/bounties/data",
            get(move |headers: HeaderMap| {
                let hits = Arc::clone(&feed_hits_c);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    if headers
                        .get("if-none-match")
                        .and_then(|v| v.to_str().ok())
                        == Some("\"v1-poidh\"")
                    {
                        return StatusCode::NOT_MODIFIED.into_response();
                    }
                    let body = json!({
                        "items": [
                            {
                                "id": 1271, "onChainId": 285, "chainId": 8453,
                                "url": "https://poidh.xyz/base/bounty/1271",
                                "title": "Zero claim high reward", "description": "Take a sunset photo.",
                                "amount": "500000000000000000", "priceUsd": 1700.0,
                                "issuer": "0x1111111111111111111111111111111111111111",
                                "inProgress": true, "isCanceled": false, "isVoting": false,
                                "isMultiplayer": true, "isJoinedBounty": false,
                                "hasClaims": false, "hasParticipants": false,
                                "createdAt": "1797300000", "album": "publicgoods"
                            },
                            {
                                "id": 42, "onChainId": 42, "chainId": 666666666,
                                "url": "https://poidh.xyz/degen/bounty/42",
                                "title": "Retired Degen", "description": "Must be skipped",
                                "amount": "1000",
                                "issuer": "0x1111111111111111111111111111111111111111",
                                "inProgress": true, "isCanceled": false, "isVoting": false,
                                "isMultiplayer": false, "hasClaims": false, "hasParticipants": false
                            }
                        ],
                        "nextCursor": "next-1"
                    });
                    let mut resp = Json(body).into_response();
                    resp.headers_mut()
                        .insert("etag", HeaderValue::from_static("\"v1-poidh\""));
                    resp
                }
            }),
        )
        .route(
            "/meta.json",
            get(|State(base_url): State<String>| async move {
                Json(json!({
                    "name": "Sunset Proof",
                    "description": "Clean photo",
                    "image": format!("{base_url}/proof.png")
                }))
            }),
        )
        .route(
            "/proof.png",
            get(move || {
                let bytes = png_c.clone();
                async move { (StatusCode::OK, [("content-type", "image/png")], bytes) }
            }),
        )
        .route(
            "/evil.svg",
            get(|| async {
                (
                    StatusCode::OK,
                    [("content-type", "image/svg+xml")],
                    "<svg><script>alert(1)</script></svg>",
                )
            }),
        )
        .route(
            "/rpc",
            post(|Json(batch): Json<Vec<Value>>| async move {
                let mut pw = vec![0u8; 32];
                pw[31] = 10; // 10 wei withdrawable
                let pw_hex = format!("0x{}", hex::encode(pw));
                let out: Vec<Value> = batch
                    .into_iter()
                    .map(|req| {
                        let id = req["id"].as_u64().unwrap_or(0);
                        let method = req["method"].as_str().unwrap_or("");
                        match method {
                            "eth_chainId" => json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"}),
                            "eth_getCode" => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                            "eth_getBalance" => json!({"jsonrpc": "2.0", "id": id, "result": "0xde0b6b3a7640000"}),
                            "eth_getTransactionCount" => json!({"jsonrpc": "2.0", "id": id, "result": "0x1"}),
                            "eth_getBlockByNumber" => json!({"jsonrpc": "2.0", "id": id, "result": {"baseFeePerGas": "0x3b9aca00", "timestamp": "0x69400000"}}),
                            "eth_maxPriorityFeePerGas" => json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"}),
                            "eth_estimateGas" => json!({"jsonrpc": "2.0", "id": id, "result": "0xc350"}),
                            "eth_call" => json!({"jsonrpc": "2.0", "id": id, "result": pw_hex}),
                            _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                        }
                    })
                    .collect();
                Json(Value::Array(out))
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let router = app.with_state(base_url.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("{base_url}/rpc")),
        allow_loopback_rpc_for_test: true,
    };

    // 1. Feed fetch filters retired Degen and hits ETag 304 on second call.
    let filter = PoidhFeedFilter {
        zero_claims_only: true,
        sort: PoidhFeedSort::HighestReward,
        base_url_override: Some(base_url.clone()),
        ..Default::default()
    };
    let first = fetch_poidh_bounties_feed(&filter, &policy).await.unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.skipped_legacy_or_invalid, 1);
    assert!(!first.cached_not_modified);
    assert_eq!(first.items[0].album.as_deref(), Some("publicgoods"));

    let second = fetch_poidh_bounties_feed(&filter, &policy).await.unwrap();
    assert!(second.cached_not_modified);
    assert_eq!(second.items.len(), 1);

    // 2. Claim media unwraps ERC-721 JSON -> PNG and hard-rejects SVG.
    let media = fetch_poidh_claim_media(&format!("{base_url}/meta.json"), &policy)
        .await
        .unwrap();
    assert_eq!(media.mime_type, "image/png");
    assert_eq!(media.metadata_name.as_deref(), Some("Sunset Proof"));

    assert!(matches!(
        fetch_poidh_claim_media(&format!("{base_url}/evil.svg"), &policy).await,
        Err(PoidhError::UnsafeProofUrl(_))
    ));

    // 3. Agent proposal surfaces in Personal Agent Home collect_pending_proposals & respects PolicyEpoch.
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();
    create_poidh_wallet(data_dir).unwrap();
    let req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::Withdraw {
            network: PoidhNetwork::Base,
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    let prop = prepare_poidh_tx_proposal(&req, "Claude Code", "Withdraw earned Base bounty ETH", 7)
        .await
        .unwrap();
    assert_eq!(prop.proposed_by.as_deref(), Some("Claude Code"));
    assert_eq!(prop.policy_epoch, Some(7));

    let snap_ok = collect_pending_proposals(data_dir, SecurityProfile::PrivateCloud, false, 7);
    let item = snap_ok
        .items
        .iter()
        .find(|i| i.domain_id == "poidh" && i.id == prop.op_id)
        .expect("POIDH proposal in unified inbox");
    assert_eq!(item.status, PendingProposalStatus::Pending);

    // PolicyEpoch bump must mark proposal Stale!
    let snap_drifted = collect_pending_proposals(data_dir, SecurityProfile::PrivateCloud, false, 8);
    let drifted = snap_drifted
        .items
        .iter()
        .find(|i| i.domain_id == "poidh" && i.id == prop.op_id)
        .expect("POIDH proposal still visible as stale");
    assert_eq!(drifted.status, PendingProposalStatus::Stale);

    // Dismiss removes unsigned prepared proposal cleanly.
    assert!(dismiss_prepared_poidh_op(data_dir, &prop.op_id).unwrap());
    let snap_after = collect_pending_proposals(data_dir, SecurityProfile::PrivateCloud, false, 7);
    assert!(!snap_after.items.iter().any(|i| i.id == prop.op_id));

    // 4. Private Funds Step-1 Base ETH transfer MUST reject clearnet when not in loopback test mode.
    let no_tor_policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: None,
        allow_loopback_rpc_for_test: false,
    };
    assert!(matches!(
        shield_step1_transfer_base_eth_tor(
            data_dir,
            "0x1111111111111111111111111111111111111111",
            "1000000000000000",
            &no_tor_policy
        )
        .await,
        Err(PoidhError::Blocked(_))
    ));

    server.abort();
}

#[tokio::test]
async fn poidh_10x_execute_prepared_tx_rejects_drifted_policy_epoch() {
    let broadcast_hits = Arc::new(AtomicUsize::new(0));
    let broadcast_hits_c = Arc::clone(&broadcast_hits);

    let app = Router::new().route(
        "/rpc",
        post(move |Json(batch): Json<Vec<Value>>| {
            let hits = Arc::clone(&broadcast_hits_c);
            async move {
                let mut pw = vec![0u8; 32];
                pw[31] = 10;
                let pw_hex = format!("0x{}", hex::encode(pw));
                let out: Vec<Value> = batch
                    .into_iter()
                    .map(|req| {
                        let id = req["id"].as_u64().unwrap_or(0);
                        let method = req["method"].as_str().unwrap_or("");
                        if method == "eth_sendRawTransaction" {
                            hits.fetch_add(1, Ordering::SeqCst);
                        }
                        match method {
                            "eth_chainId" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"})
                            }
                            "eth_getCode" => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                            "eth_getBalance" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0xde0b6b3a7640000"})
                            }
                            "eth_getTransactionCount" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0x1"})
                            }
                            "eth_getBlockByNumber" => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {"baseFeePerGas": "0x3b9aca00", "timestamp": "0x69400000"}
                            }),
                            "eth_maxPriorityFeePerGas" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"})
                            }
                            "eth_estimateGas" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0xc350"})
                            }
                            "eth_call" => json!({"jsonrpc": "2.0", "id": id, "result": pw_hex}),
                            _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                        }
                    })
                    .collect();
                Json(Value::Array(out))
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();
    create_poidh_wallet(data_dir).unwrap();

    // Establish live PolicyEpoch = 1.
    let dims1 = PolicyDimensions::default();
    let snap1 = PolicyEpochStore::open(data_dir)
        .observe(dims1.clone(), Utc::now())
        .unwrap();
    assert_eq!(snap1.policy_epoch, 1);

    let policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("{base_url}/rpc")),
        allow_loopback_rpc_for_test: true,
    };
    let req = PoidhPrepareTxRequest {
        data_dir,
        action: PoidhTxAction::Withdraw {
            network: PoidhNetwork::Base,
        },
        policy: &policy,
        private_terms: &[],
        private_corpus: &[],
    };
    let prop = prepare_poidh_tx_proposal(
        &req,
        "Claude Code",
        "Withdraw earned Base bounty ETH",
        snap1.policy_epoch,
    )
    .await
    .unwrap();

    // Advance PolicyEpoch to 2 (e.g., security posture changed).
    let mut dims2 = dims1;
    dims2.apps_paused = true;
    let snap2 = PolicyEpochStore::open(data_dir)
        .observe(dims2, Utc::now())
        .unwrap();
    assert_eq!(snap2.policy_epoch, 2);

    // Signing MUST fail closed with PoidhError::TxRejected and zero broadcasts!
    let exec_req = PoidhExecuteTxRequest {
        data_dir,
        op_id: &prop.op_id,
        reviewed_intent_hash: &prop.reviewed_intent_hash,
        human_approved: true,
        policy: &policy,
    };
    let res = execute_prepared_poidh_tx(&exec_req).await;
    assert!(
        matches!(res, Err(PoidhError::TxRejected(ref msg)) if msg.contains("epoch")),
        "expected policy epoch drift rejection, got {res:?}"
    );
    assert_eq!(broadcast_hits.load(Ordering::SeqCst), 0);

    // An agent proposal recorded with missing epoch 0 must also be rejected at signing time.
    let zero_epoch_prop = prepare_poidh_tx_proposal(&req, "Claude Code", "Missing epoch", 0)
        .await
        .unwrap();
    let zero_exec = PoidhExecuteTxRequest {
        data_dir,
        op_id: &zero_epoch_prop.op_id,
        reviewed_intent_hash: &zero_epoch_prop.reviewed_intent_hash,
        human_approved: true,
        policy: &policy,
    };
    assert!(matches!(
        execute_prepared_poidh_tx(&zero_exec).await,
        Err(PoidhError::TxRejected(_))
    ));
    assert_eq!(broadcast_hits.load(Ordering::SeqCst), 0);

    server.abort();
}

#[tokio::test]
async fn poidh_10x_pinning_enforces_kubo_profile_offline_mandatory_sha_and_url_hardening() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();

    // Kubo URL must reject non-root path, query, and fragment.
    for bad in [
        "http://127.0.0.1:5001/api/v0",
        "http://127.0.0.1:5001/?foo=bar",
        "http://127.0.0.1:5001/#frag",
    ] {
        assert!(
            matches!(
                save_poidh_pinning_config(
                    data_dir,
                    PoidhPinningProvider::LocalKubo,
                    None,
                    Some(bad)
                ),
                Err(PoidhError::UnsafeProofUrl(_))
            ),
            "expected Kubo URL '{bad}' to be rejected"
        );
    }

    // JWT rejects control/non-ASCII characters.
    assert!(matches!(
        save_poidh_pinning_config(
            data_dir,
            PoidhPinningProvider::PinataJwt,
            Some("eyJhbGciOiJIUzI1NiIs\x07InR5cCI6IkpXVCJ9"),
            None
        ),
        Err(PoidhError::Wallet(_))
    ));

    // Save clean loopback Kubo config.
    let st = save_poidh_pinning_config(
        data_dir,
        PoidhPinningProvider::LocalKubo,
        None,
        Some("http://127.0.0.1:5001/"),
    )
    .unwrap();
    assert_eq!(
        st.endpoint_display.as_deref(),
        Some("http://127.0.0.1:5001")
    );

    // Write a tiny valid PNG proof and run preflight review.
    let png_path = data_dir.join("proof.png");
    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0,
        0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xDE, 0, 0, 0, 0, b'I', b'E', b'N',
        b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&png_path, &png_bytes).unwrap();
    let review = preflight_proof_file(data_dir, &png_path, &[], &[], None).unwrap();
    assert!(review.ready);

    // 1. Missing or invalid reviewed_sha256 MUST fail closed before upload.
    let private_cloud_policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: None,
        allow_loopback_rpc_for_test: false,
    };
    let bad_sha_req = PoidhPinProofRequest {
        data_dir,
        file_path: &png_path,
        reviewed_sha256: "not-a-sha",
        claim_name: "Sunset Proof",
        claim_description: "Clean photo",
        policy: &private_cloud_policy,
        private_terms: &[],
        private_corpus: &[],
    };
    assert!(matches!(
        pin_scrubbed_proof_for_claim(&bad_sha_req).await,
        Err(PoidhError::Blocked(_))
    ));

    // 2. LocalKubo MUST be blocked under Offline, LocalOnly, and AnonCloud (Tor-only).
    for (profile, offline) in [
        (SecurityProfile::PrivateCloud, true),
        (SecurityProfile::LocalOnly, false),
        (SecurityProfile::AnonCloud, false),
    ] {
        let blocked_policy = PoidhRpcPolicy {
            profile,
            offline,
            prefer_tor: true,
            tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
            rpc_url_override: None,
            allow_loopback_rpc_for_test: false,
        };
        let req = PoidhPinProofRequest {
            data_dir,
            file_path: &png_path,
            reviewed_sha256: &review.original_sha256,
            claim_name: "Sunset Proof",
            claim_description: "Clean photo",
            policy: &blocked_policy,
            private_terms: &[],
            private_corpus: &[],
        };
        assert!(
            matches!(
                pin_scrubbed_proof_for_claim(&req).await,
                Err(PoidhError::Blocked(_))
            ),
            "expected LocalKubo blocked for profile={profile:?} offline={offline}"
        );
    }
}

#[tokio::test]
async fn poidh_10x_shield_step1_transfer_persists_pre_dispatch_journal_and_reconciles() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().to_path_buf();
    create_poidh_wallet(&data_dir).unwrap();

    let saw_dispatching_before_send = Arc::new(AtomicBool::new(false));
    let fail_send = Arc::new(AtomicBool::new(false));

    let saw_c = Arc::clone(&saw_dispatching_before_send);
    let fail_c = Arc::clone(&fail_send);
    let dir_c: PathBuf = data_dir.clone();

    let app = Router::new().route(
        "/rpc",
        post(move |Json(batch): Json<Vec<Value>>| {
            let saw = Arc::clone(&saw_c);
            let fail = Arc::clone(&fail_c);
            let dir = dir_c.clone();
            async move {
                let out: Vec<Value> = batch
                    .into_iter()
                    .map(|req| {
                        let id = req["id"].as_u64().unwrap_or(0);
                        let method = req["method"].as_str().unwrap_or("");
                        match method {
                            "eth_chainId" => json!({"jsonrpc": "2.0", "id": id, "result": "0x2105"}),
                            "eth_getBalance" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0xde0b6b3a7640000"})
                            }
                            "eth_getTransactionCount" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0x2"})
                            }
                            "eth_getBlockByNumber" => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {"baseFeePerGas": "0x3b9aca00"}
                            }),
                            "eth_maxPriorityFeePerGas" => {
                                json!({"jsonrpc": "2.0", "id": id, "result": "0xf4240"})
                            }
                            "eth_sendRawTransaction" => {
                                // Verify ops.json ALREADY holds Dispatching + tx_hash BEFORE broadcast!
                                if let Ok(ops) = list_poidh_ops(&dir)
                                    && ops.iter().any(|o| {
                                        o.action_kind == "shieldStep1TransferBaseEth"
                                            && o.status == PoidhOpStatus::Dispatching
                                            && o.tx_hash
                                                .as_deref()
                                                .is_some_and(|h| h.starts_with("0x") && h.len() == 66)
                                    })
                                {
                                    saw.store(true, Ordering::SeqCst);
                                }
                                if fail.load(Ordering::SeqCst) {
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "error": {"code": -32000, "message": "nonce too low"}
                                    })
                                } else {
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                                    })
                                }
                            }
                            _ => json!({"jsonrpc": "2.0", "id": id, "result": "0x"}),
                        }
                    })
                    .collect();
                Json(Value::Array(out))
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: Some(format!("http://{addr}/rpc")),
        allow_loopback_rpc_for_test: true,
    };

    // 0. Strict Offline Session MUST block Base ETH shield transfer even on loopback test policy.
    let mut offline_policy = policy.clone();
    offline_policy.offline = true;
    assert!(matches!(
        shield_step1_transfer_base_eth_tor(
            &data_dir,
            "0x2222222222222222222222222222222222222222",
            "1000000000000000",
            &offline_policy,
        )
        .await,
        Err(PoidhError::Blocked(_))
    ));

    // 1. Success path: Dispatching persisted pre-send, then reconciled to Submitted.
    let rcpt = shield_step1_transfer_base_eth_tor(
        &data_dir,
        "0x2222222222222222222222222222222222222222",
        "1000000000000000",
        &policy,
    )
    .await
    .unwrap();
    assert!(saw_dispatching_before_send.load(Ordering::SeqCst));
    assert_eq!(
        rcpt.tx_hash,
        "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    let ops = list_poidh_ops(&data_dir).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].status, PoidhOpStatus::Submitted);
    assert_eq!(ops[0].tx_hash.as_deref(), Some(rcpt.tx_hash.as_str()));

    // 2. RPC rejection path: transitions Dispatching -> FailedPreSend.
    fail_send.store(true, Ordering::SeqCst);
    let err = shield_step1_transfer_base_eth_tor(
        &data_dir,
        "0x2222222222222222222222222222222222222222",
        "1000000000000000",
        &policy,
    )
    .await;
    assert!(matches!(err, Err(PoidhError::TxRejected(_))));
    let ops2 = list_poidh_ops(&data_dir).unwrap();
    assert_eq!(ops2.len(), 2);
    assert_eq!(ops2[0].status, PoidhOpStatus::FailedPreSend);
    assert!(
        ops2[0]
            .last_error
            .as_deref()
            .is_some_and(|m| m.contains("nonce too low"))
    );

    server.abort();
}

#[tokio::test]
async fn poidh_10x_media_direct_https_rejects_private_and_loopback_resolved_ips() {
    assert!(matches!(
        validate_resolved_media_addrs(&[]),
        Err(PoidhError::RpcUnavailable(_))
    ));
    for bad_ip in [
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(Ipv4Addr::new(127, 0, 0, 1).to_ipv6_mapped()),
    ] {
        assert!(
            matches!(
                validate_resolved_media_addrs(&[SocketAddr::new(bad_ip, 443)]),
                Err(PoidhError::UnsafeProofUrl(_))
            ),
            "expected resolved IP {bad_ip} to be rejected"
        );
        // Mixed public + private DNS response must also be rejected!
        assert!(matches!(
            validate_resolved_media_addrs(&[
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443),
                SocketAddr::new(bad_ip, 443),
            ]),
            Err(PoidhError::UnsafeProofUrl(_))
        ));
    }
    assert!(
        validate_resolved_media_addrs(&[SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            443
        )])
        .is_ok()
    );

    let direct_policy = PoidhRpcPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        rpc_url_override: None,
        allow_loopback_rpc_for_test: false,
    };
    assert!(matches!(
        fetch_poidh_claim_media("https://169.254.169.254/latest/meta-data", &direct_policy).await,
        Err(PoidhError::UnsafeProofUrl(_))
    ));
}

#[tokio::test]
async fn poidh_state_machines_mcp_action_graph_zero_epoch_guard_and_default_wallet() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path();

    let base_ctx = PoidhMcpContext {
        data_dir,
        is_remote: false,
        security_profile: SecurityProfile::PrivateCloud,
        offline: false,
        prefer_tor: false,
        tor_socks_proxy: None,
        private_terms: &[],
        private_corpus: &[],
        app_name: Some("TestAgent"),
        policy_epoch: 0,
    };

    // 1. Fresh state (no wallet, no pinning, epoch 0): status reports exact blockers & canPropose=false.
    let s0 = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &base_ctx)
        .await
        .unwrap();
    assert_eq!(s0["canRead"], json!(true));
    assert_eq!(s0["canPropose"], json!(false));
    assert_eq!(s0["walletConfigured"], json!(false));
    assert_eq!(s0["pinningConfigured"], json!(false));
    assert_eq!(s0["localDraftsCount"], json!(0));
    let blocker_codes = |v: &Value| -> Vec<String> {
        v["actionGraph"]["blockedReasons"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b["code"].as_str().map(str::to_string))
            .collect()
    };
    let codes0 = blocker_codes(&s0);
    assert!(codes0.contains(&"wallet_not_created".to_string()));
    assert!(codes0.contains(&"pinning_not_configured".to_string()));

    // Propose & default-address pending_withdrawals fail clearly with wallet_not_created.
    let prop_no_wallet = dispatch_poidh_mcp_tool(
        "cloak_poidh_propose_tx",
        &json!({"action": {"kind": "withdraw", "network": "base"}, "rationale": "Test"}),
        &base_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!(
        (prop_no_wallet.0, prop_no_wallet.1),
        (400, "wallet_not_created")
    );

    let wd_no_wallet = dispatch_poidh_mcp_tool(
        "cloak_poidh_pending_withdrawals",
        &json!({"network": "base"}),
        &base_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!(
        (wd_no_wallet.0, wd_no_wallet.1),
        (400, "wallet_not_created")
    );

    // 2. Wallet created, but PolicyEpoch still 0: propose MUST reject 409 policy_epoch_uninitialized
    //    WITHOUT writing a poisoned Prepared record into ops.json!
    create_poidh_wallet(data_dir).unwrap();
    let s1 = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &base_ctx)
        .await
        .unwrap();
    assert_eq!(s1["walletConfigured"], json!(true));
    assert_eq!(s1["canPropose"], json!(false));
    assert!(blocker_codes(&s1).contains(&"policy_epoch_uninitialized".to_string()));

    let prop_zero_epoch = dispatch_poidh_mcp_tool(
        "cloak_poidh_propose_tx",
        &json!({"action": {"kind": "withdraw", "network": "base"}, "rationale": "Test"}),
        &base_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!(
        (prop_zero_epoch.0, prop_zero_epoch.1),
        (409, "policy_epoch_uninitialized")
    );
    assert!(list_poidh_ops(data_dir).unwrap().is_empty());

    // 3. LocalKubo configured under AnonCloud reports pinningAllowedInCurrentPosture=false & blocker.
    save_poidh_pinning_config(
        data_dir,
        PoidhPinningProvider::LocalKubo,
        None,
        Some("http://127.0.0.1:5001"),
    )
    .unwrap();
    let anon_ctx = PoidhMcpContext {
        security_profile: SecurityProfile::AnonCloud,
        policy_epoch: 2,
        ..base_ctx
    };
    let s_anon = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &anon_ctx)
        .await
        .unwrap();
    assert_eq!(s_anon["pinningConfigured"], json!(true));
    assert_eq!(s_anon["pinningAllowedInCurrentPosture"], json!(false));
    assert!(blocker_codes(&s_anon).contains(&"pinning_blocked_by_posture".to_string()));

    // 4. Live PolicyEpoch + PrivateCloud + local draft -> canPropose=true, zero blockers, draft counted.
    PolicyEpochStore::open(data_dir)
        .observe(PolicyDimensions::default(), Utc::now())
        .unwrap();
    save_poidh_draft(
        data_dir,
        None,
        PoidhNetwork::Base,
        true,
        "Offline draft",
        "Saved locally",
        "1000000000000000",
    )
    .unwrap();
    let ready_ctx = PoidhMcpContext {
        policy_epoch: 1,
        ..base_ctx
    };
    let s_ready = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &ready_ctx)
        .await
        .unwrap();
    assert_eq!(s_ready["canPropose"], json!(true));
    assert_eq!(s_ready["pinningAllowedInCurrentPosture"], json!(true));
    assert_eq!(s_ready["localDraftsCount"], json!(1));
    assert!(blocker_codes(&s_ready).is_empty());
    let avail: Vec<&str> = s_ready["actionGraph"]["availableActions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(avail.contains(&"cloak_poidh_propose_tx"));

    // 5. Remote caller cannot propose and receives remote_caller_read_only blocker.
    let remote_ctx = PoidhMcpContext {
        is_remote: true,
        ..ready_ctx
    };
    let s_remote = dispatch_poidh_mcp_tool("cloak_poidh_status", &json!({}), &remote_ctx)
        .await
        .unwrap();
    assert_eq!(s_remote["canPropose"], json!(false));
    assert!(blocker_codes(&s_remote).contains(&"remote_caller_read_only".to_string()));
}
