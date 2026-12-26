use axum::{Router, http::{HeaderMap, StatusCode}, routing::get};
use cloak_core::{
    DomainMcpCallContext, SecurityProfile, all_domain_mcp_tool_definitions,
    collect_pending_proposals, dispatch_domain_mcp_tool_sync, domain_mcp_registry,
    yukon::{
        LABINIUS_ARM_ID, LABINIUS_X86_ID, PREFLIGHT_MAX_BYTES, YukonCheckoutEntry,
        YukonCheckoutInspectReply, YukonCheckoutInspectRequest, YukonPreflightFile,
        YukonPreflightFinding, YukonPreflightRequest, YukonReceipt, YukonReply, YukonRequest,
        cancel_request, decode_catalog_bytes, decode_history_bytes, inspect_checkout,
        parse_retry_after_seconds, preflight_scan, rank_leaderboard, run_with_base,
        valid_external_url,
    },
    yukon_ops::{
        YukonOpPhase, YukonProposeSubmissionInput, YukonStageCandidateInput,
        approve_proposal, begin_single_dispatch, parse_yukon_cli_version,
        parse_yukon_dry_run_manifest, parse_yukon_submit_receipt_id, parse_yukon_trace_policy,
        policy_snapshot_from_posture, propose_submission, reconcile_submission,
        record_dispatch_outcome, resolve_needs_attention, stage_candidate, withdraw_proposal,
    },
};
use chrono::{Duration, Utc};
use serde_json::json;
use tokio::net::TcpListener;
use uuid::Uuid;

async fn spawn_server(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[test]
fn catalog_filters_hidden_and_missing_hidden_fail_closed_and_sorts_labinius_first() {
    let arm = Uuid::parse_str(LABINIUS_ARM_ID).unwrap();
    let x86 = Uuid::parse_str(LABINIUS_X86_ID).unwrap();
    let other = Uuid::new_v4();
    let hidden_null = Uuid::new_v4();
    let deleted = Uuid::new_v4();
    // Use raw JSON bytes (not json! macro) so trailing zeros survive into decode_catalog_bytes.
    let body = format!(
        r#"{{"benchmarks":[
            {{"id":"{other}","name":"alpha-bench","status":"open","hidden":false,"currentBestScore":12.3400}},
            {{"id":"{hidden_null}","name":"missing-hidden","status":"open"}},
            {{"id":"{deleted}","name":"deleted-bench","status":"open","hidden":false,"deletedAt":"2026-12-01T00:00:00Z"}},
            {{"id":"{x86}","name":"Holindauer/labinius-fast","status":"open","hidden":false,"currentBestScore":224.805543199182}},
            {{"id":"{arm}","name":"Holindauer/labinius-fast/arm","status":"open","hidden":false,"currentBestScoreExact":"224.390731658787"}}
        ]}}"#
    );
    let tracks = decode_catalog_bytes(body.as_bytes()).unwrap();
    assert_eq!(tracks.len(), 3);
    assert_eq!(tracks[0].id, arm);
    assert_eq!(tracks[1].id, x86);
    assert_eq!(tracks[2].id, other);
    assert_eq!(tracks[1].current_best_score.as_deref(), Some("224.805543199182"));
    assert_eq!(tracks[2].current_best_score.as_deref(), Some("12.3400"));
}

#[test]
fn history_rejects_wrong_track_duplicates_and_non_numeric_scores() {
    let track = Uuid::new_v4();
    let other = Uuid::new_v4();
    let s1 = Uuid::new_v4();
    let wrong_track = json!({ "submissions": [{ "id": s1, "benchmarkId": other, "status": "accepted" }] });
    assert_eq!(decode_history_bytes(wrong_track.to_string().as_bytes(), track).unwrap_err().code(), "yukon_invalid_data");

    let dup = json!({ "submissions": [
        { "id": s1, "benchmarkId": track, "status": "accepted" },
        { "id": s1, "benchmarkId": track, "status": "accepted" }
    ]});
    assert_eq!(decode_history_bytes(dup.to_string().as_bytes(), track).unwrap_err().code(), "yukon_invalid_data");

    let quoted_num = json!({ "submissions": [{ "id": s1, "benchmarkId": track, "officialScore": "12.5" }] });
    assert_eq!(decode_history_bytes(quoted_num.to_string().as_bytes(), track).unwrap_err().code(), "yukon_invalid_data");
}

#[test]
fn rank_leaders_handles_301_digit_scores_exact_mismatch_and_direction() {
    let track_id = Uuid::new_v4();
    let eval_id = Uuid::new_v4();
    let solver_a = Uuid::new_v4();
    let solver_b = Uuid::new_v4();
    let big_fast = format!("1.{}1", "0".repeat(298));
    let big_slow = format!("1.{}2", "0".repeat(298));
    assert_eq!(big_fast.len(), 301);

    let eval_key = format!("{eval_id}:scalar:-");
    let mk = |solver: Uuid, exact: Option<&str>, num: Option<&str>, status: &str| YukonReceipt {
        id: Uuid::new_v4(), benchmark_id: track_id, solver_account_id: Some(solver),
        evaluation_id: Some(eval_id), status: Some(status.into()),
        official_score_exact: exact.map(Into::into), official_score: num.map(Into::into),
        ..YukonReceipt::default()
    };

    let rows = vec![
        mk(solver_b, Some(&big_slow), None, "accepted"),
        mk(solver_a, Some(&big_fast), None, "accepted"),
        mk(solver_b, Some("0.5"), None, "rejected"),
    ];
    let board = rank_leaderboard(track_id, &eval_key, &rows);
    assert_eq!(board.unranked_reason, None);
    assert_eq!(board.leader_ids, vec![rows[1].id, rows[0].id]);

    let conflict = vec![mk(solver_a, Some("10.00"), Some("10.01"), "accepted")];
    assert!(rank_leaderboard(track_id, &eval_key, &conflict).unranked_reason.is_some());

    // Signed decimals: -5.5 < -2.0 < -0.0 == 0.00
    let signed_rows = vec![
        mk(solver_a, Some("-5.5"), Some("-5.50"), "accepted"),
        mk(solver_b, Some("-0.0"), Some("0.00"), "accepted"),
    ];
    let signed_board = rank_leaderboard(track_id, &format!("{eval_id}:scalar:+"), &signed_rows);
    assert_eq!(signed_board.unranked_reason, None);
    assert_eq!(signed_board.leader_ids, vec![signed_rows[1].id, signed_rows[0].id]);
}

#[test]
fn retry_after_clamps_extreme_values() {
    assert_eq!(parse_retry_after_seconds("0"), Some(1));
    assert_eq!(parse_retry_after_seconds("45"), Some(45));
    assert_eq!(parse_retry_after_seconds("999999999"), Some(3600));
    assert_eq!(parse_retry_after_seconds("not-a-date"), None);
}

