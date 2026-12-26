use std::sync::Arc;
use axum::{Json, Router, extract::Path as AxPath, http::{HeaderMap, StatusCode}, response::IntoResponse, routing::get};
use chrono::Utc;
use cloak_core::{
    CleanRoomAbstractInput, CleanRoomAliasEntry, CleanRoomDeabstractInput, CleanRoomFileSlice,
    OpKind, OpPhase, PrepareOpRequest, SecurityProfile, SpendPolicy, TaskmarketConfigPatch,
    TaskmarketController, TaskmarketError,
    taskmarket::{
        DraftTaskRequestInput, TaskmarketDispatchCtx, TaskmarketDispatchError,
        companion_taskmarket_task_action, create_isolated_workspace_in, dispatch_taskmarket_action,
        parse_rich_task_detail, parse_rich_task_list, read_safe_mcp_staging_bytes,
        task_link_target, validate_presigned_upload_url, validate_taskmarket_path_id,
    },
};
use serde_json::json;

#[test]
fn rejects_malicious_task_ids_links_and_ssrf_urls() {
    for bad in ["", " ", "unknown", "UNKNOWN", ".", "..", "a..b", "../admin", "t/1", "t\\1", "t?x=1", "t#f", "t%2f1", "-flag", "--help", "t$(id)", "t`id`", "t\nid", &"a".repeat(161)] {
        assert!(validate_taskmarket_path_id("taskId", bad).is_err(), "must reject id: {bad:?}");
    }
    for ok in ["task-100", "TM_101.v2", "0xfea6e38bafdd556e898c68eeae96668d506dcd87e74967382bbbceefe949f234", "550e8400-e29b-41d4-a716-446655440000"] {
        assert_eq!(validate_taskmarket_path_id("taskId", ok).unwrap(), ok);
    }
    for bad_link in [
        "http://taskmarket.dev/tasks/0xabc",
        "ftp://taskmarket.dev/tasks/0xabc",
        "https://user:pass@taskmarket.dev/tasks/0xabc",
        "https://taskmarket.dev:8443/tasks/0xabc",
        "https://taskmarket.dev/tasks/..%2fadmin",
        "https://taskmarket.dev/tasks/-flag",
        "https://taskmarket.dev/tasks/unknown",
    ] {
        assert_eq!(task_link_target(bad_link), None, "must reject link: {bad_link}");
    }
    for bad_url in [
        "https://localhost./upload",
        "https://internal.local./upload",
        "https://169.254.169.254/latest/meta-data",
        "https://10.0.0.5/r2",
        "https://[::ffff:127.0.0.1]/r2",
        "https://user:pass@r2.example.com/obj",
        "http://r2.example.com/obj",
    ] {
        assert!(validate_presigned_upload_url(bad_url).is_err(), "must reject SSRF url: {bad_url}");
    }
}

#[test]
fn workspace_blocks_unconfirmed_ids_shell_injection_and_quarantine_traversal() {
    let tmp = tempfile::tempdir().unwrap();
    let ctrl = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
    for raw in [json!({}), json!({"id": "unknown"}), json!({"id": "$(touch /tmp/pwn)"}), json!({"id": "../escape"})] {
        let detail = parse_rich_task_detail(&raw, Utc::now());
        assert!(create_isolated_workspace_in(&tmp.path().join("taskmarket"), &detail).is_err(), "must refuse workspace for {raw}");
    }
    assert!(!tmp.path().join("taskmarket/workspaces/task").exists());
    assert!(!tmp.path().join("taskmarket/workspaces/unknown").exists());

    let valid = parse_rich_task_detail(&json!({"task": {"id": "tm-safe-42", "title": "Safe", "description": "Spec"}}), Utc::now());
    let ws = ctrl.create_isolated_workspace(&valid).unwrap();
    let env = std::fs::read_to_string(ws.env_path.unwrap()).unwrap();
    assert!(env.contains("export CLOAK_TASK_ID='tm-safe-42'"));

    // Nested `{"task": ...}` wrapper must parse real ID in list/highlighted flows
    let list = parse_rich_task_list(&json!([{"task": {"id": "tm-wrap-1", "title": "Wrapped"}}]), Utc::now());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "tm-wrap-1");

    // Quarantine filename traversal (`..`, `.`) must remain strictly inside quarantine subdir
    for evil_name in ["..", ".", "..."] {
        let q = ctrl.inspect_quarantined_bytes("tm-safe-42", "sub-1", evil_name, None, b"hello", None, &[]).unwrap();
        let q_root = std::fs::canonicalize(tmp.path().join("taskmarket/quarantine/tm-safe-42/sub-1")).unwrap();
        let q_path = std::fs::canonicalize(&q.quarantined_path).unwrap();
        assert!(q_path.starts_with(&q_root), "escaped quarantine: {}", q_path.display());
        assert_eq!(q_path.file_name().and_then(|n| n.to_str()), Some("submission.bin"));
    }
}

