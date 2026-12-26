//! Contract, state-machine, Tor-bridge lifetime, and disclosure firewall tests
//! for `cloak_core::imd` PR 1–2A (external integration test suite, 0 prod LOC).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{TimeZone, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

#[cfg(unix)]
use cloak_core::imd::client::ReqwestImdTransport;
use cloak_core::imd::client::{
    BoxFuture, ImdClientError, ImdHttpTransport, ImdNetworkPolicy, ImdRawResponse, fetch_imd_route,
    parse_clamped_retry_after, quarantine_deliverable_bytes,
};
use cloak_core::imd::mcp::{ImdMcpContext, dispatch_imd_mcp_tool, imd_mcp_tool_definitions};
use cloak_core::imd::models::{
    DeliveryTrack, ImdCapabilityMatrix, ImdRoute, MAX_RESPONSE_BODY_BYTES, WorkerState,
    parse_imd_lookup,
};
use cloak_core::imd::{ImdController, ImdPolicyInput};
use cloak_core::security_profile::SecurityProfile;

type OnGetHook = Box<dyn Fn(&str) + Send + Sync>;

struct MockTransport {
    responses: HashMap<String, ImdRawResponse>,
    on_get: Option<OnGetHook>,
}

impl MockTransport {
    fn from_json(entries: Vec<(&str, u16, Value)>) -> Self {
        let mut responses = HashMap::new();
        for (path, status, body) in entries {
            responses.insert(
                path.to_string(),
                ImdRawResponse {
                    status,
                    retry_after: None,
                    body: serde_json::to_vec(&body).unwrap(),
                },
            );
        }
        Self {
            responses,
            on_get: None,
        }
    }
}

impl ImdHttpTransport for MockTransport {
    fn get<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<ImdRawResponse, ImdClientError>> {
        if let Some(cb) = &self.on_get {
            cb(path);
        }
        let resp = self.responses.get(path).cloned();
        Box::pin(async move { resp.ok_or(ImdClientError::NotFound) })
    }
}

fn allowed_policy() -> ImdNetworkPolicy {
    ImdNetworkPolicy {
        profile: SecurityProfile::PrivateCloud,
        offline: false,
        via_tor: true,
        tor_ready: true,
    }
}

#[test]
fn lookup_parser_handles_trailing_slash_cross_tab_and_rejects_queries() {
    let job_id = Uuid::parse_str("9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f").unwrap();
    assert_eq!(
        parse_imd_lookup("https://explorer.imd.fun/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f/"),
        Some(ImdRoute::Job(job_id))
    );
    assert_eq!(
        parse_imd_lookup("https://explorer.imd.fun/goals/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f/"),
        Some(ImdRoute::Goal(job_id))
    );
    assert_eq!(
        parse_imd_lookup(
            "https://explorer.imd.fun/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f?foo=bar"
        ),
        None
    );
    assert_eq!(
        parse_imd_lookup("https://evil.example/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f"),
        None
    );
    assert_eq!(
        parse_imd_lookup("0X4E0FA57BDE726079356537E2F34D671E9F41ADBC"),
        Some(ImdRoute::Wallet(
            "0x4e0fa57bde726079356537e2f34d671e9f41adbc".into()
        ))
    );
    assert_eq!(
        parse_imd_lookup("#18446744073709551615"),
        Some(ImdRoute::Worker(u64::MAX))
    );
    assert_eq!(parse_imd_lookup(&"a".repeat(300)), None);
}

#[test]
fn retry_after_clamps_seconds_and_http_dates_to_1_through_900() {
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 0, 0).unwrap();
    assert_eq!(parse_clamped_retry_after(Some("0"), now).0, 1);
    assert_eq!(parse_clamped_retry_after(Some("999999999"), now).0, 900);
    assert_eq!(parse_clamped_retry_after(Some("45"), now).0, 45);
    assert_eq!(
        parse_clamped_retry_after(Some("Sun, 13 Dec 2026 17:02:00 GMT"), now).0,
        120
    );
    assert_eq!(
        parse_clamped_retry_after(Some("Sun, 13 Dec 2026 16:00:00 GMT"), now).0,
        1
    );
    assert_eq!(parse_clamped_retry_after(Some("garbage"), now).0, 60);
}

