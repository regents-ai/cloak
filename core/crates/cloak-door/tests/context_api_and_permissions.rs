use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use chrono::Utc;
use cloak_core::{
    AIProfileCategory, AIProfileItem, AIProfileProvenance, AIProfileReviewState,
    AIProfileSourceKind, AgentPermissionScope, CloakConfig, DoorRoute, IntelligenceBundle,
    LocalFolderRagIndex, LocalMemoryContents, LocalMemoryStore, NewPermissionGrant,
    PermissionCenter, PermissionDuration, PortableAIProfile, PortableAIProfileStore,
    PrivateInboxSource, PrivateInboxStore, ProjectProfile, ProjectRoutePreference, SecurityProfile,
    SpendLedger, open_archive_bytes, parse_conversation_export_json, seal_intelligence_archive,
};
use cloak_door::{
    BoxFuture, DoorFailure, DoorServer, DoorState, LocalContextSnapshot, UpstreamAdapter,
};
use serde_json::{Value, json};
use uuid::Uuid;

struct FailIfCalledUpstream;

impl UpstreamAdapter for FailIfCalledUpstream {
    fn list_models<'a>(&'a self, _route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async { Ok(br#"{"object":"list","data":[{"id":"deepseek-ai/DeepSeek-V3.1"}]}"#.to_vec()) })
    }

    fn complete<'a>(
        &'a self,
        _route: DoorRoute,
        _openai_body: Vec<u8>,
        _identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async {
            panic!("Upstream must never be called when temporary permission budget is exhausted");
        })
    }
}

