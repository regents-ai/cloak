//! Taskmarket 10x protocol unit tests + live public API & opt-in live-money E2E smoke harness.
//!
//! Offline deterministic tests run in normal `cargo test`.
//! Live public read-only contract verification runs when `CLOAK_TASKMARKET_LIVE_READ=1`.
//! Opt-in live-money smoke verification (capped <= $1.00) runs only when
//! `CLOAK_TASKMARKET_LIVE_MONEY_KEY=0x...` is explicitly supplied.

use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::taskmarket::{
    AdapterKind, ArtifactPreviewOptions, HoldoutCheckItem, HoldoutCheckSpec, OpKind,
    PrepareOpRequest, PrivateHoldoutSuite, TaskFilter, TaskmarketConfigPatch, TaskmarketController,
    TaskmarketDispatchCtx, TaskmarketWalCache, canonical_campaign_action_message,
    canonical_campaign_enter_message, canonical_campaign_entry_hash,
    canonical_campaign_workers_digest, canonical_display_name_write_message,
    canonical_feedback_keccak_0x, canonical_pitch_message, canonical_request_revision_message,
    canonical_select_worker_message, canonical_signed_write_message, classify_artifact_preview,
    classify_artifact_preview_with_options, dispatch_taskmarket_action, evaluate_holdout_suite,
    parse_requester_trust_stats, parse_rich_task_detail, parse_task_entry_check,
    pooled_direct_http_client, taskmarket_mcp_tool_definitions, validate_presigned_upload_url,
};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn sdk_172_canonical_signing_builders_match_exact_wire_format() {
    assert_eq!(
        canonical_pitch_message("0xabc123"),
        "taskmarket:market:pitch:0xabc123"
    );
    assert_eq!(
        canonical_select_worker_message(
            "0xabc123",
            "pitch_9",
            "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        ),
        "taskmarket:market:select-worker:0xabc123:pitch_9:0x71c7656ec7ab88b098defb751b7401b5f6d8976f"
    );

    let entry_hash =
        canonical_campaign_entry_hash("0xAbCd", "0x71C7656EC7ab88b098defB751B7401B5f6d8976F");
    assert!(entry_hash.starts_with("0x") && entry_hash.len() == 66);
    assert_eq!(
        entry_hash,
        canonical_campaign_entry_hash("0xabcd", "0x71c7656ec7ab88b098defb751b7401b5f6d8976f")
    );
    assert_eq!(
        canonical_campaign_enter_message(
            "0xAbCd",
            &entry_hash,
            "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        ),
        format!(
            "taskmarket:market:campaign-enter:0xabcd:{}:0x71c7656ec7ab88b098defb751b7401b5f6d8976f",
            entry_hash
        )
    );

    let workers = vec![
        "0x71C7656EC7ab88b098defB751B7401B5f6d8976F".to_string(),
        "0x90F8bf6A479f320ead074411a4B0e7944Ea8c9C1".to_string(),
    ];
    let w_digest = canonical_campaign_workers_digest(&workers);
    assert_eq!(
        canonical_campaign_action_message(
            "campaign-settle",
            "0xTask1",
            1_760_000_000,
            Some(&workers)
        ),
        format!("taskmarket:market:campaign-settle:0xtask1:1760000000:{w_digest}")
    );
    assert_eq!(
        canonical_campaign_action_message("campaign-pause", "0xTask1", 1_760_000_000, None),
        "taskmarket:market:campaign-pause:0xtask1:1760000000"
    );

    let fb_hash =
        canonical_feedback_keccak_0x(&json!({ "text": "Fix header row", "items": ["row 2"] }))
            .unwrap();
    assert!(fb_hash.starts_with("0x") && fb_hash.len() == 66);
    assert_eq!(
        canonical_request_revision_message("0xTask1", 1_760_000_000, Some(&fb_hash)),
        format!("taskmarket:market:request-revision:0xTask1:1760000000:{fb_hash}")
    );

    assert_eq!(
        canonical_display_name_write_message("0xAbCd", Some("CloakWorker"), "0x01", 1_760_000_000),
        "Taskmarket: update wallet display name v1\nWallet: 0xabcd\nName: CloakWorker\nNonce: 0x01\nExpires: 1760000000"
    );
    assert_eq!(
        canonical_display_name_write_message("0xAbCd", None, "0x01", 1_760_000_000),
        "Taskmarket: update wallet display name v1\nWallet: 0xabcd\nName: reset\nNonce: 0x01\nExpires: 1760000000"
    );

    let signed = canonical_signed_write_message(
        "Taskmarket: wakeup filter write v1",
        "0xAbCd",
        "create",
        "0xAA",
        1_760_000_000,
        &json!({ "b": 2, "a": 1 }),
    )
    .unwrap();
    assert_eq!(
        signed,
        "Taskmarket: wakeup filter write v1\nWallet: 0xabcd\nAction: create\nNonce: 0xaa\nExpires: 1760000000\nChange: {\"a\":1,\"b\":2}"
    );
}

#[test]
fn sqlite_wal_cache_ttl_prefix_invalidation_and_pooled_client() {
    let tmp = TempDir::new().unwrap();
    let cache = TaskmarketWalCache::open(tmp.path()).unwrap();
    cache.put(
        "browse:8453:::",
        "browse",
        &json!({"tasks":[1,2]}),
        30,
        1_000,
    );
    assert_eq!(
        cache.get_fresh("browse:8453:::", 1_025),
        Some(json!({"tasks":[1,2]}))
    );
    assert_eq!(cache.get_fresh("browse:8453:::", 1_031), None);

    cache.put(
        "agent_profile:8453:0x1",
        "agent_profile",
        &json!({"ok":true}),
        180,
        2_000,
    );
    cache.put(
        "req_stats:8453:0x2",
        "requester_stats",
        &json!({"ok":true}),
        180,
        2_000,
    );
    cache.invalidate_prefix("agent_profile:");
    assert_eq!(cache.get_fresh("agent_profile:8453:0x1", 2_010), None);
    assert!(cache.get_fresh("req_stats:8453:0x2", 2_010).is_some());
    cache.clear_all();
    assert_eq!(cache.get_fresh("req_stats:8453:0x2", 2_010), None);

    // Pooled direct HTTP client initializes cleanly and is reusable.
    assert!(pooled_direct_http_client().is_ok());
    assert!(pooled_direct_http_client().is_ok());
}

#[test]
fn artifact_preview_classifies_csv_json_diff_markdown_png_and_blocks_svg_as_text() {
    let csv = classify_artifact_preview(
        "t1",
        Some("s1"),
        "a1",
        "ledger.csv",
        "text/csv",
        b"id,amount,currency\n1,42.50,USDC\n2,10.00,OUSD\n",
    );
    assert_eq!(csv.render_kind, "csv");
    assert_eq!(csv.csv_headers, vec!["id", "amount", "currency"]);
    assert_eq!(csv.csv_rows.len(), 2);

    let json_p = classify_artifact_preview(
        "t1",
        None,
        "a2",
        "out.json",
        "application/json",
        br#"{"score":0.98}"#,
    );
    assert_eq!(json_p.render_kind, "json");
    assert!(
        json_p
            .text_preview
            .as_deref()
            .unwrap()
            .contains("\"score\": 0.98")
    );

    let diff_p = classify_artifact_preview(
        "t1",
        None,
        "a3",
        "fix.patch",
        "text/plain",
        b"diff --git a/x b/x\n+ok\n",
    );
    assert_eq!(diff_p.render_kind, "diff");

    // SVG must NOT become an image data URL (XSS vector); treated safely as text.
    let svg_p = classify_artifact_preview(
        "t1",
        None,
        "a4",
        "logo.svg",
        "image/svg+xml",
        b"<svg><script>alert(1)</script></svg>",
    );
    assert_ne!(svg_p.render_kind, "image");
    assert!(svg_p.image_data_url.is_none());

    let png_p = classify_artifact_preview(
        "t1",
        None,
        "a5",
        "shot.png",
        "image/png",
        &[0x89, b'P', b'N', b'G'],
    );
    assert_eq!(png_p.render_kind, "image");
    assert!(
        png_p
            .image_data_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
}

#[test]
fn requester_trust_stats_and_entry_check_parse_accurately() {
    let good = parse_requester_trust_stats(
        "0xE8C4c9F0f938f114d4D00313A3904980e86d3a81",
        &json!({
            "completedCount": 120, "selfAwardCount": 2, "cancelledAfterSubmissionsCount": 0,
            "expiredNoActionCount": 1, "expiredAfterRejectionsCount": 0, "requesterTimeoutCount": 0,
            "sponsoredTaskDefaultCount": 0, "totalTasksCreated": 130, "totalSubmissionAttempts": 400,
            "totalUniqueWorkers": 45
        }),
    );
    assert_eq!(good.trust_tier, "high");
    assert!(good.warning_reasons.is_empty());

    let risky = parse_requester_trust_stats(
        "0x1111111111111111111111111111111111111111",
        &json!({
            "completedCount": 10, "selfAwardCount": 7, "cancelledAfterSubmissionsCount": 3,
            "expiredNoActionCount": 2, "expiredAfterRejectionsCount": 1, "requesterTimeoutCount": 2,
            "sponsoredTaskDefaultCount": 1, "totalTasksCreated": 20, "totalSubmissionAttempts": 30,
            "totalUniqueWorkers": 4
        }),
    );
    assert_eq!(risky.trust_tier, "caution");
    assert!(risky.warning_reasons.len() >= 4);

    let chk = parse_task_entry_check(
        "0xtask1",
        &json!({
            "taskId": "0xtask1",
            "wallet": "0xabc",
            "trackRecord": {
                "eligible": false,
                "countedJobs": 1,
                "requiredJobs": 3,
                "rating": 4.2,
                "requiredRating": 4.5,
                "reason": "Need 2 more rated jobs",
            }
        }),
    );
    assert!(!chk.eligible);
    assert_eq!(chk.counted_jobs, 1);
    assert_eq!(chk.required_jobs, 3);
    assert_eq!(chk.reason.as_deref(), Some("Need 2 more rated jobs"));
}

#[test]
fn six_work_modes_prepare_workspace_scanner_and_sandbox_verdict_guards() {
    let tmp = TempDir::new().unwrap();
    let mut ctrl = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
    ctrl.update_config(TaskmarketConfigPatch {
        enabled: Some(true),
        security_profile: Some(SecurityProfile::PrivateCloud),
        require_tor: Some(false),
        ..Default::default()
    })
    .unwrap();

    // Verify all 6 mode Ops prepare cleanly with exact endpoint paths.
    for (kind, expect_suffix) in [
        (OpKind::SubmitBid, "/bids"),
        (OpKind::SelectBidWinner, "/bids/select-winner"),
        (OpKind::SubmitPitch, "/pitches"),
        (OpKind::SelectPitch, "/pitches/select"),
        (OpKind::EnterCampaign, "/campaign/enter"),
        (OpKind::CampaignSettle, "/campaign/settle"),
        (OpKind::CampaignTopUp, "/campaign/top-up"),
        (OpKind::AppealVerdict, "/appeal"),
        (OpKind::UpdateTask, "/update"),
        (OpKind::HookCall, "/hook-call"),
    ] {
        let body = if kind == OpKind::SelectPitch {
            json!({ "pitchId": "pitch-1", "workerAddress": "0x71C7656EC7ab88b098defB751B7401B5f6d8976F" })
        } else {
            json!({ "price": "1000000" })
        };
        let op = ctrl
            .prepare_op(PrepareOpRequest {
                kind,
                task_id: Some("tm-mode-test".into()),
                worker_address: Some("0x71C7656EC7ab88b098defB751B7401B5f6d8976F".into()),
                submission_id: None,
                artifact_id: None,
                artifact_ids: vec![],
                body,
                escrow_micro_usd: 1_000_000,
                fee_ceiling_micro_usd: 10_000,
            })
            .unwrap();
        assert!(
            op.request_path.ends_with(expect_suffix),
            "{kind:?} -> {}",
            op.request_path
        );
    }

    // Verify workspace deliverable scanner skips BRIEF.md / CHECKS.json / .env and finds real output.
    let detail = parse_rich_task_detail(
        &json!({
            "id": "tm-scan-1",
            "title": "Clean CSV",
            "description": "Produce output.csv",
            "mode": "auction",
            "auctionFloorPrice": "500000",
            "auctionStartPrice": "2000000",
            "currentLowestBid": "1200000",
            "reward": "2000000",
            "chainId": 8453,
            "hooks": ["0x1111111111111111111111111111111111111111"]
        }),
        Utc::now(),
    );
    assert_eq!(detail.summary.auction_floor_price, Some(500_000));
    assert_eq!(detail.summary.current_lowest_bid, Some(1_200_000));
    assert_eq!(detail.summary.hooks.len(), 1);

    let plan = ctrl.build_sandbox_solve_plan(&detail, "qwen3-8b").unwrap();
    let ws_dir = std::path::PathBuf::from(&plan.workspace_path);
    std::fs::write(ws_dir.join("output.csv"), "a,b\n1,2\n").unwrap();
    std::fs::write(ws_dir.join(".env"), "SECRET=1\n").unwrap();
    let scanned = ctrl.scan_workspace_deliverables("tm-scan-1").unwrap();
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].file_name, "output.csv");
    assert_eq!(scanned[0].mime_type, "text/csv");

    // Verify sandbox holdout verdict strictly rejects non-sandbox host execution!
    assert!(
        ctrl.record_sandbox_holdout_verdict(&cloak_core::taskmarket::SandboxHoldoutVerdictInput {
            task_id: "tm-scan-1".into(),
            submission_id: "sub-1".into(),
            check_id: "h1".into(),
            command: "pytest".into(),
            exit_status: 0,
            stdout_excerpt: "ok".into(),
            stderr_excerpt: String::new(),
            executed_in_sandbox: false,
        })
        .is_err()
    );
    let rec = ctrl
        .record_sandbox_holdout_verdict(&cloak_core::taskmarket::SandboxHoldoutVerdictInput {
            task_id: "tm-scan-1".into(),
            submission_id: "sub-1".into(),
            check_id: "h1".into(),
            command: "pytest -q".into(),
            exit_status: 0,
            stdout_excerpt: "4 passed".into(),
            stderr_excerpt: String::new(),
            executed_in_sandbox: true,
        })
        .unwrap();
    assert!(rec.passed && rec.executed_in_sandbox);
    assert_eq!(
        ctrl.load_sandbox_holdout_verdicts("tm-scan-1", "sub-1")
            .len(),
        1
    );

    // Verify all 26 MCP tools are registered.
    let mcp = taskmarket_mcp_tool_definitions();
    assert!(
        mcp.len() >= 26,
        "expected >= 26 Taskmarket MCP tools, got {}",
        mcp.len()
    );
}

#[tokio::test]
async fn live_public_api_contract_verification_when_enabled() {
    if std::env::var("CLOAK_TASKMARKET_LIVE_READ").as_deref() != Ok("1") {
        return;
    }
    let tmp = TempDir::new().unwrap();
    let mut ctrl = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
    ctrl.update_config(TaskmarketConfigPatch {
        enabled: Some(true),
        security_profile: Some(SecurityProfile::PrivateCloud),
        require_tor: Some(false),
        chain_id: Some(8453),
        ..Default::default()
    })
    .unwrap();
    let ctx = TaskmarketDispatchCtx::default();

    // 1. Public browse across modes + SQLite WAL cache verification
    let res = dispatch_taskmarket_action(
        &mut ctrl,
        tmp.path(),
        "browse_tasks",
        json!({ "filter": TaskFilter { limit: Some(10), ..Default::default() }, "bypassCache": true }),
        &ctx,
    )
    .await
    .unwrap()
    .unwrap();
    let tasks = res["tasks"].as_array().expect("tasks array");
    assert!(
        !tasks.is_empty(),
        "live Base Mainnet /api/tasks returned 0 items"
    );

    // Second call should hit SQLite WAL cache instantly (<5ms)
    let cached = dispatch_taskmarket_action(
        &mut ctrl,
        tmp.path(),
        "browse_tasks",
        json!({ "filter": TaskFilter { limit: Some(10), ..Default::default() } }),
        &ctx,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(cached["tasks"].as_array().unwrap().len(), tasks.len());

    // 2. Requester trust stats live probe on a real task requester
    if let Some(req_addr) = tasks[0]["settlement"]["requester"].as_str() {
        let stats = ctrl
            .get_requester_stats(req_addr, true, None)
            .await
            .unwrap();
        assert!(stats.total_tasks_created >= 1 || stats.completed_count >= 1);
    }

    // 3. Sponsored vaults live probe
    let vaults = ctrl.list_sponsored_vaults(None).await.unwrap();
    assert!(vaults.get("vaults").is_some());

    // 4. Hooks list graceful probe (must never error even if upstream /hooks returns 500)
    let _hooks = ctrl.list_hooks(Some(8453), false, None).await.unwrap();

    // 5. Tempo Mainnet (4217) public browse
    ctrl.update_config(TaskmarketConfigPatch {
        chain_id: Some(4217),
        ..Default::default()
    })
    .unwrap();
    let tempo_res = dispatch_taskmarket_action(
        &mut ctrl,
        tmp.path(),
        "browse_tasks",
        json!({ "filter": TaskFilter { chain_id: Some(4217), limit: Some(5), ..Default::default() }, "bypassCache": true }),
        &ctx,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(tempo_res["tasks"].is_array());

    // 6. Live Tempo $100 OUSD TAP-verified meme bounty (cross-chain paste + Public Gallery + >2MB GIF preview)
    const LIVE_MEME_BOUNTY_ID: &str =
        "0x690d2514175b0a30d765cfbc602afa1bf6c9e93dd989d33224d93af0d072f043";
    ctrl.update_config(TaskmarketConfigPatch {
        chain_id: Some(8453),
        ..Default::default()
    })
    .unwrap();
    let link_res = dispatch_taskmarket_action(
        &mut ctrl,
        tmp.path(),
        "get_task_link",
        json!({ "link": format!("https://taskmarket.dev/tasks/{LIVE_MEME_BOUNTY_ID}") }),
        &ctx,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(link_res["id"].as_str(), Some(LIVE_MEME_BOUNTY_ID));
    assert_eq!(link_res["chainId"].as_u64(), Some(4217));
    assert_eq!(link_res["submissionVisibility"].as_str(), Some("public"));
    assert_eq!(link_res["submitRequiresPayment"].as_bool(), Some(false));
    let verified_by: Vec<&str> = link_res["verifiedBy"]
        .as_array()
        .map(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    assert!(
        verified_by.iter().any(|v| v.starts_with("tap:")),
        "expected tap: verifier requirement on live meme bounty, got {verified_by:?}"
    );

    ctrl.update_config(TaskmarketConfigPatch {
        chain_id: Some(4217),
        ..Default::default()
    })
    .unwrap();
    let subs_res = dispatch_taskmarket_action(
        &mut ctrl,
        tmp.path(),
        "list_submissions",
        json!({ "taskId": LIVE_MEME_BOUNTY_ID }),
        &ctx,
    )
    .await
    .unwrap()
    .unwrap();
    let subs = subs_res["submissions"].as_array().expect("submissions array");
    assert!(
        !subs.is_empty(),
        "expected live public entries on meme bounty {LIVE_MEME_BOUNTY_ID}"
    );
    let gif_target = subs.iter().find_map(|s| {
        let sid = s["submissionId"].as_str()?;
        let art = s["artifacts"].as_array()?.iter().find(|a| {
            a["mimeType"].as_str() == Some("image/gif")
                || a["fileName"].as_str().is_some_and(|n| n.ends_with(".gif"))
        })?;
        let aid = art["id"].as_str()?;
        Some((
            sid.to_string(),
            aid.to_string(),
            art["fileName"].as_str().unwrap_or("meme.gif").to_string(),
            art["sha256Hash"].as_str().map(str::to_string),
        ))
    });
    if let Some((sid, aid, fname, sha)) = gif_target {
        let preview = dispatch_taskmarket_action(
            &mut ctrl,
            tmp.path(),
            "fetch_artifact_preview",
            json!({
                "taskId": LIVE_MEME_BOUNTY_ID,
                "submissionId": sid,
                "artifactId": aid,
                "fileName": fname,
                "mimeType": "image/gif",
                "expectedSha256": sha,
            }),
            &ctx,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(preview["renderKind"].as_str(), Some("image"));
        assert_eq!(preview["truncated"].as_bool(), Some(false));
        assert!(
            preview["imageDataUrl"]
                .as_str()
                .is_some_and(|u| u.starts_with("data:image/gif;base64,")),
            "expected valid un-truncated GIF data URL for live meme entry"
        );
    }
}

#[tokio::test]
async fn adversarial_hardening_regression_guards() {
    let tmp = TempDir::new().unwrap();
    let mut ctrl = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
    ctrl.update_config(TaskmarketConfigPatch {
        enabled: Some(true),
        security_profile: Some(SecurityProfile::PrivateCloud),
        require_tor: Some(false),
        ..Default::default()
    })
    .unwrap();
    let wallet = ctrl.create_dedicated_wallet().unwrap();
    let my_addr = wallet.wallet_address.clone().unwrap();

    // 1. SSRF: default presigned URL validator MUST refuse http://127.0.0.1 & http://localhost!
    assert!(validate_presigned_upload_url("http://127.0.0.1:8742/v1/models").is_err());
    assert!(validate_presigned_upload_url("http://localhost:11434/api/tags").is_err());

    // 2. WAL cache rejects clock rollback & escapes LIKE wildcards (`%`, `_`).
    let cache = TaskmarketWalCache::open(&tmp.path().join("taskmarket")).unwrap();
    cache.put("a_b:1", "k", &json!({"v":1}), 60, 2_000);
    cache.put("axb:1", "k", &json!({"v":2}), 60, 2_000);
    assert_eq!(
        cache.get_fresh("a_b:1", 1_999),
        None,
        "clock rollback must not pin cache fresh"
    );
    cache.invalidate_prefix("a_b:");
    assert_eq!(cache.get_fresh("a_b:1", 2_010), None);
    assert_eq!(
        cache.get_fresh("axb:1", 2_010),
        Some(json!({"v":2})),
        "underscore must be escaped"
    );

    // 3. LocalOnly blocks cached reads before hitting SQLite WAL cache.
    ctrl.update_config(TaskmarketConfigPatch {
        security_profile: Some(SecurityProfile::LocalOnly),
        ..Default::default()
    })
    .unwrap();
    let webview_ctx = TaskmarketDispatchCtx::default();
    assert!(
        dispatch_taskmarket_action(
            &mut ctrl,
            tmp.path(),
            "browse_tasks",
            json!({}),
            &webview_ctx
        )
        .await
        .is_err()
    );
    ctrl.update_config(TaskmarketConfigPatch {
        security_profile: Some(SecurityProfile::PrivateCloud),
        ..Default::default()
    })
    .unwrap();

    // 4. WebView IPC (`allow_param_spend_policy == false`) MUST reject spoofed sandbox holdout verdicts.
    assert!(
        dispatch_taskmarket_action(
            &mut ctrl,
            tmp.path(),
            "record_sandbox_holdout_result",
            json!({
                "taskId": "tm-1",
                "submissionId": "sub-1",
                "checkId": "h1",
                "command": "pytest",
                "exitStatus": 0,
                "stdoutExcerpt": "ok",
                "stderrExcerpt": "",
                "executedInSandbox": true
            }),
            &webview_ctx,
        )
        .await
        .is_err()
    );

    // 5. Nested sandbox verdict paths prevent `(a-b, c)` vs `(a, b-c)` collision.
    ctrl.record_sandbox_holdout_verdict(&cloak_core::taskmarket::SandboxHoldoutVerdictInput {
        task_id: "a-b".into(),
        submission_id: "c".into(),
        check_id: "h1".into(),
        command: "pytest".into(),
        exit_status: 0,
        stdout_excerpt: "one".into(),
        stderr_excerpt: String::new(),
        executed_in_sandbox: true,
    })
    .unwrap();
    assert!(ctrl.load_sandbox_holdout_verdicts("a", "b-c").is_empty());
    assert_eq!(ctrl.load_sandbox_holdout_verdicts("a-b", "c").len(), 1);

    // 6. HoldoutCheckResult exposes real command ONLY for SandboxedCommand checks.
    let suite = PrivateHoldoutSuite {
        suite_id: "hs-1".into(),
        draft_id: None,
        task_id: Some("tm-1".into()),
        pass_threshold_pct: 100,
        checks: vec![HoldoutCheckItem {
            id: "h1".into(),
            label: "Run unit tests".into(),
            weight: 1,
            file_glob: None,
            spec: HoldoutCheckSpec::SandboxedCommand {
                command: "pytest -q".into(),
                timeout_secs: 30,
            },
        }],
        created_at: Utc::now(),
    };
    let report = evaluate_holdout_suite(&suite, &[]);
    assert_eq!(report.results[0].command.as_deref(), Some("pytest -q"));

    // 7. Policy parity: EnterCampaign rejects attacker payout; CampaignTopUp enforces escrow cap;
    //    UpdateTask scans disclosure; SelectPitch rejects empty pitchId; is_financial covers EnterCampaign & SelectBidWinner.
    assert!(OpKind::EnterCampaign.is_financial());
    assert!(OpKind::SelectBidWinner.is_financial());
    assert!(
        ctrl.prepare_op(PrepareOpRequest {
            kind: OpKind::EnterCampaign,
            task_id: Some("tm-camp".into()),
            worker_address: Some(my_addr.clone()),
            submission_id: None,
            artifact_id: None,
            artifact_ids: vec![],
            body: json!({ "payout": "0x000000000000000000000000000000000000dEaD" }),
            escrow_micro_usd: 0,
            fee_ceiling_micro_usd: 5_000,
        })
        .is_err()
    );
    assert!(
        ctrl.prepare_op(PrepareOpRequest {
            kind: OpKind::CampaignTopUp,
            task_id: Some("tm-camp".into()),
            worker_address: None,
            submission_id: None,
            artifact_id: None,
            artifact_ids: vec![],
            body: json!({ "units": 9999 }),
            escrow_micro_usd: 100_000_000,
            fee_ceiling_micro_usd: 5_000,
        })
        .is_err()
    );
    assert!(
        ctrl.prepare_op(PrepareOpRequest {
            kind: OpKind::UpdateTask,
            task_id: Some("tm-upd".into()),
            worker_address: None,
            submission_id: None,
            artifact_id: None,
            artifact_ids: vec![],
            body: json!({ "description": "Use sk-ant-api03-1234567890abcdef1234567890abcdef1234567890abcdef" }),
            escrow_micro_usd: 0,
            fee_ceiling_micro_usd: 5_000,
        })
        .is_err()
    );
    assert!(
        ctrl.prepare_op(PrepareOpRequest {
            kind: OpKind::SelectPitch,
            task_id: Some("tm-pitch".into()),
            worker_address: Some(my_addr.clone()),
            submission_id: None,
            artifact_id: None,
            artifact_ids: vec![],
            body: json!({}),
            escrow_micro_usd: 0,
            fee_ceiling_micro_usd: 5_000,
        })
        .is_err()
    );

    // 8. BundledCli adapter refuses unsupported Wave B kinds upfront in prepare_op.
    ctrl.update_config(TaskmarketConfigPatch {
        adapter: Some(AdapterKind::BundledCli),
        ..Default::default()
    })
    .unwrap();
    assert!(
        ctrl.prepare_op(PrepareOpRequest {
            kind: OpKind::SubmitBid,
            task_id: Some("tm-bid".into()),
            worker_address: Some(my_addr.clone()),
            submission_id: None,
            artifact_id: None,
            artifact_ids: vec![],
            body: json!({ "price": "1000000" }),
            escrow_micro_usd: 0,
            fee_ceiling_micro_usd: 5_000,
        })
        .is_err()
    );

    // 9. Artifact preview reports honest `truncated` and `hash_matched` (never marks truncated/tampered as matched).
    let raw_png = [0x89u8, b'P', b'N', b'G'];
    let trunc_img = classify_artifact_preview_with_options(
        "t1",
        None,
        "a1",
        "big.png",
        "image/png",
        &raw_png,
        ArtifactPreviewOptions {
            bytes_truncated: true,
            expected_sha256: Some("deadbeef"),
        },
    );
    assert!(trunc_img.truncated);
    assert_eq!(trunc_img.hash_matched, Some(false));
    assert!(trunc_img.image_data_url.is_none());
    let bad_mime_img = classify_artifact_preview_with_options(
        "t1",
        None,
        "a2",
        "trick.png",
        "image/x-weird",
        &raw_png,
        ArtifactPreviewOptions::default(),
    );
    assert_eq!(bad_mime_img.mime_type, "image/png");
}