#[test]
fn capability_matrix_and_delivery_track_enforce_honest_fail_closed_semantics() {
    let caps = ImdCapabilityMatrix::evaluate(
        SecurityProfile::LocalOnly,
        false,
        true,
        false,
        Some(1),
        &[
            ("job.open".into(), "job-1".into()),
            ("job.continue".into(), "job-1".into()),
            ("goal.start".into(), "goal-start-1".into()),
            ("wallet.drain".into(), "evil-99".into()),
        ],
    );
    assert!(!caps.public_reads_allowed);
    assert!(caps.blocked_reason.is_some());
    assert_eq!(caps.unknown_server_actions, vec!["wallet.drain@evil-99"]);

    let failed = DeliveryTrack::from_raw(
        Some(true),
        Some("2026-12-13T17:00:00Z"),
        Some("  webhook 502  "),
    );
    assert_eq!(failed.label(), "Delivery failed");
    let blank_fail = DeliveryTrack::from_raw(Some(true), Some("2026-12-13T17:00:00Z"), Some("   "));
    assert_eq!(blank_fail.label(), "Delivery reported");
    let epoch_zero = DeliveryTrack::from_raw(Some(true), Some("1970-01-01T00:00:00Z"), None);
    assert_eq!(epoch_zero, DeliveryTrack::Requested);
}