#[tokio::test]
async fn policy_rate_limit_503_and_early_cancel_tombstone_work() {
    let blocked = run_with_base(
        "http://127.0.0.1:1",
        "http://127.0.0.1:1/SKILL.md",
        SecurityProfile::LocalOnly,
        false,
        false,
        None,
        YukonRequest::Catalog { request_id: None },
    )
    .await;
    assert_eq!(blocked.unwrap_err().code(), "yukon_policy_blocked");

    let needs_tor = run_with_base(
        "http://127.0.0.1:1",
        "http://127.0.0.1:1/SKILL.md",
        SecurityProfile::PrivateCloud,
        false,
        true,
        None,
        YukonRequest::Catalog { request_id: None },
    )
    .await;
    assert_eq!(needs_tor.unwrap_err().code(), "yukon_needs_tor");

    // Pre-arrival cancel tombstone must immediately cancel a subsequent request with the same ID.
    cancel_request("yukon-pre-cancel-1");
    let cancelled = run_with_base(
        "http://127.0.0.1:1",
        "http://127.0.0.1:1/SKILL.md",
        SecurityProfile::PrivateCloud,
        false,
        false,
        None,
        YukonRequest::Catalog { request_id: Some("yukon-pre-cancel-1".into()) },
    )
    .await;
    assert_eq!(cancelled, Ok(YukonReply::Cancelled));

    // HTTP 503 without Retry-After must NOT impose a 60s lockout; HTTP 429 with huge Retry-After clamps to 3600s.
    let app = Router::new()
        .route("/api/benchmarks", get(|| async { StatusCode::SERVICE_UNAVAILABLE }))
        .route("/SKILL.md", get(|| async { (StatusCode::OK, "tampered guidance") }))
        .route(
            "/api/benchmarks/{id}/submissions",
            get(|| async {
                let mut h = HeaderMap::new();
                h.insert("retry-after", "99999999".parse().unwrap());
                (StatusCode::TOO_MANY_REQUESTS, h, "")
            }),
        );
    let base = spawn_server(app).await;
    let guidance_url = format!("{base}/SKILL.md");
    let r503 = run_with_base(
        &base,
        &guidance_url,
        SecurityProfile::PrivateCloud,
        false,
        false,
        None,
        YukonRequest::Catalog { request_id: Some("req-503".into()) },
    )
    .await;
    assert_eq!(r503.unwrap_err().code(), "yukon_http_status");

    let r429 = run_with_base(
        &base,
        &guidance_url,
        SecurityProfile::PrivateCloud,
        false,
        false,
        None,
        YukonRequest::History {
            track_id: Uuid::new_v4(),
            eval_key: String::new(),
            request_id: Some("req-429".into()),
        },
    )
    .await;
    assert!(matches!(r429, Ok(YukonReply::RateLimited { retry_after_secs: 3600, .. })));

    let tampered = run_with_base(
        &base,
        &guidance_url,
        SecurityProfile::PrivateCloud,
        false,
        false,
        None,
        YukonRequest::Guidance { request_id: Some("req-guidance".into()) },
    )
    .await;
    assert_eq!(tampered.unwrap_err().code(), "yukon_checksum_mismatch");
}

#[test]
fn frontier_progression_steps_records_both_directions_and_downsamples_losslessly() {
    let track_id = Uuid::new_v4();
    let eval_id = Uuid::new_v4();
    let solver = Uuid::new_v4();
    let mk = |sec: u32, score: &str, status: &str, promo: Option<&str>| YukonReceipt {
        id: Uuid::new_v4(),
        benchmark_id: track_id,
        solver_account_id: Some(solver),
        evaluation_id: Some(eval_id),
        status: Some(status.into()),
        created_at: Some(format!("2026-12-13T00:{:02}:{:02}Z", sec / 60, sec % 60)),
        promotion_status: promo.map(Into::into),
        official_score_exact: Some(score.into()),
        solver: "alice".into(),
        ..YukonReceipt::default()
    };

    // Lower wins: 300 (record) -> 250 (record) -> 255 (not record) -> 210 (record + promoted); rejected 100 ignored.
    let rows = vec![
        mk(3, "255.0", "accepted", None),
        mk(1, "300.0", "accepted", None),
        mk(4, "210.0", "accepted", Some("promoted")),
        mk(2, "250.0", "accepted", None),
        mk(5, "100.0", "rejected", None),
    ];
    let board = rank_leaderboard(track_id, &format!("{eval_id}:scalar:-"), &rows);
    assert_eq!(board.frontier.len(), 4);
    assert_eq!(
        board.frontier.iter().map(|p| (p.score_text.as_str(), p.is_record, p.promoted)).collect::<Vec<_>>(),
        vec![
            ("300.0", true, false),
            ("250.0", true, false),
            ("255.0", false, false),
            ("210.0", true, true),
        ]
    );

    // Higher wins: 10 (record) -> 15 (record) -> 12 (not record) -> 20 (record).
    let up_rows = vec![
        mk(1, "10.0", "accepted", None),
        mk(2, "15.0", "accepted", None),
        mk(3, "12.0", "accepted", None),
        mk(4, "20.0", "accepted", None),
    ];
    let up_board = rank_leaderboard(track_id, &format!("{eval_id}:scalar:+"), &up_rows);
    assert_eq!(up_board.frontier.iter().map(|p| p.is_record).collect::<Vec<_>>(), vec![true, true, false, true]);

    // 250 submissions downsample to <= 200 while preserving every record and promoted point.
    let many: Vec<_> = (0..250u32)
        .map(|i| {
            let is_best = i == 0 || i == 75 || i == 200;
            let score = if i == 0 { "500.0" } else if i == 75 { "300.0" } else if i == 200 { "180.0" } else { "600.0" };
            let promo = if i == 123 || is_best { Some("promoted") } else { None };
            mk(i, score, "accepted", promo)
        })
        .collect();
    let sampled = rank_leaderboard(track_id, &format!("{eval_id}:scalar:-"), &many);
    assert!(sampled.frontier.len() <= 200);
    assert_eq!(sampled.frontier.iter().filter(|p| p.is_record).count(), 3);
    assert!(sampled.frontier.iter().filter(|p| p.promoted).count() >= 4);
}

#[test]
fn pareto_frontier_ranks_nondominated_points_and_rejects_unknown_direction() {
    let track_id = Uuid::new_v4();
    let eval_id = Uuid::new_v4();
    let mk = |name: &str, x: f64, y: f64, promo: Option<&str>| YukonReceipt {
        id: Uuid::new_v4(),
        benchmark_id: track_id,
        evaluation_id: Some(eval_id),
        status: Some("accepted".into()),
        solver: name.into(),
        promotion_status: promo.map(Into::into),
        objective_values: vec![x, y],
        ..YukonReceipt::default()
    };
    let rows = vec![
        mk("fast-heavy", 1.0, 10.0, Some("promoted")),
        mk("balanced", 3.0, 4.0, None),
        mk("dominated", 5.0, 6.0, None),
        mk("slow-tiny", 8.0, 1.0, None),
    ];

    // Minimize both (--): fast-heavy, balanced, slow-tiny are non-dominated; dominated is not.
    let min_min = rank_leaderboard(track_id, &format!("{eval_id}:pareto:--"), &rows);
    assert!(min_min.unranked_reason.is_some());
    let front_names: Vec<_> = min_min.pareto_points.iter().filter(|p| p.on_frontier).map(|p| p.solver.as_str()).collect();
    assert_eq!(front_names, vec!["fast-heavy", "balanced", "slow-tiny"]);
    assert!(!min_min.pareto_points.iter().find(|p| p.solver == "dominated").unwrap().on_frontier);

    // Minimize X, maximize Y (-+): only fast-heavy (1.0, 10.0) dominates every other point!
    let min_max = rank_leaderboard(track_id, &format!("{eval_id}:pareto:-+"), &rows);
    let front_mp: Vec<_> = min_max.pareto_points.iter().filter(|p| p.on_frontier).map(|p| p.solver.as_str()).collect();
    assert_eq!(front_mp, vec!["fast-heavy"]);

    // Unknown direction fails closed to empty Pareto array.
    let unknown_dir = rank_leaderboard(track_id, &format!("{eval_id}:pareto:-?"), &rows);
    assert!(unknown_dir.pareto_points.is_empty());
}