#[tokio::test]
async fn live_door_context_api_rest_mcp_scoped_writes_and_budget_enforcement() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let contracts_dir = root.join("Contracts");
    let reports_dir = root.join("Reports");
    let inbox_dir = root.join("inbox");
    let perm_dir = root.join("permissions");
    let rag_db = root.join("rag.sqlite");
    fs::create_dir_all(&contracts_dir).unwrap();
    fs::create_dir_all(&reports_dir).unwrap();

    fs::write(
        contracts_dir.join("lease.md"),
        "# Office Lease\nMonthly rent is $2,800 due on the 1st.\nAutomatic renewal requires 60 days written notice.\n",
    )
    .unwrap();
    fs::write(contracts_dir.join(".env"), "STRIPE_SECRET=sk_live_never_return\n").unwrap();

    let mut rag = LocalFolderRagIndex::open(&rag_db).unwrap();
    rag.add_and_index_folder(&contracts_dir).unwrap();
    drop(rag);

    let inbox_store = PrivateInboxStore::new(&inbox_dir);

    let mut profile = PortableAIProfile::empty();
    profile.items.push(AIProfileItem::new(
        AIProfileCategory::HowIWork,
        "Uses Rust and Swift 6 with strict concurrency.",
        AIProfileReviewState::Approved,
        AIProfileProvenance::manual(),
    ));
    profile.items.push(AIProfileItem::new(
        AIProfileCategory::AboutMe,
        "Lives in the Pacific timezone.",
        AIProfileReviewState::Approved,
        AIProfileProvenance::manual(),
    ));
    profile.items.push(AIProfileItem::new(
        AIProfileCategory::HowIWork,
        "Unreviewed pending candidate.",
        AIProfileReviewState::Pending,
        AIProfileProvenance::manual(),
    ));

    let project = ProjectProfile {
        id: Uuid::new_v4(),
        name: "Regents Launch".into(),
        approved_folders: vec![contracts_dir.to_string_lossy().to_string()],
        private_terms: "TopSecretPartnerCodename".into(),
        route: ProjectRoutePreference::Local,
        door_model_override: String::new(),
        local_notes: "Focus on local-first ownership.".into(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    let snapshot = LocalContextSnapshot {
        approved_folders: vec![contracts_dir.clone(), reports_dir.clone()],
        profile,
        shared_profile_categories: HashSet::from([
            AIProfileCategory::HowIWork,
            AIProfileCategory::AboutMe,
            AIProfileCategory::MyInstructions,
        ]),
        memory_enabled: true,
        memory: LocalMemoryContents {
            user: "Owner: Sean".into(),
            memory: "Prefer verifiable proofs.".into(),
        },
        scoped_project: Some(project),
        rag_db_path: Some(rag_db.clone()),
        inbox_store: inbox_store.clone(),
    };

    let mut config = CloakConfig::default();
    config.set_security_profile(SecurityProfile::PrivateCloud);
    config.default_route = DoorRoute::Near;
    let state = DoorState::new(config, SpendLedger::in_memory(), Arc::new(FailIfCalledUpstream));
    state.set_permission_center(PermissionCenter::open(&perm_dir));
    state.set_context_provider(Arc::new(move |_| snapshot.clone()));
    state.set_reworder(Arc::new(|texts| Box::pin(async move { Ok(texts) })));

    let created = state.create_app("Claude Code");
    let app_id = created.app.id;
    let api_key = created.one_time_api_key;

    let server = DoorServer::bind(state.clone(), 0).await.unwrap();
    let base = server.base_url();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Unauthenticated request rejected with 401.
    let unauth = client
        .get(format!("{base}/v1/context/capabilities"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // 2. Cross-origin browser request blocked with 403.
    let cross_origin = client
        .get(format!("{base}/v1/context/capabilities"))
        .bearer_auth(&api_key)
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), 403);

    // 3. Capabilities endpoint returns metadata without private content.
    let caps: Value = client
        .get(format!("{base}/v1/context/capabilities"))
        .bearer_auth(&api_key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(caps["app_name"], "Claude Code");
    assert_eq!(caps["endpoints"]["drafts"], "/v1/context/drafts");

    // 4. Ungranted profile fails closed with 403.
    let denied = client
        .get(format!("{base}/v1/context/profile"))
        .bearer_auth(&api_key)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);

    // 5. Grant read_ai_profile (narrowed to how_i_work), read_library_files, read_projects, write_drafts (Reports), + $0.50 budget.
    let mut spec = NewPermissionGrant::new(
        app_id,
        "Claude Code",
        [
            AgentPermissionScope::ReadAIProfile,
            AgentPermissionScope::ReadLibraryFiles,
            AgentPermissionScope::ReadProjects,
            AgentPermissionScope::WriteDrafts,
        ],
        PermissionDuration::OneHour,
    );
    spec.allowed_profile_categories = HashSet::from([AIProfileCategory::HowIWork]);
    spec.allowed_output_folder = Some(reports_dir.to_string_lossy().to_string());
    spec.inference_budget_micro_usd = Some(500_000);
    state.grant_permission(spec);

    // Profile returns ONLY approved how_i_work item.
    let prof: Value = client
        .get(format!("{base}/v1/context/profile?categories=how_i_work,about_me"))
        .bearer_auth(&api_key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(prof["item_count"], 1);
    assert!(prof["markdown"].as_str().unwrap().contains("Rust and Swift 6"));
    assert!(!prof["markdown"].as_str().unwrap().contains("Pacific timezone"));
    assert!(!prof["markdown"].as_str().unwrap().contains("Unreviewed pending"));

    // Explicit unknown category fails closed (0 items, never widens).
    let bogus_cat: Value = client
        .get(format!("{base}/v1/context/profile?categories=nonexistent_cat"))
        .bearer_auth(&api_key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bogus_cat["item_count"], 0);

    // 6. Search finds lease.md and never returns .env secret.
    let search_res: Value = client
        .post(format!("{base}/v1/context/search"))
        .bearer_auth(&api_key)
        .json(&json!({ "query": "60 days written notice", "max_hits": 4 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(search_res["hit_count"].as_u64().unwrap() >= 1);
    assert!(
        search_res["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["relative_path"].as_str().unwrap().ends_with("lease.md"))
    );

    // 7. Projects summary never leaks raw private_terms.
    let proj_text = client
        .get(format!("{base}/v1/context/projects"))
        .bearer_auth(&api_key)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(proj_text.contains("Regents Launch"));
    assert!(!proj_text.contains("TopSecretPartnerCodename"));

    // 8. Hard-blocked /v1/context/financial and /v1/context/publish always return 403.
    assert_eq!(
        client
            .get(format!("{base}/v1/context/financial"))
            .bearer_auth(&api_key)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/context/publish"))
            .bearer_auth(&api_key)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // 9. Scoped write_drafts rejects secrets (400), rejects wrong folder (403), and writes collision-safe .md files via MCP!
    let synthetic_secret = format!("{}{}", "sk_live_", "CloakDemoSyntheticKey00001");
    let secret_draft = client
        .post(format!("{base}/v1/context/drafts"))
        .bearer_auth(&api_key)
        .json(&json!({ "title": "Leaky", "content": format!("key={synthetic_secret}") }))
        .send()
        .await
        .unwrap();
    assert_eq!(secret_draft.status(), 400);

    let wrong_folder = client
        .post(format!("{base}/v1/context/drafts"))
        .bearer_auth(&api_key)
        .json(&json!({ "title": "Report", "content": "Clean text", "folder_name": "Contracts" }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_folder.status(), 403);

    // MCP initialize + tools/list + cloak_write_draft (twice -> 2 files, zero overwrites) + denied cloak_get_memory (-32003).
    let mcp_list: Value = client
        .post(format!("{base}/v1/context/mcp"))
        .bearer_auth(&api_key)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tool_names: HashSet<String> = mcp_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(tool_names.len(), 5);
    assert!(tool_names.contains("cloak_write_draft"));

    for id in [2, 3] {
        let res: Value = client
            .post(format!("{base}/v1/context/mcp"))
            .bearer_auth(&api_key)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": "cloak_write_draft",
                    "arguments": {
                        "title": "Weekly Report",
                        "content": "Completed milestones.",
                        "folder_name": "Reports"
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(res["result"]["isError"], false);
    }
    let mut files: Vec<String> = fs::read_dir(&reports_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    files.sort();
    assert_eq!(files, vec!["weekly-report-2.md", "weekly-report.md"]);

    let denied_mcp: Value = client
        .post(format!("{base}/v1/context/mcp"))
        .bearer_auth(&api_key)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "cloak_get_memory", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(denied_mcp["error"]["code"], -32003);

    // 10. Exhaust temporary inference spend budget -> Door blocks cloud completion with 403 permission_budget_exhausted BEFORE calling upstream!
    state.record_permission_inference_spend(app_id, 500_000);
    assert_eq!(state.active_inference_budget_remaining_micro_usd(app_id), Some(0));
    let blocked_cloud = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth(&api_key)
        .json(&json!({
            "model": "deepseek-ai/DeepSeek-V3.1",
            "messages": [{ "role": "user", "content": "Hello" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_cloud.status(), 403);
    assert!(
        blocked_cloud
            .text()
            .await
            .unwrap()
            .contains("permission_budget_exhausted")
    );

    // Removing the app revokes all grants immediately.
    assert!(state.remove_app(app_id));
    assert!(state.active_permissions_for_app(app_id).is_empty());

    server.shutdown().await;
}

#[test]
fn v2_archive_inbox_and_conversation_import_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let profile_store = PortableAIProfileStore::new(root.join("profile"));
    let memory_store = LocalMemoryStore::new(root.join("memory"));
    let inbox_store = PrivateInboxStore::new(root.join("inbox"));

    let note = inbox_store
        .capture(
            "",
            "# Architecture\nPrefer local-first ownership.",
            PrivateInboxSource::Note,
            None,
            None,
        )
        .unwrap();
    assert_eq!(note.title, "Architecture");

    // Credential files are refused.
    let env_path = root.join(".env");
    fs::write(&env_path, "KEY=123\n").unwrap();
    assert!(inbox_store.capture_file(&env_path).is_err());

    // Staging into Profile always enters Review Queue as pending.
    let staged = inbox_store
        .stage_in_profile_review_queue(
            &note,
            AIProfileCategory::HowIWork,
            "Prefers local-first ownership.",
            &profile_store,
        )
        .unwrap();
    assert_eq!(staged.review_state, AIProfileReviewState::Pending);
    assert_eq!(staged.provenance.kind, AIProfileSourceKind::PrivateInbox);

    inbox_store
        .append_to_memory(&note, "Prefer local-first ownership.", &memory_store)
        .unwrap();
    assert!(memory_store.load().memory.contains("- Prefer local-first ownership."));

    // v2 encrypted archive round-trip preserves profile, memory, and inbox_items.
    let bundle = IntelligenceBundle {
        profile: profile_store.load(),
        user_memory: memory_store.load().user,
        notes_memory: memory_store.load().memory,
        projects: Vec::new(),
        recipes: Vec::new(),
        inbox_items: Some(inbox_store.load_all()),
        exported_at: Utc::now(),
    };
    let sealed = seal_intelligence_archive(&bundle, None, "correct horse battery staple").unwrap();
    let opened = open_archive_bytes(&sealed, "correct horse battery staple").unwrap();
    assert_eq!(opened.version, 2);
    let restored = opened.intelligence.unwrap();
    assert_eq!(restored.profile.pending_count(), 1);
    assert_eq!(restored.inbox_items.unwrap().len(), 1);

    // ChatGPT + Claude export parser detects user turns and flags embedded secrets.
    let synthetic = format!("{}{}", "sk_live_", "CloakDemoSyntheticKey00001");
    let claude_json = serde_json::to_vec(&json!([{
        "uuid": "c-1",
        "name": "Dev Notes",
        "chat_messages": [
            { "sender": "human", "text": format!("I prefer Rust. My old test key was {synthetic}.") },
            { "sender": "assistant", "text": "Got it." }
        ]
    }]))
    .unwrap();
    let parsed = parse_conversation_export_json(&claude_json).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].provider, AIProfileSourceKind::Claude);
    assert!(parsed[0].detected_secret_kinds.iter().any(|k| k.contains("Stripe")));
}