#[tokio::test]
async fn job_fetch_handles_nullable_file_hash_phase_mismatch_and_chat_draft_hygiene() {
    let job_id = Uuid::parse_str("9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 30, 0).unwrap();

    let transport = MockTransport::from_json(vec![
        (
            "/version",
            200,
            json!({"protocolVersion": 1, "commit": "6c47636f1848"}),
        ),
        (
            "/requests/capabilities",
            200,
            json!({"actions": [
                {"action":"job.open","version":"job-1"},
                {"action":"job.continue","version":"job-1"},
                {"action":"goal.start","version":"goal-start-1"}
            ]}),
        ),
        (
            "/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f",
            200,
            json!({
                "id": "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f",
                "state": "completed",
                "objective": "SECRET_OBJECTIVE_TEXT [link](https://evil.example)",
                "updatedAt": "2026-12-13T17:20:00Z",
                "nodes": [{"key": "step-1", "state": "accepted", "verdict": {"status": "accepted", "evaluation": "structural"}, "seat": {"tokenId": "17"}}]
            }),
        ),
        (
            "/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f/result",
            200,
            json!({
                "jobId": "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f",
                "state": "completed",
                "complete": true,
                "files": [{"name": "report.md", "bytes": 1284, "hash": null}],
                "delivery": {"requested": true, "deliveredAt": "2026-12-13T17:21:00Z", "failure": null}
            }),
        ),
        (
            "/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f/records",
            200,
            json!({"records": [{"chainId": 1, "status": "confirmed", "txHash": null}]}),
        ),
    ]);
    let res = fetch_imd_route(
        &transport,
        &ImdRoute::Job(job_id),
        &allowed_policy(),
        allowed_policy,
        now,
    )
    .await
    .unwrap();
    assert!(!res.page.phase_mismatch);
    let files_sec = res
        .page
        .sections
        .iter()
        .find(|s| s.collapsible)
        .expect("files section");
    assert_eq!(files_sec.rows.len(), 1);
    assert_eq!(files_sec.rows[0].title, "report.md");
    assert_eq!(files_sec.rows[0].copy_value, None);
    assert!(res.page.summary.contains("Delivery reported"));

    let draft = res
        .page
        .safe_chat_draft(&ImdRoute::Job(job_id), &res.as_of, false, None);
    assert!(!draft.contains("SECRET_OBJECTIVE_TEXT"));
    assert!(!draft.contains("9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f"));
    assert!(!draft.contains("report.md"));

    // Phase mismatch surfaced explicitly (SM-14)
    let mismatch_transport = MockTransport::from_json(vec![
        ("/version", 200, json!({"protocolVersion": 1})),
        (
            "/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f",
            200,
            json!({"id": "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f", "state": "completed", "objective": "Obj", "updatedAt": "2026-12-13T17:20:00Z", "nodes": []}),
        ),
        (
            "/jobs/9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f/result",
            200,
            json!({"jobId": "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f", "state": "executing", "complete": false, "files": []}),
        ),
    ]);
    let res2 = fetch_imd_route(
        &mismatch_transport,
        &ImdRoute::Job(job_id),
        &allowed_policy(),
        allowed_policy,
        now,
    )
    .await
    .unwrap();
    assert!(res2.page.phase_mismatch);
}

#[tokio::test]
async fn worker_states_mid_flight_policy_abort_and_bounds() {
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 17, 30, 0).unwrap();

    // 1. Worker Draining ("Finishing current work") when running > 0 and pausedByOwnerAt valid (SM-10)
    let transport = MockTransport::from_json(vec![
        ("/version", 200, json!({"protocolVersion": 1})),
        (
            "/seats/17?work=8&reviews=0&collaborators=0",
            200,
            json!({"tokenId": "17", "agentId": "agent-17", "accepted": 10, "pending": 1, "failed": 0, "rejected": 0, "work": []}),
        ),
        (
            "/seats/17/standing",
            200,
            json!({
                "tokenId": "17", "at": "2026-12-13T17:29:00Z",
                "enrollment": {"tokenId": "17", "status": "active"},
                "contract": {"qualifies": true},
                "presence": {"connected": true, "stale": false, "acceptingWork": false, "daemonVersion": "0.1.51"},
                "standing": {"working": 0, "pausedByOwnerAt": "2026-12-13T17:25:00Z", "running": [{"jobId": "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f", "objective": "Active job"}]}
            }),
        ),
    ]);
    let policy_in = ImdPolicyInput {
        security_profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        via_tor: true,
        tor_socks_proxy: Some("/tmp/tor.sock".into()),
    };
    let tmp = tempfile::tempdir().unwrap();
    let reply = ImdController::inspect_with_transport(
        tmp.path(),
        &ImdRoute::Worker(17),
        &policy_in,
        &transport,
        allowed_policy,
        Some("req-worker-17"),
    )
    .await
    .unwrap();
    assert_eq!(reply.page.worker_state, Some(WorkerState::Draining));
    assert!(
        reply
            .page
            .summary
            .starts_with("Finishing current work · 1 running")
    );

    // Under LocalOnly / Offline, inspect_or_cached serves cached snapshot with ZERO outbound network
    let offline_policy = ImdPolicyInput {
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        via_tor: true,
        tor_socks_proxy: None,
    };
    let cached =
        ImdController::inspect_or_cached(tmp.path(), &ImdRoute::Worker(17), &offline_policy, None)
            .await
            .unwrap();
    assert!(cached.from_cache);
    assert_eq!(cached.summary, reply.summary);

    // 2. Outdated worker version (0.1.40 < 0.1.51) detected explicitly
    let outdated = MockTransport::from_json(vec![
        ("/version", 200, json!({"protocolVersion": 1})),
        (
            "/seats/18?work=8&reviews=0&collaborators=0",
            200,
            json!({"tokenId": "18", "accepted": 0, "pending": 0, "failed": 0, "rejected": 0, "work": []}),
        ),
        (
            "/seats/18/standing",
            200,
            json!({
                "tokenId": "18", "at": "2026-12-13T17:29:00Z",
                "enrollment": {"tokenId": "18", "status": "active"},
                "contract": {"qualifies": true},
                "presence": {"connected": true, "stale": false, "acceptingWork": true, "daemonVersion": "0.1.40"},
                "standing": {"working": 0, "pausedByOwnerAt": "   ", "running": []}
            }),
        ),
    ]);
    let out = fetch_imd_route(
        &outdated,
        &ImdRoute::Worker(18),
        &allowed_policy(),
        allowed_policy,
        now,
    )
    .await
    .unwrap();
    assert_eq!(out.page.worker_state, Some(WorkerState::Outdated));

    // 3. Mid-flight policy flip aborts before secondary GET (SM-4)
    let flipped = Arc::new(Mutex::new(false));
    let flipped_cb = Arc::clone(&flipped);
    let mut flip_transport = MockTransport::from_json(vec![
        ("/version", 200, json!({"protocolVersion": 1})),
        (
            "/swarm",
            200,
            json!({"at": 1797183000000i64, "health": {"reachable": true, "agentsOnline": 1, "workingNow": 0}, "seats": {}}),
        ),
    ]);
    flip_transport.on_get = Some(Box::new(move |path| {
        if path == "/version" {
            *flipped_cb.lock().unwrap() = true;
        }
    }));
    let flipped_live = Arc::clone(&flipped);
    let err = fetch_imd_route(
        &flip_transport,
        &ImdRoute::Workers,
        &allowed_policy(),
        move || {
            let mut p = allowed_policy();
            if *flipped_live.lock().unwrap() {
                p.offline = true;
            }
            p
        },
        now,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ImdClientError::PolicyChanged));

    // 4. Reject swarm.at <= 0, impossible Goal counters, and >4 MiB bodies (SM-5, SM-12)
    let bad_swarm = MockTransport::from_json(vec![
        ("/version", 200, json!({"protocolVersion": 1})),
        (
            "/swarm",
            200,
            json!({"at": 0, "health": {"reachable": true, "agentsOnline": 1, "workingNow": 0}, "seats": {}}),
        ),
    ]);
    assert!(matches!(
        fetch_imd_route(
            &bad_swarm,
            &ImdRoute::Workers,
            &allowed_policy(),
            allowed_policy,
            now
        )
        .await,
        Err(ImdClientError::Incompatible(_))
    ));

    let goal_id = Uuid::new_v4();
    let bad_goal = MockTransport::from_json(vec![
        ("/version", 200, json!({"protocolVersion": 1})),
        (
            &format!("/goals/{}", goal_id.hyphenated()),
            200,
            json!({"jobId": goal_id.hyphenated().to_string(), "objective": "G", "state": "running", "items": {"total": 2, "accepted": 5, "running": 0, "failed": 0, "waiting": 0}}),
        ),
    ]);
    assert!(matches!(
        fetch_imd_route(
            &bad_goal,
            &ImdRoute::Goal(goal_id),
            &allowed_policy(),
            allowed_policy,
            now
        )
        .await,
        Err(ImdClientError::Incompatible(_))
    ));

    let mut huge_map = HashMap::new();
    huge_map.insert(
        "/version".into(),
        ImdRawResponse {
            status: 200,
            retry_after: None,
            body: vec![b' '; MAX_RESPONSE_BODY_BYTES + 1],
        },
    );
    let huge_transport = MockTransport {
        responses: huge_map,
        on_get: None,
    };
    assert!(matches!(
        fetch_imd_route(
            &huge_transport,
            &ImdRoute::Workers,
            &allowed_policy(),
            allowed_policy,
            now
        )
        .await,
        Err(ImdClientError::Incompatible(_))
    ));
}