#[test]
fn preflight_scan_detects_single_and_multiline_secrets_scrubs_notes_and_enforces_cap() {
    let fake_gh = format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let fake_pem = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtest\n-----END PRIVATE KEY-----";
    let reply = preflight_scan(YukonPreflightRequest {
        files: vec![
            YukonPreflightFile {
                path: "solution-arm/lib.rs".into(),
                content: format!("// ok line 1\nconst TOKEN: &str = \"{fake_gh}\";\n"),
            },
            YukonPreflightFile {
                path: "solution-arm/key.pem".into(),
                content: format!("# header\n{fake_pem}\n"),
            },
        ],
        notes: Some(format!(
            "Tested on /Users/alice/dev with {fake_gh}, contact alice@example.com about ProjectOrion"
        )),
        private_terms: vec!["ProjectOrion".into()],
    })
    .unwrap();

    assert!(reply.findings.iter().any(|f| f.path == "solution-arm/lib.rs" && f.line == 2));
    assert!(reply.findings.iter().any(|f| f.path == "solution-arm/key.pem" && f.line == 2));
    // Findings must NEVER retain raw secret bytes.
    let serialized = serde_json::to_string(&reply.findings).unwrap();
    assert!(!serialized.contains(&fake_gh));
    assert!(!serialized.contains("MIIEvQIBADAN"));

    let clean = reply.scrubbed_notes.expect("scrubbed notes present");
    assert!(!clean.contains(&fake_gh));
    assert!(!clean.contains("alice@example.com"));
    assert!(!clean.contains("/Users/alice/dev"));
    assert!(!clean.contains("ProjectOrion"));
    assert!(reply.scrubbed_count >= 4);

    // Oversized > 16 MiB fails closed with yukon_oversized.
    let oversized = preflight_scan(YukonPreflightRequest {
        files: vec![YukonPreflightFile {
            path: "solution-arm/huge.txt".into(),
            content: "a".repeat(PREFLIGHT_MAX_BYTES + 1),
        }],
        notes: None,
        private_terms: vec![],
    });
    assert_eq!(oversized.unwrap_err().code(), "yukon_oversized");
}

#[tokio::test]
async fn tor_socks_proxy_validation_rejects_non_loopback_and_traversal() {
    for bad_proxy in ["socks5h://evil.example:9050", "unix:/tmp/../escape.sock", "http://127.0.0.1:9050"] {
        let res = run_with_base(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1/SKILL.md",
            SecurityProfile::PrivateCloud,
            false,
            true,
            Some(bad_proxy),
            YukonRequest::Catalog { request_id: None },
        )
        .await;
        assert_eq!(res.unwrap_err().code(), "yukon_needs_tor", "expected rejection for {bad_proxy}");
    }
}

#[test]
fn valid_external_url_enforces_strict_https_allowlist() {
    assert!(valid_external_url("https://www.yukon.org/labinius"));
    assert!(valid_external_url("https://yukon.org/leaderboard"));
    assert!(valid_external_url("https://regents.sh/keyfleet/skills/yukon/SKILL.md"));
    assert!(valid_external_url("https://github.com/Layr-Labs/labinius-fast-challenge"));

    for bad in [
        "",
        "http://www.yukon.org/labinius",
        "https://evil.example/labinius",
        "https://user:pass@www.yukon.org/labinius",
        "https://www.yukon.org:8443/labinius",
        "https://www.yukon.org/labinius?x=1",
        "https://www.yukon.org/labinius#frag",
        "https://github.com/only-owner",
        "https://regents.sh/other/path",
        "https://www.yukon.org/labinius\n",
    ] {
        assert!(!valid_external_url(bad), "expected rejection for {bad:?}");
    }
}

#[test]
fn inspect_checkout_supports_unpinned_editable_paths_blocks_traversal_env_symlinks_and_detects_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let fake_gh = format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    std::fs::write(root.join("src/kernel.rs"), format!("// line 1\nconst K: &str = \"{fake_gh}\";\n")).unwrap();
    std::fs::write(root.join("benchmark.json"), "{}").unwrap();

    // Unpinned editablePaths pre-flight succeeds, deduplicates repeated entries, marks manifest_verified=false, and flags secrets without echoing raw values.
    let reply = inspect_checkout(YukonCheckoutInspectRequest {
        root_dir: root.to_path_buf(),
        arm: None,
        editable_paths: vec!["src".into(), "src/kernel.rs".into()],
    })
    .unwrap();
    assert!(!reply.manifest_verified);
    assert_eq!(reply.files.len(), 1);
    assert_eq!(reply.files[0].id, "src/kernel.rs");
    assert_eq!(reply.preflight_findings.len(), 1);
    assert_eq!(reply.preflight_findings[0].line, 2);
    assert!(!serde_json::to_string(&reply).unwrap().contains(&fake_gh));

    // Pinned labinius mode rejects unpinned benchmark.json.
    let bad_manifest = inspect_checkout(YukonCheckoutInspectRequest {
        root_dir: root.to_path_buf(),
        arm: Some(true),
        editable_paths: vec![],
    });
    assert_eq!(bad_manifest.unwrap_err().code(), "yukon_manifest_mismatch");

    // Traversal and .env / .git scopes fail closed.
    for bad_scope in ["../outside", "/etc/passwd", ".env", ".env.local", ".git/config"] {
        let err = inspect_checkout(YukonCheckoutInspectRequest {
            root_dir: root.to_path_buf(),
            arm: None,
            editable_paths: vec![bad_scope.into()],
        })
        .unwrap_err();
        assert_eq!(err.code(), "yukon_invalid_scope", "expected rejection for {bad_scope}");
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("benchmark.json"), root.join("src/link.rs")).unwrap();
        let sym_err = inspect_checkout(YukonCheckoutInspectRequest {
            root_dir: root.to_path_buf(),
            arm: None,
            editable_paths: vec!["src".into()],
        })
        .unwrap_err();
        assert_eq!(sym_err.code(), "yukon_inspect_failed");
    }
}

