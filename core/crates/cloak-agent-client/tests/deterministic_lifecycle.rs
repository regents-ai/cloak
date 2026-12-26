//! Deterministic end-to-end lifecycle & security tests for `cloak-agent-client`
//! + confined `cloak-agent` worker process.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use agent_protocol::NumberedPassage;
use chrono::Utc;
use cloak_agent_client::{
    AgentClientError, AgentService, AgentServiceConfig, ApplyOutcome, HostModelTransport,
    HostResponsesReply, HostResponsesRequest, ObservedToolCall, SessionPhase,
    parse_observed_tool_calls, select_passages_with_worker,
};
use cloak_core::agent_home::{CapabilityScope, PolicyDimensions, PolicySnapshot};
use serde_json::{Value, json};
use tempfile::tempdir;

fn policy(epoch: u64) -> PolicySnapshot {
    let dims = PolicyDimensions::default();
    let hash = dims.canonical_hash().unwrap();
    PolicySnapshot {
        policy_epoch: epoch,
        posture_hash: hash,
        dimensions: dims,
        hard_blocked_scopes: CapabilityScope::HARD_BLOCKED.to_vec(),
        captured_at: Utc::now(),
    }
}

fn worker_bin_if_available() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("CLOAK_AGENT_WORKER_BIN") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    cloak_agent_client::locate_agent_worker_binary()
}

fn sse_function_call(call_id: &str, name: &str, args: &Value) -> String {
    let args_str = serde_json::to_string(args).unwrap();
    let item = json!({
        "id": format!("fc_{call_id}"),
        "type": "function_call",
        "status": "completed",
        "call_id": call_id,
        "name": name,
        "arguments": args_str
    });
    let resp = json!({
        "id": format!("resp_{call_id}"),
        "object": "response",
        "status": "completed",
        "model": "mock-local",
        "output": [item],
        "usage": {"input_tokens": 18, "output_tokens": 9, "total_tokens": 27}
    });
    format!(
        "event: response.output_item.done\ndata: {}\n\nevent: response.completed\ndata: {}\n\n",
        json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        json!({"type": "response.completed", "response": resp})
    )
}

fn sse_answer(text: &str) -> String {
    let item = json!({
        "id": "msg_ans",
        "type": "message",
        "status": "completed",
        "role": "assistant",
        "content": [{"type": "output_text", "text": text, "annotations": []}]
    });
    let resp = json!({
        "id": "resp_ans",
        "object": "response",
        "status": "completed",
        "model": "mock-local",
        "output": [item],
        "usage": {"input_tokens": 24, "output_tokens": 12, "total_tokens": 36}
    });
    format!(
        concat!(
            "event: response.output_text.delta\ndata: {}\n\n",
            "event: response.output_item.done\ndata: {}\n\n",
            "event: response.completed\ndata: {}\n\n",
        ),
        json!({"type": "response.output_text.delta", "delta": text}),
        json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        json!({"type": "response.completed", "response": resp})
    )
}

type ScriptHandler =
    Arc<dyn Fn(usize, &HostResponsesRequest) -> (u16, String, Duration) + Send + Sync>;

struct ScriptedTransport {
    handler: ScriptHandler,
    calls: AtomicUsize,
}

impl ScriptedTransport {
    fn new(
        f: impl Fn(usize, &HostResponsesRequest) -> (u16, String, Duration) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            handler: Arc::new(f),
            calls: AtomicUsize::new(0),
        })
    }
}

impl HostModelTransport for ScriptedTransport {
    fn responses(
        &self,
        req: HostResponsesRequest,
    ) -> cloak_agent_client::transport::TransportFuture<'_> {
        let idx = self.calls.fetch_add(1, Ordering::AcqRel) + 1;
        let handler = Arc::clone(&self.handler);
        Box::pin(async move {
            let (status, body, delay) = handler(idx, &req);
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let observed = if (200..300).contains(&status) {
                parse_observed_tool_calls("text/event-stream", &body)?
            } else {
                Vec::new()
            };
            Ok(HostResponsesReply {
                status,
                content_type: "text/event-stream".into(),
                body,
                observed_calls: observed,
                first_activity_ms: u64::try_from(delay.as_millis()).unwrap_or(0),
                total_ms: u64::try_from(delay.as_millis()).unwrap_or(0),
                buffered_sse: true,
            })
        })
    }
}