#[test]
fn watchlist_and_disclosure_firewall_corpus_scope_work_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let list = ImdController::add_watch_target(
        tmp.path(),
        "0x4e0fa57bde726079356537e2f34d671e9f41adbc",
        Some("Treasury"),
    )
    .unwrap();
    assert_eq!(list.len(), 1);
    let list2 = ImdController::add_watch_target(tmp.path(), "#17", None).unwrap();
    assert_eq!(list2.len(), 2);
    let list3 = ImdController::remove_watch_target(tmp.path(), "seat", "17").unwrap();
    assert_eq!(list3.len(), 1);

    // Honest disclosure scope notice distinguishes empty vs populated private corpus (Watchdog P1 #3a)
    let no_corpus = ImdController::check_draft_disclosure(
        "report",
        "Summarize public Ethereum EIP metrics.",
        None,
        &[],
        &[],
    )
    .unwrap();
    assert!(no_corpus.disclosure_scan.passed);
    assert!(
        no_corpus
            .boundary_notice
            .contains("no local notes/library corpus matched")
    );

    let with_corpus = ImdController::check_draft_disclosure(
        "report",
        "Summarize public Ethereum EIP metrics.",
        None,
        &[],
        &[(
            "USER.md".into(),
            "Completely unrelated private personal note text here.".into(),
        )],
    )
    .unwrap();
    assert!(with_corpus.disclosure_scan.passed);
    assert!(
        with_corpus
            .boundary_notice
            .contains("1 local private document")
    );

    // Private corpus 8-word shingle overlap & private terms block leaks
    let blocked = ImdController::check_draft_disclosure(
        "report",
        "Analyze confidential northwind treasury acquisition milestone roadmap schedule next quarter.",
        None,
        &["ProjectOrionSecret".into()],
        &[("USER.md".into(), "Confidential northwind treasury acquisition milestone roadmap schedule next quarter plan.".into())],
    )
    .unwrap();
    assert!(!blocked.disclosure_scan.passed);
}