#[test]
fn yukon_app_platform_mcp_tools_enforce_remote_denial_secret_guard_and_ledger_roundtrip() {
    assert!(domain_mcp_registry().iter().any(|d| d.domain_id == "yukon" && !d.remote_safe));
    assert!(cloak_core::domain_needs_private_corpus("cloak_yukon_propose_submission"));
    assert!(cloak_core::domain_needs_private_corpus("cloak_yukon_ledger"));
    let defs = all_domain_mcp_tool_definitions();
    for tool in [
        "cloak_yukon_describe",
        "cloak_yukon_preflight_scan",
        "cloak_yukon_inspect_checkout",
        "cloak_yukon_ledger",
        "cloak_yukon_stage_candidate",
        "cloak_yukon_propose_submission",
    ] {
        assert!(defs.iter().any(|d| d["name"] == tool), "missing MCP tool {tool}");
    }

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data).unwrap();

    // Remote MCP call MUST be denied fail-closed.
    let remote_ctx = DomainMcpCallContext {
        caller_label: Some("remote-agent".into()),
        is_remote: true,
        security_profile: Some(SecurityProfile::PrivateCloud),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: vec![],
        private_corpus: vec![],
    };
    let remote_err = dispatch_domain_mcp_tool_sync(&data, &home, "cloak_yukon_describe", &json!({}), &remote_ctx).unwrap_err();
    assert_eq!(remote_err.1, "remote_mcp_tool_forbidden");

    let local_ctx = DomainMcpCallContext {
        caller_label: Some("Claude Code".into()),
        is_remote: false,
        security_profile: Some(SecurityProfile::LocalOnly),
        offline_session_enforced: false,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: vec![],
        private_corpus: vec![],
    };
    let desc = dispatch_domain_mcp_tool_sync(&data, &home, "cloak_yukon_describe", &json!({}), &local_ctx).unwrap();
    assert_eq!(desc["domain"], "yukon");
    assert_eq!(desc["egress"]["allowed"], false);
    assert_eq!(desc["disclosures"]["traceCapture"], "Unknown");
    assert_eq!(desc["disclosures"]["actualSolverModel"], "Unknown");

    // Secret in hypothesis is rejected by disclosure guard.
    let fake_gh = format!("ghp_{}", "Z9y8X7w6V5u4T3s2R1q0P9o8N7m6L5k4J3i2");
    let secret_err = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_ledger",
        &json!({ "action": "add_hypothesis", "trackId": LABINIUS_ARM_ID, "hypothesis": format!("Use token {fake_gh}") }),
        &local_ctx,
    )
    .unwrap_err();
    assert_eq!(secret_err.1, "disclosure_guard_blocked");

    // Ledger add -> record 3 trials -> set_status -> list round-trip.
    let added = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_ledger",
        &json!({ "action": "add_hypothesis", "trackId": LABINIUS_ARM_ID, "lens": "systems", "hypothesis": "Eliminate KV copy in hot loop", "targetFile": "solution-arm/lib.rs" }),
        &local_ctx,
    )
    .unwrap();
    let entry_id = added["entry"]["id"].as_str().unwrap().to_owned();
    for ms in [230.0, 210.0, 220.0] {
        let rec = dispatch_domain_mcp_tool_sync(
            &data,
            &home,
            "cloak_yukon_ledger",
            &json!({ "action": "record_trial", "entryId": entry_id, "trialMs": ms }),
            &local_ctx,
        )
        .unwrap();
        if ms == 220.0 {
            assert_eq!(rec["medianMs"], 220.0);
        }
    }
    let updated = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_ledger",
        &json!({ "action": "set_status", "entryId": entry_id, "status": "win", "notes": "Verified local 5-trial delta" }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(updated["entry"]["status"], "win");

    let listed = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_ledger",
        &json!({ "action": "list", "trackId": LABINIUS_ARM_ID, "status": "win" }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["entries"][0]["medianMs"], 220.0);
    assert_eq!(listed["entries"][0]["recordedBy"], "Claude Code");

    // MCP checkout inspection MUST confine rootDir inside a user workspace below home_dir,
    // blocking Cloak data_dir, ~/.ssh, Keychains, home root itself, and system paths.
    let ssh_dir = home.join(".ssh");
    let keychain_dir = home.join("Library/Keychains");
    let nested_data = home.join("Library/Application Support/RegentsCloak");
    let in_home_data = home.join("cloak-data");
    let workspace = home.join("projects/mlx-fast");
    std::fs::create_dir_all(&ssh_dir).unwrap();
    std::fs::create_dir_all(&keychain_dir).unwrap();
    std::fs::create_dir_all(&nested_data).unwrap();
    std::fs::create_dir_all(&in_home_data).unwrap();
    std::fs::create_dir_all(workspace.join("Sources")).unwrap();
    std::fs::write(ssh_dir.join("id_ed25519"), "fake").unwrap();
    std::fs::write(data.join("vault.json"), "{}").unwrap();
    std::fs::write(in_home_data.join("vault.json"), "{}").unwrap();
    std::fs::write(workspace.join("Sources/kernel.swift"), "// ok\n").unwrap();

    for (label, cur_data, bad_root, eps) in [
        ("data_dir_outside_home", data.as_path(), data.as_path(), vec!["vault.json"]),
        ("data_dir_inside_home", in_home_data.as_path(), in_home_data.as_path(), vec!["vault.json"]),
        ("ssh_dir", data.as_path(), ssh_dir.as_path(), vec!["id_ed25519"]),
        ("keychain_dir", data.as_path(), keychain_dir.as_path(), vec!["login.keychain-db"]),
        ("app_support", data.as_path(), nested_data.as_path(), vec!["vault.json"]),
        ("home_root", data.as_path(), home.as_path(), vec!["projects"]),
        ("outside_home", data.as_path(), tmp.path(), vec!["data"]),
    ] {
        let err = dispatch_domain_mcp_tool_sync(
            cur_data,
            &home,
            "cloak_yukon_inspect_checkout",
            &json!({ "rootDir": bad_root, "editablePaths": eps }),
            &local_ctx,
        )
        .unwrap_err();
        assert_eq!(err.1, "yukon_path_forbidden", "expected confinement block for {label}");
    }

    // Legitimate workspace subdirectory inside home_dir succeeds.
    let ok = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_inspect_checkout",
        &json!({ "rootDir": workspace, "editablePaths": ["Sources"] }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(ok["manifestVerified"], false);
    assert_eq!(ok["files"][0]["id"], "Sources/kernel.swift");

    // Agent can stage + propose via MCP (confined to workspace, zero publish power), surfacing in Personal Agent Home Proposals.
    let staged = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_stage_candidate",
        &json!({
            "rootDir": workspace,
            "trackId": LABINIUS_ARM_ID,
            "trackName": "Holindauer/labinius-fast/arm",
            "editablePaths": ["Sources"]
        }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(staged["phase"], "staged");
    assert_eq!(staged["canPublishDirectly"], false);
    let op_id = staged["opId"].as_str().unwrap().to_owned();

    let proposed = dispatch_domain_mcp_tool_sync(
        &data,
        &home,
        "cloak_yukon_propose_submission",
        &json!({
            "opId": op_id,
            "model": "claude-sonnet-4",
            "harness": "claude",
            "publicNote": "Vectorized inner loop with zero heap allocations"
        }),
        &local_ctx,
    )
    .unwrap();
    assert_eq!(proposed["phase"], "pendingOwnerApproval");
    assert_eq!(proposed["canPublishDirectly"], false);

    let inbox = collect_pending_proposals(&data, SecurityProfile::PrivateCloud, false, 1);
    assert!(inbox.items.iter().any(|item| item.domain_id == "yukon" && item.id == op_id));
}

#[test]
fn yukon_ops_approval_binding_single_dispatch_reconcile_and_cli_parsers() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let track_id = Uuid::parse_str(LABINIUS_ARM_ID).unwrap();
    let file_entry = YukonCheckoutEntry {
        id: "solution-arm/lib.rs".into(),
        digest: "a".repeat(64),
        bytes: 512,
        binary: false,
        executable: Some(false),
    };
    let clean_inspection = YukonCheckoutInspectReply {
        inspected_at: "2026-12-14T12:00:00Z".into(),
        scope_label: "solution-arm".into(),
        manifest_sha256: None,
        manifest_verified: false,
        total_bytes: 512,
        files: vec![file_entry.clone()],
        preflight_findings: vec![],
    };

    // 1. Secret findings and byte-budget overflow MUST fail closed at staging.
    let mut leaky = clean_inspection.clone();
    leaky.preflight_findings.push(YukonPreflightFinding {
        path: "solution-arm/lib.rs".into(),
        line: 4,
        kind: "github_token".into(),
    });
    let secret_err = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "Holindauer/labinius-fast/arm".into(),
            track_title: Some("labinius.fast · ARM".into()),
            evaluation_id: None,
            closes_at: None,
            base_rev: Some("deadbeef".into()),
            max_submission_bytes: Some(1024),
            inspection: leaky,
        },
        None,
    )
    .unwrap_err();
    assert_eq!(secret_err.code(), "secret_detected");

    let oversized_err = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "Holindauer/labinius-fast/arm".into(),
            track_title: None,
            evaluation_id: None,
            closes_at: None,
            base_rev: None,
            max_submission_bytes: Some(100),
            inspection: clean_inspection.clone(),
        },
        None,
    )
    .unwrap_err();
    assert_eq!(oversized_err.code(), "yukon_oversized");

    // 2. Clean stage -> propose (rejecting Unknown model) -> approve (rejecting LocalOnly).
    let staged = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "Holindauer/labinius-fast/arm".into(),
            track_title: Some("labinius.fast · ARM".into()),
            evaluation_id: None,
            closes_at: None,
            base_rev: Some("rev-abc123".into()),
            max_submission_bytes: Some(4096),
            inspection: clean_inspection,
        },
        Some("Claude Code".into()),
    )
    .unwrap();
    assert_eq!(staged.phase, YukonOpPhase::Staged);
    assert!(staged.candidate_sha256.starts_with("sha256:"));

    let bad_model = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: staged.op_id,
            model: "Unknown".into(),
            harness: "claude".into(),
            public_note: "test".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &[],
        &[],
        None,
    )
    .unwrap_err();
    assert_eq!(bad_model.code(), "invalid_params");

    let proposed = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: staged.op_id,
            model: "claude-sonnet-4".into(),
            harness: "claude".into(),
            public_note: "Reduced cache misses in hot loop".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &[],
        &[],
        Some("Claude Code".into()),
    )
    .unwrap();
    assert_eq!(proposed.phase, YukonOpPhase::PendingOwnerApproval);
    assert_ne!(proposed.candidate_sha256, staged.candidate_sha256);

    let now = Utc::now();
    let local_policy = policy_snapshot_from_posture(SecurityProfile::LocalOnly, false, 1, now).unwrap();
    let blocked_approve = approve_proposal(data, proposed.op_id, &local_policy, Uuid::new_v4(), "mac-1", 300, now).unwrap_err();
    assert_eq!(blocked_approve.code(), "yukon_policy_blocked");

    let cloud_policy = policy_snapshot_from_posture(SecurityProfile::PrivateCloud, false, 1, now).unwrap();
    let approved = approve_proposal(data, proposed.op_id, &cloud_policy, Uuid::new_v4(), "mac-1", 300, now).unwrap();
    assert_eq!(approved.phase, YukonOpPhase::Approved);
    assert!(!approved.native_cli_submit_enabled);
    assert!(approved.approval_digest.as_deref().unwrap().starts_with("sha256:"));

    // 3. Dispatch gates: trace-on, tampered digest, epoch drift, and expired TTL ALL fail closed.
    let trace_on = parse_yukon_trace_policy("yukon 0.4.2", r#"{"traceCapture": true}"#).unwrap();
    assert!(!trace_on.verified_off);
    let trace_off = parse_yukon_trace_policy("yukon 0.4.2", r#"{"traceCapture": false, "telemetry": false}"#).unwrap();
    assert!(trace_off.verified_off);

    assert_eq!(
        begin_single_dispatch(data, approved.op_id, &cloud_policy, &approved.candidate_sha256, Some(&trace_on), now).unwrap_err().code(),
        "yukon_trace_unverified"
    );
    let tampered_hash = format!("sha256:{}", "b".repeat(64));
    assert_eq!(
        begin_single_dispatch(data, approved.op_id, &cloud_policy, &tampered_hash, Some(&trace_off), now).unwrap_err().code(),
        "artifact_digest_mismatch"
    );
    let drifted_policy = policy_snapshot_from_posture(SecurityProfile::PrivateCloud, false, 2, now).unwrap();
    assert_eq!(
        begin_single_dispatch(data, approved.op_id, &drifted_policy, &approved.candidate_sha256, Some(&trace_off), now).unwrap_err().code(),
        "policy_epoch_drift"
    );
    let expired_now = now + Duration::seconds(400);
    assert_eq!(
        begin_single_dispatch(data, approved.op_id, &cloud_policy, &approved.candidate_sha256, Some(&trace_off), expired_now).unwrap_err().code(),
        "approval_expired"
    );

    // 4. Valid single dispatch succeeds ONCE; duplicate dispatch and post-dispatch withdraw BOTH fail closed.
    let dispatched = begin_single_dispatch(data, approved.op_id, &cloud_policy, &approved.candidate_sha256, Some(&trace_off), now).unwrap();
    assert_eq!(dispatched.phase, YukonOpPhase::Dispatched);
    assert_eq!(dispatched.dispatch_count, 1);

    assert_eq!(
        begin_single_dispatch(data, approved.op_id, &cloud_policy, &approved.candidate_sha256, Some(&trace_off), now).unwrap_err().code(),
        "yukon_duplicate_dispatch"
    );
    assert_eq!(withdraw_proposal(data, approved.op_id).unwrap_err().code(), "yukon_already_dispatched");

    // 5. Ambiguous crash -> CheckingSubmission -> NeedsAttention -> Manual link -> Scored rejection preserves official score!
    let checking = record_dispatch_outcome(data, approved.op_id, None, Some("Network timeout after send".into())).unwrap();
    assert_eq!(checking.phase, YukonOpPhase::CheckingSubmission);
    assert_eq!(checking.dispatch_count, 1);

    let needs_attn = reconcile_submission(data, approved.op_id, &[], None).unwrap();
    assert_eq!(needs_attn.phase, YukonOpPhase::NeedsAttention);

    let remote_id = Uuid::new_v4();
    let linked = resolve_needs_attention(data, approved.op_id, Some(remote_id), "Confirmed receipt ID on Yukon").unwrap();
    assert_eq!(linked.phase, YukonOpPhase::CheckingSubmission);

    let scored_rejection = YukonReceipt {
        id: remote_id,
        benchmark_id: track_id,
        status: Some("rejected".into()),
        decision: "Rejected".into(),
        score: Some("243.15".into()),
        rejection_reason: Some("Slower than current frontier".into()),
        ..YukonReceipt::default()
    };
    let reconciled = reconcile_submission(data, approved.op_id, &[scored_rejection], None).unwrap();
    assert_eq!(reconciled.phase, YukonOpPhase::Rejected);
    assert_eq!(reconciled.official_score.as_deref(), Some("243.15"));

    // Terminal Rejected verdict MUST NEVER regress on partial/empty receipt refresh.
    let still_rejected = reconcile_submission(data, approved.op_id, &[], None).unwrap();
    assert_eq!(still_rejected.phase, YukonOpPhase::Rejected);
    assert_eq!(still_rejected.official_score.as_deref(), Some("243.15"));

    // 6. Change 0 sanitized CLI contract parsers verify version, dry-run archive equivalence, and receipt UUID.
    assert_eq!(parse_yukon_cli_version("yukon v0.4.2\n").unwrap(), "0.4.2");
    assert!(parse_yukon_trace_policy("yukon 0.4.2", "{}").is_err());
    let dry_ok = format!(r#"{{"files":[{{"path":"solution-arm/lib.rs","sha256":"{}"}}]}}"#, "a".repeat(64));
    assert!(parse_yukon_dry_run_manifest(&dry_ok, std::slice::from_ref(&file_entry)).is_ok());
    let dry_bad = format!(r#"{{"files":[{{"path":"solution-arm/lib.rs","sha256":"{}"}}]}}"#, "f".repeat(64));
    assert_eq!(parse_yukon_dry_run_manifest(&dry_bad, std::slice::from_ref(&file_entry)).unwrap_err().code(), "yukon_dry_run_mismatch");
    assert_eq!(parse_yukon_submit_receipt_id(&format!(r#"{{"submissionId":"{remote_id}"}}"#)).unwrap(), remote_id);
}

#[test]
fn yukon_ops_enforces_recomputed_size_cap_privacy_corpus_and_monotonic_accepted_reconcile() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let track_id = Uuid::parse_str(LABINIUS_ARM_ID).unwrap();

    // P1 #4: Forged inspection.total_bytes = 1 with files summing over max_submission_bytes MUST fail closed.
    let forged_inspection = YukonCheckoutInspectReply {
        inspected_at: "2026-12-14T12:00:00Z".into(),
        scope_label: "solution-arm".into(),
        manifest_sha256: None,
        manifest_verified: false,
        total_bytes: 1,
        files: vec![
            YukonCheckoutEntry {
                id: "solution-arm/a.rs".into(),
                digest: "a".repeat(64),
                bytes: 2_000,
                binary: false,
                executable: Some(false),
            },
            YukonCheckoutEntry {
                id: "solution-arm/b.rs".into(),
                digest: "b".repeat(64),
                bytes: 2_000,
                binary: false,
                executable: Some(false),
            },
        ],
        preflight_findings: vec![],
    };
    let forged_err = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "Holindauer/labinius-fast/arm".into(),
            track_title: None,
            evaluation_id: None,
            closes_at: None,
            base_rev: None,
            max_submission_bytes: Some(1_024),
            inspection: forged_inspection,
        },
        None,
    )
    .unwrap_err();
    assert_eq!(forged_err.code(), "yukon_oversized");

    // Seed private memory (USER.md) and config.json privateWords on disk.
    std::fs::create_dir_all(data.join("memory")).unwrap();
    std::fs::write(
        data.join("memory/USER.md"),
        "Our confidential internal benchmark uses proprietary spectral lattice folding weights for ProjectHelios.",
    )
    .unwrap();
    std::fs::write(
        data.join("config.json"),
        serde_json::to_vec(&json!({ "privateWords": "CedarRelay" })).unwrap(),
    )
    .unwrap();

    let staged = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "Holindauer/labinius-fast/arm".into(),
            track_title: Some("labinius.fast · ARM".into()),
            evaluation_id: None,
            closes_at: None,
            base_rev: Some("rev-mono".into()),
            max_submission_bytes: Some(4_096),
            inspection: YukonCheckoutInspectReply {
                inspected_at: "2026-12-14T12:00:00Z".into(),
                scope_label: "solution-arm".into(),
                manifest_sha256: None,
                manifest_verified: false,
                total_bytes: 256,
                files: vec![YukonCheckoutEntry {
                    id: "solution-arm/lib.rs".into(),
                    digest: "c".repeat(64),
                    bytes: 256,
                    binary: false,
                    executable: Some(false),
                }],
                preflight_findings: vec![],
            },
        },
        None,
    )
    .unwrap();

    // P1 #3: Both config.json privateWords and memory/USER.md corpus overlap MUST block FFI/Tauri propose.
    let term_err = cloak_core::yukon_ops::dispatch_yukon_ops_action(
        data,
        "propose",
        json!({
            "opId": staged.op_id,
            "model": "claude-sonnet-4",
            "harness": "claude",
            "publicNote": "Built for CedarRelay benchmark run"
        }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap_err();
    assert_eq!(term_err.code(), "disclosure_guard_blocked");

    let corpus_err = cloak_core::yukon_ops::dispatch_yukon_ops_action(
        data,
        "propose",
        json!({
            "opId": staged.op_id,
            "model": "claude-sonnet-4",
            "harness": "claude",
            "publicNote": "Our confidential internal benchmark uses proprietary spectral lattice folding weights"
        }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap_err();
    assert_eq!(corpus_err.code(), "disclosure_guard_blocked");

    // P1 #2: Accepted NEVER regresses to NeedsAttention/CheckingSubmission on empty receipts, and promotes monotonically.
    let proposed = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: staged.op_id,
            model: "claude-sonnet-4".into(),
            harness: "claude".into(),
            public_note: "Reduced branch mispredictions in prover loop".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &["CedarRelay".into()],
        &[],
        None,
    )
    .unwrap();
    let now = Utc::now();
    let cloud = policy_snapshot_from_posture(SecurityProfile::PrivateCloud, false, 1, now).unwrap();
    let approved = approve_proposal(data, proposed.op_id, &cloud, Uuid::new_v4(), "mac-1", 300, now).unwrap();
    let trace_off = parse_yukon_trace_policy("yukon 0.4.2", r#"{"traceCapture": false}"#).unwrap();
    let _ = begin_single_dispatch(data, approved.op_id, &cloud, &approved.candidate_sha256, Some(&trace_off), now).unwrap();
    let remote_id = Uuid::new_v4();
    let _ = record_dispatch_outcome(data, approved.op_id, Some(remote_id), None).unwrap();

    let accepted_row = YukonReceipt {
        id: remote_id,
        benchmark_id: track_id,
        status: Some("accepted".into()),
        decision: "Accepted".into(),
        score: Some("198.40".into()),
        promotion_status: Some("pending".into()),
        ..YukonReceipt::default()
    };
    let acc = reconcile_submission(data, approved.op_id, &[accepted_row], None).unwrap();
    assert_eq!(acc.phase, YukonOpPhase::Accepted);

    let after_empty = reconcile_submission(data, approved.op_id, &[], None).unwrap();
    assert_eq!(after_empty.phase, YukonOpPhase::Accepted);
    assert_eq!(after_empty.official_score.as_deref(), Some("198.40"));

    let promoted_row = YukonReceipt {
        id: remote_id,
        benchmark_id: track_id,
        status: Some("accepted".into()),
        decision: "Accepted".into(),
        score: Some("198.40".into()),
        promotion_status: Some("promoted".into()),
        ..YukonReceipt::default()
    };
    let prom = reconcile_submission(data, approved.op_id, &[promoted_row], None).unwrap();
    assert_eq!(prom.phase, YukonOpPhase::Promoted);
}

#[test]
fn yukon_ops_resolve_rejects_malformed_remote_submission_id() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let track_id = Uuid::new_v4();
    let staged = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "Holindauer/labinius-fast/arm".into(),
            track_title: Some("labinius.fast · ARM".into()),
            evaluation_id: None,
            closes_at: None,
            base_rev: Some("rev-resolve-1".into()),
            max_submission_bytes: Some(4096),
            inspection: YukonCheckoutInspectReply {
                inspected_at: "2026-12-14T12:00:00Z".into(),
                scope_label: "solution-arm".into(),
                manifest_sha256: None,
                manifest_verified: false,
                total_bytes: 64,
                files: vec![YukonCheckoutEntry {
                    id: "solution-arm/lib.rs".into(),
                    digest: "bb".repeat(32),
                    bytes: 64,
                    binary: false,
                    executable: Some(false),
                }],
                preflight_findings: vec![],
            },
        },
        None,
    )
    .unwrap();
    let proposed = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: staged.op_id,
            model: "claude-sonnet-4".into(),
            harness: "claude".into(),
            public_note: "Check manual recovery input validation".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &[],
        &[],
        None,
    )
    .unwrap();
    let now = Utc::now();
    let cloud = policy_snapshot_from_posture(SecurityProfile::PrivateCloud, false, 1, now).unwrap();
    let approved = approve_proposal(data, proposed.op_id, &cloud, Uuid::new_v4(), "mac-1", 300, now).unwrap();
    let trace_off = parse_yukon_trace_policy("yukon 0.4.2", r#"{"traceCapture": false}"#).unwrap();
    let _ = begin_single_dispatch(data, approved.op_id, &cloud, &approved.candidate_sha256, Some(&trace_off), now).unwrap();
    let _ = record_dispatch_outcome(data, approved.op_id, None, Some("network timeout".to_string())).unwrap();
    let stuck = reconcile_submission(data, approved.op_id, &[], None).unwrap();
    assert_eq!(stuck.phase, YukonOpPhase::NeedsAttention);

    // Malformed non-empty string MUST reject with invalid_params instead of silently cancelling.
    let bad_str = cloak_core::yukon_ops::dispatch_yukon_ops_action(
        data,
        "resolve",
        json!({
            "opId": approved.op_id,
            "remoteSubmissionId": "not-a-valid-uuid",
            "resolutionNote": "typo"
        }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap_err();
    assert_eq!(bad_str.code(), "invalid_params");

    // Non-string / non-null remoteSubmissionId MUST reject with invalid_params.
    let bad_type = cloak_core::yukon_ops::dispatch_yukon_ops_action(
        data,
        "resolve",
        json!({
            "opId": approved.op_id,
            "remoteSubmissionId": 12345,
            "resolutionNote": "wrong type"
        }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap_err();
    assert_eq!(bad_type.code(), "invalid_params");

    // Op MUST remain in NeedsAttention untouched after both rejected calls.
    let still_stuck = cloak_core::yukon_ops::list_ops(data, Some(track_id)).unwrap();
    assert_eq!(still_stuck[0].phase, YukonOpPhase::NeedsAttention);
    assert_eq!(still_stuck[0].remote_submission_id, None);

    // Valid UUID links the remote submission and transitions to CheckingSubmission.
    let linked_id = Uuid::new_v4();
    let linked_val = cloak_core::yukon_ops::dispatch_yukon_ops_action(
        data,
        "resolve",
        json!({
            "opId": approved.op_id,
            "remoteSubmissionId": linked_id,
            "resolutionNote": "Found on public Yukon history"
        }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap();
    assert_eq!(linked_val["op"]["phase"], "checkingSubmission");
    assert_eq!(
        linked_val["op"]["remoteSubmissionId"],
        linked_id.to_string()
    );
}

#[test]
fn yukon_ops_sm7_sm9_deadline_contradictory_promo_and_clear_local_preserve_dispatched() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let track_id = Uuid::new_v4();
    let mk_insp = || YukonCheckoutInspectReply {
        inspected_at: "2026-12-14T12:00:00Z".into(),
        scope_label: "solution-arm".into(),
        manifest_sha256: None,
        manifest_verified: false,
        total_bytes: 32,
        files: vec![YukonCheckoutEntry {
            id: "solution-arm/lib.rs".into(),
            digest: "dd".repeat(32),
            bytes: 32,
            binary: false,
            executable: Some(false),
        }],
        preflight_findings: vec![],
    };

    // SM-7a: Unparseable non-empty closesAt MUST reject approval with yukon_deadline_unknown.
    let bad_deadline = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "bench/bad-deadline".into(),
            track_title: None,
            evaluation_id: None,
            closes_at: Some("not-a-timestamp".into()),
            base_rev: None,
            max_submission_bytes: Some(4096),
            inspection: mk_insp(),
        },
        None,
    )
    .unwrap();
    let _ = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: bad_deadline.op_id,
            model: "claude-sonnet-4".into(),
            harness: "claude".into(),
            public_note: "Deadline check".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &[],
        &[],
        None,
    )
    .unwrap();
    let now = Utc::now();
    let cloud = policy_snapshot_from_posture(SecurityProfile::PrivateCloud, false, 1, now).unwrap();
    let dl_err = approve_proposal(data, bad_deadline.op_id, &cloud, Uuid::new_v4(), "mac-1", 300, now).unwrap_err();
    assert_eq!(dl_err.code(), "yukon_deadline_unknown");

    // SM-7b: Contradictory rejected + promoted receipt MUST route to NeedsAttention (never Promoted).
    let good = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "bench/promo-check".into(),
            track_title: None,
            evaluation_id: None,
            closes_at: None,
            base_rev: None,
            max_submission_bytes: Some(4096),
            inspection: mk_insp(),
        },
        None,
    )
    .unwrap();
    let _ = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: good.op_id,
            model: "claude-sonnet-4".into(),
            harness: "claude".into(),
            public_note: "Check contradictory promotion".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &[],
        &[],
        None,
    )
    .unwrap();
    let approved = approve_proposal(data, good.op_id, &cloud, Uuid::new_v4(), "mac-1", 300, now).unwrap();
    let trace_off = parse_yukon_trace_policy("yukon 0.4.2", r#"{"traceCapture": false}"#).unwrap();
    let _ = begin_single_dispatch(data, approved.op_id, &cloud, &approved.candidate_sha256, Some(&trace_off), now).unwrap();
    let remote_id = Uuid::new_v4();
    let _ = record_dispatch_outcome(data, approved.op_id, Some(remote_id), None).unwrap();
    let contradictory = YukonReceipt {
        id: remote_id,
        benchmark_id: track_id,
        status: Some("rejected".into()),
        decision: "Rejected".into(),
        promotion_status: Some("promoted".into()),
        ..YukonReceipt::default()
    };
    let rec = reconcile_submission(data, approved.op_id, &[contradictory], None).unwrap();
    assert_eq!(rec.phase, YukonOpPhase::NeedsAttention);

    // SM-9: clear_local removes non-dispatched ops while preserving dispatched/NeedsAttention locks.
    let cleared = cloak_core::yukon_ops::clear_local_ops(data).unwrap();
    assert_eq!(cleared, 1);
    let remaining = cloak_core::yukon_ops::list_ops(data, Some(track_id)).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].op_id, approved.op_id);
}