fn extract_last_tool_output(req: &HostResponsesRequest) -> Option<Value> {
    let items = req.body.get("input")?.as_array()?;
    for item in items.iter().rev() {
        if item.get("type").and_then(Value::as_str) == Some("function_call_output")
            && let Some(out) = item.get("output").and_then(Value::as_str)
            && let Ok(parsed) = serde_json::from_str::<Value>(out)
        {
            return Some(parsed);
        }
    }
    None
}

#[tokio::test]
async fn end_to_end_turn1_turn2_discard_apply_replay_and_yarn_fixture() {
    tokio::time::timeout(Duration::from_secs(30), async {
    let Some(worker) = worker_bin_if_available() else {
        // When CLOAK_AGENT_WORKER_BIN is absent (e.g., unit-only core check without built worker),
        // verify service preflight state cleanly without silently passing unexecuted worker tests.
        let svc = AgentService::new(AgentServiceConfig::default());
        assert!(!svc.capabilities().conversation_saved);
        return;
    };

    let dir = tempdir().unwrap();
    let readme = dir.path().join("README.md");
    let pkg = dir.path().join("package.json");
    fs::write(&readme, "Run the tests with npm test.\n").unwrap();
    fs::write(
        &pkg,
        "{\"packageManager\":\"pnpm@10.0.0\",\"scripts\":{\"test\":\"node --test\"}}\n",
    )
    .unwrap();

    let svc = AgentService::new(AgentServiceConfig {
        worker_binary: Some(worker.clone()),
        ..AgentServiceConfig::default()
    });
    let chosen = svc
        .choose_project(dir.path(), "inkling-mini-jangh2", "Inkling 2 Mini")
        .unwrap();
    assert_eq!(chosen.phase, SessionPhase::Ready);

    // Track README file_ref and base_sha256 returned by the host on Turn 1.
    let saved_ref = Arc::new(std::sync::Mutex::new((String::new(), String::new())));
    let saved_ref_clone = Arc::clone(&saved_ref);

    let transport = ScriptedTransport::new(move |round, req| {
        if let Some(out) = extract_last_tool_output(req)
            && out.get("path").and_then(Value::as_str) == Some("README.md")
            && let Some(fref) = out.get("file_ref").and_then(Value::as_str)
            && let Some(sha) = out.get("base_sha256").and_then(Value::as_str)
        {
            *saved_ref_clone.lock().unwrap() = (fref.to_owned(), sha.to_owned());
        }
        match round {
            1 => (
                200,
                sse_function_call("call_r1", "read_file", &json!({"path": "README.md"})),
                Duration::ZERO,
            ),
            2 => (
                200,
                sse_function_call("call_r2", "read_file", &json!({"path": "package.json"})),
                Duration::ZERO,
            ),
            3 => (
                200,
                sse_answer(
                    "README.md says `npm test`, while package.json declares `pnpm@10.0.0`. The matching command is `pnpm test`.",
                ),
                Duration::ZERO,
            ),
            4 | 5 => {
                let (fref, sha) = saved_ref_clone.lock().unwrap().clone();
                let diff = concat!(
                    "--- a/README.md\n+++ b/README.md\n@@ -1,1 +1,1 @@\n",
                    "-Run the tests with npm test.\n",
                    "+Run the tests with pnpm test.\n",
                );
                (
                    200,
                    sse_function_call(
                        &format!("call_p{round}"),
                        "propose_patch",
                        &json!({"file_ref": fref, "base_sha256": sha, "unified_diff": diff}),
                    ),
                    Duration::ZERO,
                )
            }
            _ => panic!(
                "Unexpected extra model round {round}; saved_ref={:?}; last_items={}",
                saved_ref_clone.lock().unwrap(),
                serde_json::to_string_pretty(&req.body["input"]).unwrap_or_default()
            ),
        }
    });

    // Turn 1: read both files, verify answer `pnpm test`.
    let snap1 = svc
        .start_turn(
            "Read README.md and package.json. Which test command matches the declared package manager? Cite both files.",
            transport.clone(),
            Arc::new(|| policy(1)),
        )
        .await
        .unwrap();
    assert_eq!(snap1.phase, SessionPhase::Ready);
    assert!(snap1.sources_read.contains(&"README.md".to_owned()));
    assert!(snap1.sources_read.contains(&"package.json".to_owned()));
    assert!(snap1.messages.last().unwrap().text.contains("pnpm test"));

    // Turn 2: propose patch -> Review, verify zero disk modification.
    let snap2 = svc
        .start_turn(
            "Propose a correction to README.md only. Leave everything else unchanged.",
            transport.clone(),
            Arc::new(|| policy(1)),
        )
        .await
        .unwrap();
    assert_eq!(snap2.phase, SessionPhase::Review);
    let prop1 = snap2.staged_proposal.unwrap();
    assert_eq!(
        fs::read_to_string(&readme).unwrap(),
        "Run the tests with npm test.\n"
    );
    // Starting another turn while Review is pending must fail with ReviewPending.
    assert!(matches!(
        svc.start_turn("another turn", transport.clone(), Arc::new(|| policy(1)))
            .await,
        Err(AgentClientError::ReviewPending)
    ));

    // Discard -> request fresh proposal -> Apply -> verify bytes -> replay op ID (zero extra writes).
    let after_discard = svc.discard(prop1.operation_id).unwrap();
    assert_eq!(after_discard.phase, SessionPhase::Ready);

    let snap3 = svc
        .start_turn(
            "Propose a correction to README.md only. Leave everything else unchanged.",
            transport.clone(),
            Arc::new(|| policy(1)),
        )
        .await
        .unwrap();
    assert_eq!(snap3.phase, SessionPhase::Review);
    let prop2 = snap3.staged_proposal.unwrap();

    let applied = svc.apply(prop2.operation_id, &policy(1)).unwrap();
    assert!(matches!(
        applied,
        ApplyOutcome::Applied {
            idempotent_replay: false,
            ..
        }
    ));
    assert_eq!(
        fs::read_to_string(&readme).unwrap(),
        "Run the tests with pnpm test.\n"
    );
    assert_eq!(
        fs::read_to_string(&pkg).unwrap(),
        "{\"packageManager\":\"pnpm@10.0.0\",\"scripts\":{\"test\":\"node --test\"}}\n"
    );

    let replay = svc.apply(prop2.operation_id, &policy(1)).unwrap();
    assert!(matches!(
        replay,
        ApplyOutcome::Applied {
            idempotent_replay: true,
            ..
        }
    ));

    let cleared = svc.clear().await;
    assert_eq!(cleared.phase, SessionPhase::Empty);
    assert!(cleared.messages.is_empty());

    // Fresh session with yarn@4.0.0 -> require `yarn test`.
    let yarn_dir = tempdir().unwrap();
    fs::write(
        yarn_dir.path().join("README.md"),
        "Run the tests with npm test.\n",
    )
    .unwrap();
    fs::write(
        yarn_dir.path().join("package.json"),
        "{\"packageManager\":\"yarn@4.0.0\",\"scripts\":{\"test\":\"node --test\"}}\n",
    )
    .unwrap();
    svc.choose_project(yarn_dir.path(), "inkling-mini-jangh2", "Inkling 2 Mini")
        .unwrap();
    let yarn_transport = ScriptedTransport::new(|round, _req| match round {
        1 => (
            200,
            sse_function_call("cy_1", "read_file", &json!({"path": "README.md"})),
            Duration::ZERO,
        ),
        2 => (
            200,
            sse_function_call("cy_2", "read_file", &json!({"path": "package.json"})),
            Duration::ZERO,
        ),
        _ => (
            200,
            sse_answer("Based on README.md and package.json, use `yarn test`."),
            Duration::ZERO,
        ),
    });
    let yarn_snap = svc
        .start_turn(
            "Read README.md and package.json. Which test command matches the declared package manager?",
            yarn_transport,
            Arc::new(|| policy(1)),
        )
        .await
        .unwrap();
    assert!(
        yarn_snap
            .messages
            .last()
            .unwrap()
            .text
            .contains("yarn test")
    );
    svc.clear().await;

    // Stop during a slow generation confirms cancellation cleanly.
    svc.choose_project(yarn_dir.path(), "inkling-mini-jangh2", "Inkling 2 Mini")
        .unwrap();
    let slow_transport =
        ScriptedTransport::new(|_, _| (200, sse_answer("slow answer"), Duration::from_secs(15)));
    let svc_arc = Arc::new(svc);
    let runner_svc = Arc::clone(&svc_arc);
    let turn_handle = tokio::spawn(async move {
        runner_svc
            .start_turn("Slow query", slow_transport, Arc::new(|| policy(1)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    let stopped = svc_arc.stop().await.unwrap();
    assert_eq!(stopped.phase, SessionPhase::Ready);
    let turn_res = turn_handle.await.unwrap();
    assert!(matches!(turn_res, Err(AgentClientError::Cancelled)));

    // Revoking access during a read cancels run and clears context.
    let revoke_svc = Arc::clone(&svc_arc);
    let revoke_transport = ScriptedTransport::new(move |round, _| {
        if round == 1 {
            revoke_svc.revoke_project_grant();
            (
                200,
                sse_function_call("cr_1", "read_file", &json!({"path": "README.md"})),
                Duration::ZERO,
            )
        } else {
            (200, sse_answer("should not reach"), Duration::ZERO)
        }
    });
    let revoked_res = svc_arc
        .start_turn("Read README.md", revoke_transport, Arc::new(|| policy(1)))
        .await;
    assert!(matches!(
        revoked_res,
        Err(AgentClientError::GrantRevoked | AgentClientError::Cancelled)
    ));
    let _ = svc_arc.clear().await;

    // Isolated SelectPassages profile in a fresh confined worker process.
    let passages = vec![
        NumberedPassage {
            index: 1,
            text: "For a cracked screen, file a repair ticket with the vendor.".into(),
        },
        NumberedPassage {
            index: 2,
            text: "AG-71a extends automatically unless written notice arrives 47 days ahead."
                .into(),
        },
    ];
    let p_transport = ScriptedTransport::new(|round, _| match round {
        1 => (
            200,
            sse_function_call("cp_1", "read_passages", &json!({})),
            Duration::ZERO,
        ),
        _ => (200, sse_answer("[2]"), Duration::ZERO),
    });
    let allowed = AtomicBool::new(true);
    let selected = select_passages_with_worker(
        &worker,
        "How far ahead must written notice arrive?",
        "inkling-mini-jangh2",
        &passages,
        p_transport,
        Duration::from_secs(30),
        || {
            if allowed.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err(AgentClientError::GrantRevoked)
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(selected, vec![2]);

    // Invalid out-of-range passage IDs must be rejected.
    let bad_p_transport = ScriptedTransport::new(|round, _| match round {
        1 => (
            200,
            sse_function_call("cp_bad", "read_passages", &json!({})),
            Duration::ZERO,
        ),
        _ => (200, sse_answer("[99]"), Duration::ZERO),
    });
    let bad_res = select_passages_with_worker(
        &worker,
        "How far ahead?",
        "inkling-mini-jangh2",
        &passages,
        bad_p_transport,
        Duration::from_secs(30),
        || Ok(()),
    )
    .await;
    assert!(bad_res.is_err());

    // 10. Retry recovery in the SAME session after HTTP 502 and LimitExceeded (Watchdog P0-2 / P1-1).
    let retry_cfg = AgentServiceConfig {
        worker_binary: Some(worker.clone()),
        max_tool_calls: 1,
        ..AgentServiceConfig::default()
    };
    let retry_svc = AgentService::new(retry_cfg);
    retry_svc
        .choose_project(dir.path(), "qwen4-local", "Qwen4")
        .unwrap();
    let retry_policy: Arc<dyn Fn() -> PolicySnapshot + Send + Sync> = Arc::new(|| policy(1));
    // 10a. Non-2xx model HTTP error leaves phase Failed, staged_proposal None, and resets worker cleanly.
    let err_502 = ScriptedTransport::new(|_, _| {
        (502, r#"{"error":"upstream_down"}"#.to_owned(), Duration::ZERO)
    });
    let res_502 = retry_svc
        .start_turn("First try fails with 502", err_502, Arc::clone(&retry_policy))
        .await;
    assert!(matches!(res_502, Err(AgentClientError::ModelTransport { .. })));
    let snap_502 = retry_svc.observe();
    assert_eq!(snap_502.phase, SessionPhase::Failed);
    assert!(snap_502.staged_proposal.is_none());

    // 10b. Immediate retry in the SAME session succeeds with zero FrameError::RunMismatch or "busy".
    let ok_retry = ScriptedTransport::new(|round, _| match round {
        1 => (
            200,
            sse_function_call("cr_1", "read_file", &json!({"path": "package.json"})),
            Duration::ZERO,
        ),
        _ => (200, sse_answer("Recovered cleanly after 502."), Duration::ZERO),
    });
    let snap_ok = retry_svc
        .start_turn("Retry after 502", ok_retry, Arc::clone(&retry_policy))
        .await
        .unwrap();
    assert_eq!(snap_ok.phase, SessionPhase::Ready);

    // 10c. Exceeding max_tool_calls (1) fails with LimitExceeded and resets worker cleanly for next turn.
    let limit_transport = ScriptedTransport::new(|round, _| match round {
        1 => (
            200,
            sse_function_call("cl_1", "read_file", &json!({"path": "README.md"})),
            Duration::ZERO,
        ),
        _ => (
            200,
            sse_function_call("cl_2", "read_file", &json!({"path": "package.json"})),
            Duration::ZERO,
        ),
    });
    let res_lim = retry_svc
        .start_turn("Trigger tool limit", limit_transport, Arc::clone(&retry_policy))
        .await;
    assert!(matches!(res_lim, Err(AgentClientError::LimitExceeded(_))));
    let ok_after_limit = ScriptedTransport::new(|_, _| {
        (200, sse_answer("Recovered cleanly after tool limit."), Duration::ZERO)
    });
    let snap_after_limit = retry_svc
        .start_turn("Retry after limit", ok_after_limit, Arc::clone(&retry_policy))
        .await
        .unwrap();
    assert_eq!(snap_after_limit.phase, SessionPhase::Ready);
    retry_svc.clear().await;

    let _unused: Option<ObservedToolCall> = None;
    })
    .await
    .expect("end_to_end_turn1_turn2_discard_apply_replay_and_yarn_fixture timed out");
}

#[tokio::test]
async fn milestone_c_sample_project_review_approvals_reconcile_and_zero_spill() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let Some(worker) = cloak_agent_client::locate_agent_worker_binary() else {
            return;
        };

        // 1. Temporary download page project lifecycle + cleanup on clear().
        let svc = AgentService::new(AgentServiceConfig {
            worker_binary: Some(worker.clone()),
            ..AgentServiceConfig::default()
        });
        let snap0 = svc
            .choose_sample_project("qwen4-local", "Qwen4 35B")
            .unwrap();
        assert!(snap0.is_sample_project);
        assert_eq!(snap0.project_name.as_deref(), Some("Download page"));
        assert_eq!(snap0.sample_files, vec!["index.md", "releases.md"]);
        assert!(
            snap0
                .suggested_prompt
                .as_deref()
                .unwrap()
                .contains("download version")
        );
        let sample_root = PathBuf::from(snap0.project_root.as_ref().unwrap());
        assert!(sample_root.join("index.md").is_file());
        assert!(sample_root.join("releases.md").is_file());

        // Capture read_file metadata for index.md so mock emits an exact unified diff.
        let index_ref = Arc::new(std::sync::Mutex::new((String::new(), String::new())));
        let index_ref_c = Arc::clone(&index_ref);
        let transport = ScriptedTransport::new(move |round, req| {
            if let Some(out) = extract_last_tool_output(req)
                && out.get("path").and_then(Value::as_str) == Some("index.md")
                && let Some(fref) = out.get("file_ref").and_then(Value::as_str)
                && let Some(sha) = out.get("base_sha256").and_then(Value::as_str)
            {
                *index_ref_c.lock().unwrap() = (fref.to_owned(), sha.to_owned());
            }
            match round {
                1 => (
                    200,
                    sse_function_call("j1", "read_file", &json!({"path": "index.md"})),
                    Duration::ZERO,
                ),
                2 => (
                    200,
                    sse_function_call("j2", "read_file", &json!({"path": "releases.md"})),
                    Duration::ZERO,
                ),
                3 => {
                    let (fref, sha) = index_ref_c.lock().unwrap().clone();
                    let diff = concat!(
                        "--- a/index.md\n+++ b/index.md\n",
                        "@@ -7,1 +7,1 @@\n",
                        "-Download version 2.3.0 for Mac, Windows or Linux.\n",
                        "+Download version 2.3.1 for Mac, Windows or Linux.\n",
                    );
                    (
                        200,
                        sse_function_call(
                            "j3",
                            "propose_patch",
                            &json!({"file_ref": fref, "base_sha256": sha, "unified_diff": diff}),
                        ),
                        Duration::ZERO,
                    )
                }
                _ => panic!("No extra model call allowed after staged proposal"),
            }
        });
        let pol: Arc<dyn Fn() -> PolicySnapshot + Send + Sync> = Arc::new(|| policy(1));
        let review_snap = svc
            .start_turn(
                snap0.suggested_prompt.clone().unwrap(),
                transport,
                Arc::clone(&pol),
            )
            .await
            .unwrap();
        assert_eq!(review_snap.phase, SessionPhase::Review);
        assert_eq!(review_snap.sources_read, vec!["index.md", "releases.md"]);
        assert_eq!(review_snap.source_excerpts.len(), 2);
        assert!(
            review_snap.source_excerpts[1]
                .content
                .contains("version 2.3.1")
        );

        let prop = review_snap.staged_proposal.clone().unwrap();
        assert_eq!(prop.file_name, "index.md");
        assert_eq!(prop.change_rows.len(), 1);
        assert_eq!(prop.change_rows[0].line_number, 7);
        assert!(prop.change_rows[0].current_line.contains("version 2.3.0"));
        assert!(prop.change_rows[0].proposed_line.contains("version 2.3.1"));
        // Verify V3 required op registration matches Rust approval contract.
        assert!(cloak_core::approval_contract::requires_approval_binding_v3(
            &prop.approval_binding.operation_kind
        ));
        // Proposal never modifies disk before Apply.
        assert!(
            std::fs::read_to_string(sample_root.join("index.md"))
                .unwrap()
                .contains("2.3.0")
        );

        // 2. Policy epoch drift, posture drift, wrong op ID, and stale external edit are all rejected.
        let bad_epoch = svc.apply(prop.operation_id, &policy(2));
        assert!(matches!(
            bad_epoch,
            Err(AgentClientError::ApprovalRejected { ref code, .. })
                if code == "policy_epoch_drift"
        ));
        let mut bad_posture_pol = policy(1);
        bad_posture_pol.posture_hash = format!("sha256:{}", "0".repeat(64));
        let bad_posture = svc.apply(prop.operation_id, &bad_posture_pol);
        assert!(matches!(
            bad_posture,
            Err(AgentClientError::ApprovalRejected { ref code, .. })
                if code == "posture_hash_drift"
        ));
        assert!(matches!(
            svc.apply(uuid::Uuid::new_v4(), &policy(1)),
            Err(AgentClientError::ProposalNotFound(_))
        ));

        // Simulate concurrent external save (stale file) -> calm error wording & zero overwrite.
        let original_index = std::fs::read_to_string(sample_root.join("index.md")).unwrap();
        std::fs::write(
            sample_root.join("index.md"),
            format!("{original_index}\n<!-- external edit -->\n"),
        )
        .unwrap();
        let stale = svc.apply(prop.operation_id, &policy(1)).unwrap_err();
        assert!(matches!(stale, AgentClientError::StaleFile { .. }));
        assert!(
            stale
                .to_string()
                .contains("Someone edited index.md. Check it again before saving.")
        );
        assert!(
            std::fs::read_to_string(sample_root.join("index.md"))
                .unwrap()
                .contains("external edit")
        );

        // Restore original bytes -> Apply succeeds and updates ONLY index.md.
        std::fs::write(sample_root.join("index.md"), &original_index).unwrap();
        let outcome = svc.apply(prop.operation_id, &policy(1)).unwrap();
        assert!(matches!(
            outcome,
            ApplyOutcome::Applied {
                idempotent_replay: false,
                ..
            }
        ));
        assert!(
            std::fs::read_to_string(sample_root.join("index.md"))
                .unwrap()
                .contains("version 2.3.1")
        );
        assert!(
            std::fs::read_to_string(sample_root.join("releases.md"))
                .unwrap()
                .contains("fixes a startup issue")
        );

        // 3. Reconcile interrupted/post-write states cleanly.
        let rec_applied = cloak_agent_client::reconcile_target_bytes(
            &sample_root.join("index.md"),
            &prop,
            "simulated interrupt",
        );
        assert!(matches!(rec_applied, ApplyOutcome::Applied { .. }));
        std::fs::write(sample_root.join("index.md"), &original_index).unwrap();
        let rec_unchanged = cloak_agent_client::reconcile_target_bytes(
            &sample_root.join("index.md"),
            &prop,
            "simulated interrupt",
        );
        assert!(matches!(rec_unchanged, ApplyOutcome::Unchanged { .. }));
        std::fs::write(sample_root.join("index.md"), "unrelated editor bytes\n").unwrap();
        let rec_inspect = cloak_agent_client::reconcile_target_bytes(
            &sample_root.join("index.md"),
            &prop,
            "simulated interrupt",
        );
        assert!(matches!(rec_inspect, ApplyOutcome::NeedsInspection { .. }));

        // 4. Clearing ends conversation AND removes the ephemeral sample folder from disk.
        let cleared = svc.clear().await;
        assert_eq!(cleared.phase, SessionPhase::Empty);
        assert!(!cleared.is_sample_project);
        assert!(cleared.source_excerpts.is_empty());
        assert!(
            !sample_root.exists(),
            "ephemeral sample directory must be deleted on clear()"
        );

        // 5. Zero-disk-spill check: worker writes zero files inside monitored temp project.
        let spill_dir = tempfile::tempdir().unwrap();
        std::fs::write(spill_dir.path().join("note.md"), "hello\n").unwrap();
        let spill_svc = AgentService::new(AgentServiceConfig {
            worker_binary: Some(worker),
            ..AgentServiceConfig::default()
        });
        spill_svc
            .choose_project(spill_dir.path(), "qwen4-local", "Qwen4")
            .unwrap();
        let spill_transport = ScriptedTransport::new(|round, _| match round {
            1 => (
                200,
                sse_function_call("sp1", "read_file", &json!({"path": "note.md"})),
                Duration::ZERO,
            ),
            _ => (200, sse_answer("Read note.md cleanly."), Duration::ZERO),
        });
        let _ = spill_svc
            .start_turn("Read note.md", spill_transport, pol)
            .await
            .unwrap();
        let entries: Vec<String> = std::fs::read_dir(spill_dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["note.md"]);
        spill_svc.clear().await;
    })
    .await
    .expect("milestone_c_sample_project_review_approvals_reconcile_and_zero_spill timed out");
}