#[tokio::test]
async fn quarantine_dotfile_stripping_and_mcp_offline_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let job_id = Uuid::new_v4();

    // Watchdog P1 #3c: strip leading dots so `.env` / `...` never write hidden dotfiles
    let dot_env =
        quarantine_deliverable_bytes(tmp.path(), job_id, ".env", b"SAFE=1", None).unwrap();
    assert_eq!(
        dot_env
            .quarantined_path
            .file_name()
            .and_then(|s| s.to_str()),
        Some("env")
    );
    let dots_only =
        quarantine_deliverable_bytes(tmp.path(), job_id, "...", b"SAFE=1", None).unwrap();
    assert_eq!(
        dots_only
            .quarantined_path
            .file_name()
            .and_then(|s| s.to_str()),
        Some("artifact.bin")
    );
    let elf =
        quarantine_deliverable_bytes(tmp.path(), job_id, "../evil.sh", b"\x7fELF\x02\x01", None)
            .unwrap();
    assert!(elf.safety.flagged && elf.preview_text.is_none());

    // MCP tool catalog exposes strictly the 8 read/draft/propose/reconcile tools (zero sign/pay/pause),
    // and `cloak_imd_reconcile_order` stays strictly local-only (forbidden over Remote MCP Bridge).
    let defs = imd_mcp_tool_definitions();
    let names: Vec<&str> = defs
        .iter()
        .filter_map(|v| v.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(names.len(), 8);
    assert!(names.contains(&"cloak_imd_propose_request"));
    assert!(names.contains(&"cloak_imd_reconcile_order"));
    assert!(
        !names
            .iter()
            .any(|n| n.contains("sign") || n.contains("pay") || n.contains("pause"))
    );
    assert!(!cloak_core::REMOTE_MCP_IMD_READ_TOOLS.contains(&"cloak_imd_reconcile_order"));
    assert!(
        cloak_core::validate_remote_domain_mcp_call(
            "cloak_imd_reconcile_order",
            false,
            Some(SecurityProfile::PrivateCloud),
            false,
        )
        .is_ok()
    );
    let remote_err = cloak_core::validate_remote_domain_mcp_call(
        "cloak_imd_reconcile_order",
        true,
        Some(SecurityProfile::PrivateCloud),
        false,
    )
    .unwrap_err();
    assert_eq!(remote_err.0, 403);
    assert_eq!(remote_err.1, "remote_mcp_tool_forbidden");

    // Watchdog P1 #3b: MCP offline flag fails closed with zero network when uncached
    let offline_ctx = ImdMcpContext {
        data_dir: tmp.path(),
        security_profile: SecurityProfile::PrivateCloud,
        offline: true,
        via_tor: true,
        tor_proxy: Some("/tmp/unused.sock"),
        private_terms: &[],
        private_corpus: &[],
    };
    let err = dispatch_imd_mcp_tool("cloak_imd_list_workers", &json!({}), &offline_ctx)
        .await
        .unwrap_err();
    assert_eq!(err.1, "imd_blocked");
}