#[test]
fn yukon_describe_action_graph_and_shared_ledger_roundtrip() {
    use chrono::{Duration, Utc};
    use cloak_core::yukon::dispatch_yukon_mcp_tool;
    use cloak_core::yukon_ops::dispatch_yukon_ops_action;

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let home = tmp.path();
    let track_id = Uuid::new_v4();
    let mk_ctx = |profile: SecurityProfile, offline: bool| DomainMcpCallContext {
        caller_label: Some("Claude Code".into()),
        is_remote: false,
        security_profile: Some(profile),
        offline_session_enforced: offline,
        require_tor: None,
        tor_socks_port: None,
        tor_socks_unix_path: None,
        private_terms: vec![],
        private_corpus: vec![],
    };

    // 1. Offline / LocalOnly describe returns explicit actionGraph blockers and zero-account browsing notice.
    let local_ctx = mk_ctx(SecurityProfile::LocalOnly, true);
    let desc_offline =
        dispatch_yukon_mcp_tool(data, home, "cloak_yukon_describe", &json!({}), &local_ctx)
            .unwrap();
    assert_eq!(
        desc_offline["requirements"]["yukonAccountRequiredForBrowseOrPreflight"],
        json!(false)
    );
    assert_eq!(
        desc_offline["requirements"]["walletOrFundsRequiredForBrowseOrPreflight"],
        json!(false)
    );
    let graph_offline = desc_offline["actionGraph"].as_array().unwrap();
    assert!(graph_offline.iter().any(|n| {
        n["action"] == "browse_public_catalog"
            && n["status"] == "blocked"
            && n["blockerCode"] == "offline_session"
    }));
    assert!(
        graph_offline
            .iter()
            .any(|n| n["action"] == "inspect_local_checkout" && n["status"] == "ready")
    );
    assert!(
        graph_offline
            .iter()
            .any(|n| n["action"] == "propose_submission"
                && n["blockerCode"] == "no_staged_candidate")
    );
    assert!(
        graph_offline
            .iter()
            .any(|n| n["action"] == "managed_cli_submit" && n["status"] == "unavailable")
    );

    // 2. Stage + propose + expired approval updates liveSummary & actionGraph accurately under PrivateCloud.
    let insp = YukonCheckoutInspectReply {
        inspected_at: "2026-12-15T00:00:00Z".into(),
        scope_label: "solution-arm".into(),
        manifest_sha256: Some("a".repeat(64)),
        manifest_verified: true,
        total_bytes: 256,
        files: vec![YukonCheckoutEntry {
            id: "solution-arm/lib.rs".into(),
            digest: "b".repeat(64),
            bytes: 256,
            binary: false,
            executable: Some(false),
        }],
        preflight_findings: vec![],
    };
    let staged = stage_candidate(
        data,
        YukonStageCandidateInput {
            track_id,
            track_name: "bench/graph".into(),
            track_title: Some("Graph Bench".into()),
            evaluation_id: None,
            closes_at: None,
            base_rev: None,
            max_submission_bytes: Some(4096),
            inspection: insp,
        },
        Some("Claude Code".into()),
    )
    .unwrap();
    let _ = propose_submission(
        data,
        YukonProposeSubmissionInput {
            op_id: staged.op_id,
            model: "claude-sonnet-4".into(),
            harness: "claude".into(),
            public_note: "Clean note".into(),
            reused_submission_ids: vec![],
            coauthors: vec![],
            disclosures: vec![],
        },
        &[],
        &[],
        Some("Claude Code".into()),
    )
    .unwrap();
    let past = Utc::now() - Duration::seconds(600);
    let past_policy =
        policy_snapshot_from_posture(SecurityProfile::PrivateCloud, false, 1, past).unwrap();
    let _ = approve_proposal(
        data,
        staged.op_id,
        &past_policy,
        Uuid::new_v4(),
        "mac-1",
        60,
        past,
    )
    .unwrap();

    let cloud_ctx = mk_ctx(SecurityProfile::PrivateCloud, false);
    let desc_cloud =
        dispatch_yukon_mcp_tool(data, home, "cloak_yukon_describe", &json!({}), &cloud_ctx)
            .unwrap();
    assert_eq!(desc_cloud["liveSummary"]["approvedExpired"], json!(1));
    let graph_cloud = desc_cloud["actionGraph"].as_array().unwrap();
    assert!(
        graph_cloud
            .iter()
            .any(|n| n["action"] == "browse_public_catalog" && n["status"] == "ready")
    );
    assert!(
        graph_cloud
            .iter()
            .any(|n| n["action"] == "propose_submission" && n["status"] == "ready")
    );
    assert!(
        graph_cloud
            .iter()
            .any(|n| n["action"] == "owner_approval" && n["blockerCode"] == "approval_expired")
    );

    // 3. SM-2 shared ledger: MCP add_hypothesis is visible via yukon.ops ledger_list, and UI upsert/delete sync back to MCP.
    let added = dispatch_yukon_mcp_tool(
        data,
        home,
        "cloak_yukon_ledger",
        &json!({
            "action": "add_hypothesis", "trackId": track_id.to_string(),
            "lens": "systems", "hypothesis": "Unroll NTT inner loop"
        }),
        &cloud_ctx,
    )
    .unwrap();
    let entry_id = added["entry"]["id"].as_str().unwrap().to_string();

    let ui_list = dispatch_yukon_ops_action(
        data,
        "ledger_list",
        json!({ "trackId": track_id.to_string() }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap();
    assert_eq!(ui_list["entries"].as_array().unwrap().len(), 1);
    assert_eq!(ui_list["entries"][0]["recordedBy"], json!("Claude Code"));

    let _ = dispatch_yukon_ops_action(
        data,
        "ledger_upsert",
        json!({
            "id": entry_id, "trackId": track_id.to_string(), "createdAt": "2026-12-15T00:00:00Z",
            "lens": "systems", "hypothesis": "Unroll NTT inner loop", "targetFile": "solution-arm/lib.rs",
            "trialsMs": [14.2, 14.0, 14.1], "status": "win", "notes": "Confirmed locally", "recordedBy": "Claude Code"
        }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap();
    let mcp_list = dispatch_yukon_mcp_tool(
        data,
        home,
        "cloak_yukon_ledger",
        &json!({ "action": "list", "trackId": track_id.to_string() }),
        &cloud_ctx,
    )
    .unwrap();
    assert_eq!(mcp_list["entries"][0]["status"], json!("win"));
    assert_eq!(
        mcp_list["entries"][0]["trialsMs"].as_array().unwrap().len(),
        3
    );

    let del = dispatch_yukon_ops_action(
        data,
        "ledger_delete",
        json!({ "entryId": entry_id }),
        SecurityProfile::PrivateCloud,
        false,
        1,
        &[],
    )
    .unwrap();
    assert_eq!(del["deleted"], json!(true));
    let empty_list = dispatch_yukon_mcp_tool(
        data,
        home,
        "cloak_yukon_ledger",
        &json!({ "action": "list", "trackId": track_id.to_string() }),
        &cloud_ctx,
    )
    .unwrap();
    assert_eq!(empty_list["count"], json!(0));
}