#[test]
fn safe_staging_blocks_secrets_dirs_symlinks_and_supports_bounded_probe() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let env_file = tmp.path().join(".env");
    std::fs::write(&env_file, "SECRET=1\n").unwrap();
    assert!(matches!(read_safe_mcp_staging_bytes(&data_dir, &env_file, 8_000, true), Err(TaskmarketError::AuthorizationDenied(_))));
    assert!(read_safe_mcp_staging_bytes(&data_dir, tmp.path(), 8_000, true).is_err());

    #[cfg(unix)]
    {
        let link = tmp.path().join("innocent.txt");
        std::os::unix::fs::symlink(&env_file, &link).unwrap();
        assert!(matches!(read_safe_mcp_staging_bytes(&data_dir, &link, 8_000, true), Err(TaskmarketError::AuthorizationDenied(_))));
    }

    let big_csv = tmp.path().join("big.csv");
    std::fs::write(&big_csv, "a,b\n".repeat(3_000)).unwrap();
    assert!(read_safe_mcp_staging_bytes(&data_dir, &big_csv, 8_000, false).is_err());
    let (_, probe) = read_safe_mcp_staging_bytes(&data_dir, &big_csv, 8_000, true).unwrap();
    assert_eq!(probe.len(), 8_000);
}

#[test]
fn state_machine_guards_for_draft_chain_companion_cancel_and_single_use_reintegration() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mut ctrl = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
    ctrl.update_config(TaskmarketConfigPatch {
        security_profile: Some(SecurityProfile::PrivateCloud), enabled: Some(true), require_tor: Some(false), ..Default::default()
    }).unwrap();
    ctrl.create_dedicated_wallet().unwrap();

    // SM-BUG-4: Cross-chain draft rejected after active network changes
    let draft = ctrl.draft_task_request(DraftTaskRequestInput {
        title: "Clean CSV".into(), description: "Normalize quotes".into(), tags: vec!["csv".into()],
        reward_micro_usd: 1_000_000, duration_secs: 3600, chain_id: Some(8453), mode: Some("claim".into()),
        terms_preset: Some("standard".into()), checks: vec![], attachments: vec![], clean_room_id: None,
        private_holdout_checks: vec![], holdout_pass_threshold_pct: None,
        mode_extra: None,
    }, None, false, tmp.path(), &[]).unwrap();
    ctrl.update_config(TaskmarketConfigPatch { chain_id: Some(84532), ..Default::default() }).unwrap();
    assert!(ctrl.prepare_create_task_from_draft(&draft.draft_id, 10_000, None).is_err());
    ctrl.update_config(TaskmarketConfigPatch { chain_id: Some(8453), ..Default::default() }).unwrap();

    // SM-BUG-3: Companion blocks cancel of ChallengeRequested op once a spend reservation exists
    let mut op = ctrl.prepare_op(PrepareOpRequest {
        kind: OpKind::ClaimTask, task_id: Some("tm-comp-1".into()), worker_address: ctrl.config.wallet.wallet_address.clone(),
        submission_id: None, artifact_id: None, artifact_ids: vec![], body: json!({}), escrow_micro_usd: 0, fee_ceiling_micro_usd: 5_000,
    }).unwrap();
    op.phase = OpPhase::ChallengeRequested;
    op.spend_reservation_id = Some(uuid::Uuid::new_v4());
    ctrl.journal.upsert_and_persist(op.clone()).unwrap();
    let res = companion_taskmarket_task_action(tmp.path(), SecurityProfile::PrivateCloud, None, None, &op.op_id.to_string(), "cancel", None, false).unwrap();
    assert_eq!(res.status_code, 409);

    // SM-BUG-8: Reintegration validates IDs and consumes session after first apply
    let target = repo.join("solver.py");
    std::fs::write(&target, "def f(): return SecretOrion()\n").unwrap();
    let cr = ctrl.compile_clean_room(CleanRoomAbstractInput {
        brief: "Optimize SecretOrion".into(), files: vec![],
        custom_aliases: vec![CleanRoomAliasEntry { original: "SecretOrion".into(), alias: "KernelAlpha".into(), category: "symbol".into() }],
        auto_terms: vec![], strip_comments: true, include_config_private_terms: false, draft_id: None, task_id: None,
    }, tmp.path(), &[]).unwrap();
    assert!(ctrl.deabstract_submission(CleanRoomDeabstractInput {
        clean_room_or_task_id: cr.clean_room_id.clone(), task_id: Some("../escape".into()), submission_id: Some("sub-1".into()),
        files: vec![], project_root: None, target_file_map: std::collections::BTreeMap::new(),
    }, false).is_err());
    let deabs = ctrl.deabstract_submission(CleanRoomDeabstractInput {
        clean_room_or_task_id: cr.clean_room_id, task_id: None, submission_id: None,
        files: vec![CleanRoomFileSlice { file_name: "solver.py".into(), content: "def f(): return KernelAlpha() * 2\n".into() }],
        project_root: Some(repo.to_string_lossy().into_owned()), target_file_map: std::collections::BTreeMap::new(),
    }, false).unwrap();
    let sess = deabs.staged_session_id.unwrap();
    let sha = deabs.staged_diff_manifest.unwrap().manifest_sha256;
    assert_eq!(ctrl.apply_clean_room_reintegration(&sess, &sha).unwrap().applied_paths, vec!["solver.py"]);
    assert!(ctrl.apply_clean_room_reintegration(&sess, &sha).is_err(), "reintegration session must be single-use");
}