/// Regression test for Watchdog P0: `ReqwestImdTransport` must retain its
/// `TorSocksResolver` so the macOS/Linux `UnixTorBridge` stays alive across
/// sequential sub-requests instead of shutting down when `new()` returns.
#[cfg(unix)]
#[tokio::test]
async fn reqwest_imd_transport_keeps_unix_tor_bridge_alive_across_sequential_requests() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpStream, UnixListener};

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("tor-socks.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        for expected in ["subreq-1", "subreq-2"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; expected.len()];
            stream.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, expected.as_bytes());
            stream.write_all(b"ok").await.unwrap();
        }
    });

    let transport =
        ReqwestImdTransport::new(true, Some(sock_path.to_string_lossy().into_owned())).unwrap();
    let proxy_url = transport
        .active_tor_proxy_url()
        .expect("active unix bridge URL");
    let addr = proxy_url
        .strip_prefix("socks5h://")
        .expect("socks5h loopback bridge URL")
        .to_string();

    for payload in ["subreq-1", "subreq-2"] {
        let mut tcp = TcpStream::connect(&addr).await.unwrap();
        tcp.write_all(payload.as_bytes()).await.unwrap();
        let mut reply = [0u8; 2];
        tcp.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"ok");
    }
    server.await.unwrap();
    drop(transport);
}

#[tokio::test]
async fn batch_watchlist_and_action_graph_cover_account_funding_and_nft_states() {
    use cloak_core::imd::eip712::IMD_CANONICAL_PAY_TO;
    use cloak_core::imd::journal::{ImdOperationJournal, ImdTokenSpendPolicy};
    use cloak_core::imd::wallet::ImdWalletCustody;
    use cloak_core::storage::SecretStore;

    let tmp = tempfile::tempdir().unwrap();
    let online_policy = ImdPolicyInput {
        security_profile: SecurityProfile::PrivateCloud,
        offline_session_enforced: false,
        via_tor: false,
        tor_socks_proxy: None,
    };

    // 1. Fresh state: no wallet, no watched targets -> watch & checkout are needsSetup, drafting is ready
    let g0 = ImdController::build_action_graph(tmp.path(), &online_policy);
    assert!(!g0.local_wallet_configured && !g0.wallet_corrupted && !g0.spend_policy_configured);
    assert_eq!(g0.watched_wallets_count, 0);
    assert_eq!(g0.watched_seats_count, 0);
    assert_eq!(
        g0.actions
            .iter()
            .find(|a| a.action == "watch_portfolio")
            .unwrap()
            .status,
        "needsSetup"
    );
    assert_eq!(
        g0.actions
            .iter()
            .find(|a| a.action == "draft_and_propose_request")
            .unwrap()
            .status,
        "ready"
    );
    assert_eq!(
        g0.actions
            .iter()
            .find(|a| a.action == "human_paid_checkout")
            .unwrap()
            .status,
        "needsSetup"
    );

    // 2. Batch watchlist accepts mixed 0x external wallet + multiple Seat NFT IDs, rejects bad batches atomically
    let ext = "0x1111111111111111111111111111111111111111";
    assert!(
        ImdController::add_watch_target(tmp.path(), &format!("{ext}, #17, bad-token"), None)
            .is_err()
    );
    assert!(ImdController::load_watchlist(tmp.path()).is_empty());
    let list = ImdController::add_watch_target(
        tmp.path(),
        &format!("{ext}, #17, 42, #17"),
        Some("Cold Ledger Portfolio"),
    )
    .unwrap();
    assert_eq!(list.len(), 3);

    // 3. Create dedicated local requester wallet without spend policy -> still needsSetup for caps
    let store = SecretStore::new(tmp.path());
    let ws = ImdWalletCustody::create_dedicated_wallet(tmp.path(), &store).unwrap();
    let addr = ws.address.clone().unwrap();
    let g1 = ImdController::build_action_graph(tmp.path(), &online_policy);
    assert!(g1.local_wallet_configured && !g1.spend_policy_configured);
    assert_eq!(g1.watched_wallets_count, 1);
    assert_eq!(g1.watched_seats_count, 2);
    assert_eq!(
        g1.actions
            .iter()
            .find(|a| a.action == "human_paid_checkout")
            .unwrap()
            .status,
        "needsSetup"
    );

    // 4. Configure verified IMD treasury + caps -> checkout ready, MCP status exposes actionGraph cleanly
    // without leaking the local wallet address over Remote MCP.
    let spend_pol = ImdTokenSpendPolicy::with_mainnet_imd_caps(
        IMD_CANONICAL_PAY_TO,
        "5000000000000000000",
        "25000000000000000000",
    )
    .unwrap();
    ImdOperationJournal::set_policy(tmp.path(), spend_pol).unwrap();
    let ctx = ImdMcpContext {
        data_dir: tmp.path(),
        security_profile: SecurityProfile::PrivateCloud,
        offline: false,
        via_tor: false,
        tor_proxy: None,
        private_terms: &[],
        private_corpus: &[],
    };
    let status = dispatch_imd_mcp_tool("cloak_imd_status", &json!({}), &ctx)
        .await
        .unwrap();
    let status_text = serde_json::to_string(&status).unwrap();
    assert!(!status_text.to_lowercase().contains(&addr.to_lowercase()));
    assert_eq!(status["watchedWalletsCount"].as_u64(), Some(1));
    assert_eq!(status["watchedSeatsCount"].as_u64(), Some(2));
    assert_eq!(
        status["actionGraph"]["localWalletConfigured"].as_bool(),
        Some(true)
    );
    assert_eq!(
        status["actionGraph"]["spendPolicyConfigured"].as_bool(),
        Some(true)
    );

    // 5. cloak_imd_get_worker accepts public 0x wallet address (routes to Wallet, not invalid_seat_id)
    let offline_ctx = ImdMcpContext {
        offline: true,
        ..ctx
    };
    let wallet_err = dispatch_imd_mcp_tool(
        "cloak_imd_get_worker",
        &json!({"seatId": ext}),
        &offline_ctx,
    )
    .await
    .unwrap_err();
    assert_eq!(wallet_err.1, "imd_blocked");

    // 6. Corrupted wallet.seal surfaces wallet_corrupted = true & blocks checkout instead of faking NotCreated
    std::fs::write(
        ImdWalletCustody::wallet_seal_path(tmp.path()),
        b"corrupt-bytes",
    )
    .unwrap();
    let g_corrupt = ImdController::build_action_graph(tmp.path(), &online_policy);
    assert!(g_corrupt.wallet_corrupted);
    assert_eq!(
        g_corrupt
            .actions
            .iter()
            .find(|a| a.action == "human_paid_checkout")
            .unwrap()
            .status,
        "blocked"
    );
}