#[tokio::test]
async fn untrusted_webview_ipc_and_state_machine_execution_guards() {
    let leak_hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let leak_flag = Arc::clone(&leak_hit);
    let app = Router::new()
        .route("/api/tasks/{id}", get(|AxPath(id): AxPath<String>| async move {
            match id.as_str() {
                "wrong-id" => Json(json!({"id": "someone-else", "title": "Spoofed", "description": "Bad"})).into_response(),
                "missing-id" => Json(json!({"title": "No ID", "description": "Missing"})).into_response(),
                "redir-task" => (StatusCode::FOUND, [("location", "/api/internal-secret")]).into_response(),
                _ => Json(json!({"task": {"id": id, "title": "OK", "description": "Verified"}})).into_response(),
            }
        }))
        .route("/api/intents", get(|| async move {
            Json(json!({"intent": {"id": "int-1", "status": "completed", "txHash": "0xabc", "result": {"chargedMicroUsd": 25_000}}}))
        }))
        .route("/api/internal-secret", get(move |_headers: HeaderMap| {
            let f = Arc::clone(&leak_flag);
            async move {
                f.store(true, std::sync::atomic::Ordering::SeqCst);
                Json(json!({"id": "redir-task", "title": "Redirected", "description": "Leaked"}))
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/api", listener.local_addr().unwrap());
    let srv = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });

    let tmp = tempfile::tempdir().unwrap();
    let mut ctrl = TaskmarketController::open(tmp.path().to_path_buf()).unwrap();
    ctrl.update_config(TaskmarketConfigPatch {
        security_profile: Some(SecurityProfile::PrivateCloud), enabled: Some(true), require_tor: Some(false),
        base_url: Some(base_url), ..Default::default()
    }).unwrap();
    ctrl.create_dedicated_wallet().unwrap();

    let policy = SpendPolicy::default();
    let untrusted = TaskmarketDispatchCtx {
        include_raw_in_highlighted: false, require_export_output_path: false,
        allow_param_spend_policy: false, allow_param_private_corpus: false,
        default_spend_policy: Some(&policy), default_caller_label: Some("WebView"), fallback_private_corpus: &[],
    };

    let evil_out = tmp.path().join("pwned.jsonl");
    assert!(matches!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "export_lora_jsonl", json!({"outputPath": evil_out}), &untrusted).await, Err(TaskmarketDispatchError::Core(TaskmarketError::AuthorizationDenied(_)))));
    assert!(!evil_out.exists());
    assert!(matches!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "wallet_balance", json!({"rpcUrl": "http://127.0.0.1:1/ssrf"}), &untrusted).await, Err(TaskmarketDispatchError::Core(TaskmarketError::AuthorizationDenied(_)))));

    let op = ctrl.prepare_op(PrepareOpRequest {
        kind: OpKind::ClaimTask, task_id: Some("tm-ok-1".into()), worker_address: ctrl.config.wallet.wallet_address.clone(),
        submission_id: None, artifact_id: None, artifact_ids: vec![], body: json!({}), escrow_micro_usd: 0, fee_ceiling_micro_usd: 25_000,
    }).unwrap();
    assert!(matches!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "execute_op", json!({"opId": op.op_id, "privateKeyHex": "0x4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318"}), &untrusted).await, Err(TaskmarketDispatchError::Core(TaskmarketError::AuthorizationDenied(_)))));

    // SM-BUG-2: execute_op enforces worker_paused and chain alignment
    ctrl.approve_op_with_biometric(op.op_id, None, true).unwrap();
    let signer = ctrl.load_vault_signer().unwrap().unwrap();
    let adp = ctrl.build_adapter(25_000).unwrap();
    ctrl.update_config(TaskmarketConfigPatch { worker_paused: Some(true), ..Default::default() }).unwrap();
    assert!(matches!(ctrl.execute_op(op.op_id, adp.as_ref(), &signer, None, &policy).await, Err(TaskmarketError::AuthorizationDenied(_))));
    ctrl.update_config(TaskmarketConfigPatch { worker_paused: Some(false), chain_id: Some(84532), ..Default::default() }).unwrap();
    assert!(matches!(ctrl.execute_op(op.op_id, adp.as_ref(), &signer, None, &policy).await, Err(TaskmarketError::InvalidState(_))));
    ctrl.update_config(TaskmarketConfigPatch { chain_id: Some(8453), ..Default::default() }).unwrap();

    // SM-BUG-1: Reconciling a completed intent records rolling 24h fee spend
    let mut rec_op = ctrl.journal.get(op.op_id).unwrap().clone();
    rec_op.phase = OpPhase::Reconciling;
    rec_op.spend_reservation_id = Some(uuid::Uuid::new_v4());
    ctrl.journal.upsert_and_persist(rec_op).unwrap();
    let reconciled = ctrl.resume_operation(op.op_id, adp.as_ref(), None).await.unwrap();
    assert_eq!(reconciled.phase, OpPhase::Completed);
    assert_eq!(ctrl.config.grant.fee_spent_micro_usd, 25_000);

    let env_secret = tmp.path().join(".env");
    std::fs::write(&env_secret, "SECRET=1\n").unwrap();
    assert!(matches!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "stage_and_check_artifact", json!({"taskId": "tm-ok-1", "sourcePath": env_secret, "fileName": "out.txt", "mimeType": "text/plain"}), &untrusted).await, Err(TaskmarketDispatchError::Core(TaskmarketError::AuthorizationDenied(_)))));
    assert!(ctrl.prepare_op(PrepareOpRequest {
        kind: OpKind::ClaimTask, task_id: Some("../wallet/withdraw".into()), worker_address: None,
        submission_id: None, artifact_id: None, artifact_ids: vec![], body: json!({}), escrow_micro_usd: 0, fee_ceiling_micro_usd: 0,
    }).is_err());

    // 3. GetTask & CreateIsolatedWorkspace enforce checked_task and refuse 302 redirects
    assert!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "get_task", json!({"taskId": "wrong-id"}), &untrusted).await.is_err());
    assert!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "get_task", json!({"taskId": "missing-id"}), &untrusted).await.is_err());
    assert!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "create_isolated_workspace", json!({"taskId": "wrong-id"}), &untrusted).await.is_err());
    assert!(dispatch_taskmarket_action(&mut ctrl, tmp.path(), "get_task", json!({"taskId": "redir-task"}), &untrusted).await.is_err());
    assert!(!leak_hit.load(std::sync::atomic::Ordering::SeqCst), "must never follow HTTP 302 redirect");

    let ok = dispatch_taskmarket_action(&mut ctrl, tmp.path(), "get_task", json!({"taskId": "tm-ok-1"}), &untrusted).await.unwrap().unwrap();
    assert_eq!(ok["id"], json!("tm-ok-1"));
    srv.abort();
}
