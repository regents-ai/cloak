use serde_json::json;

#[test]
fn tacit_review_tool_is_advertised_in_local_capabilities() {
    let caps = cloak_door::context_api::capabilities_json();
    let tools = caps["mcpTools"].as_array().unwrap();
    for name in [
        "cloak_tacit_review",
        "cloak_tacit_check_pay",
        "cloak_tacit_draft_pay",
        "cloak_tacit_registry",
        "cloak_starfish_propose_tx",
        "cloak_starfish_verify_archive",
        "cloak_tacit_journal_status",
    ] {
        let present = tools.iter().any(|v| v == &json!(name));
        assert!(present, "local capabilities must advertise {name}");
        assert!(
            !cloak_core::is_remote_mcp_safe_tool(name),
            "Remote MCP Bridge must never expose {name}"
        );
    }
}

#[tokio::test]
async fn tacit_mcp_tools_enforce_scope_remote_lease_and_actionable_errors() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use axum::body::to_bytes;
    use chrono::Utc;
    use cloak_core::{
        AiProfileCategory, AiProfileEntry, ContextPermissionScope, PermissionCenter,
        PermissionCheckOutcome, PermissionDuration, PrivateInboxSource, PrivateInboxStore,
        ProjectProfile, SecurityProfile,
    };
    use cloak_door::context_api::{
        ContextBackend, ContextDraftRequest, ContextDraftResult, ContextMemorySnapshot,
        ContextPermissionDecision, ContextSearchHit, handle_mcp_jsonrpc, handle_mcp_jsonrpc_scoped,
    };
    use cloak_door::error::DoorFailure;
    use cloak_door::server::BoxFuture;
    use serde_json::Value;
    use tempfile::tempdir;
    use uuid::Uuid;

    struct TacitTestBackend {
        dir: PathBuf,
        allow: bool,
    }

    impl ContextBackend for TacitTestBackend {
        fn granted_scopes(&self, app: Uuid) -> Option<Vec<ContextPermissionScope>> {
            PermissionCenter::open(&self.dir).granted_scopes(app, Utc::now())
        }
        fn check_permission(
            &self,
            app: Uuid,
            name: &str,
            scope: ContextPermissionScope,
        ) -> PermissionCheckOutcome {
            PermissionCenter::open(&self.dir).check_and_consume(app, name, scope, Utc::now())
        }
        fn prompt_user<'a>(
            &'a self,
            _: Uuid,
            _: &'a str,
            _: ContextPermissionScope,
            _: &'a str,
        ) -> BoxFuture<'a, ContextPermissionDecision> {
            let allow = self.allow;
            Box::pin(async move {
                ContextPermissionDecision {
                    allowed: allow,
                    duration: None,
                    allowed_profile_categories: vec![],
                }
            })
        }
        fn record_grant_and_consume(
            &self,
            _: Uuid,
            _: &str,
            _: ContextPermissionScope,
            _: &ContextPermissionDecision,
        ) -> Result<Vec<AiProfileCategory>, String> {
            Ok(vec![])
        }
        fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
        fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> {
            vec![]
        }
        fn read_memory(&self) -> ContextMemorySnapshot {
            ContextMemorySnapshot {
                user_md: String::new(),
                memory_md: String::new(),
            }
        }
        fn read_projects(&self) -> Vec<ProjectProfile> {
            vec![]
        }
        fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> {
            vec![]
        }
        fn write_draft(
            &self,
            _: Uuid,
            _: &str,
            request: &ContextDraftRequest,
            folder: Option<&str>,
        ) -> Result<ContextDraftResult, DoorFailure> {
            assert_eq!(request.destination.as_deref(), Some("inbox"));
            assert!(folder.is_none() && request.folder_path.is_none());
            let saved = PrivateInboxStore::open(&self.dir)
                .add_item(
                    Some(request.title.clone()),
                    request.content.clone(),
                    PrivateInboxSource::Note,
                    None,
                )
                .unwrap();
            Ok(ContextDraftResult {
                destination: "inbox".into(),
                title: request.title.clone(),
                path: None,
                inbox_item_id: Some(saved.id),
            })
        }
        fn taskmarket_data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn taskmarket_runtime_context(
            &self,
        ) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
            Some((SecurityProfile::LocalOnly, None, None))
        }
        fn offline_session_enforced(&self) -> bool {
            true
        }
    }

    async fn call_mcp(b: &Arc<dyn ContextBackend>, body: Value, allow: Option<&[String]>) -> Value {
        let resp = match allow {
            Some(a) => {
                handle_mcp_jsonrpc_scoped(
                    b,
                    Uuid::nil(),
                    "agent",
                    body.to_string().as_bytes(),
                    Some(a),
                    false,
                )
                .await
                .0
            }
            None => handle_mcp_jsonrpc(b, Uuid::nil(), "agent", body.to_string().as_bytes()).await,
        };
        serde_json::from_slice(&to_bytes(resp.into_body(), 1_048_576).await.unwrap()).unwrap()
    }

    let tmp = tempdir().unwrap();
    let allow_b: Arc<dyn ContextBackend> = Arc::new(TacitTestBackend {
        dir: tmp.path().to_path_buf(),
        allow: true,
    });
    let deny_b: Arc<dyn ContextBackend> = Arc::new(TacitTestBackend {
        dir: tmp.path().to_path_buf(),
        allow: false,
    });

    // 1. Scoped remote lease cannot invoke any Tacit/STARFISH tool
    let scoped = vec![
        "cloak_tacit_registry".to_string(),
        "cloak_starfish_verify_archive".to_string(),
    ];
    let blocked = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"cloak_tacit_registry","arguments":{}}}),
        Some(&scoped),
    )
    .await;
    assert!(blocked.get("error").is_some());

    // 2. Permission denial blocks cloak_tacit_registry
    let denied = call_mcp(
        &deny_b,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cloak_tacit_registry","arguments":{}}}),
        None,
    )
    .await;
    assert!(denied.get("error").is_some());

    // 3. Allowed cloak_tacit_registry returns 14 contracts and structured actionGraph
    let reg = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cloak_tacit_registry","arguments":{}}}),
        None,
    )
    .await;
    let reg_text = reg["result"]["content"][0]["text"].as_str().unwrap();
    let reg_json: Value = serde_json::from_str(reg_text).unwrap();
    assert_eq!(reg_json["contracts"].as_array().unwrap().len(), 14);
    assert_eq!(reg_json["actionGraph"].as_array().unwrap().len(), 5);

    // 4. Case-insensitive cloak_tacit_review accepts lowercase "starfish" and "pq"
    let review = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cloak_tacit_review","arguments":{"path":"starfish"}}}),
        None,
    )
    .await;
    assert!(review.get("result").is_some());

    // 5. cloak_starfish_verify_archive returns actionable error on invalid archive
    let bad = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cloak_starfish_verify_archive","arguments":{"rawJson":"{}"}}}),
        None,
    )
    .await;
    assert!(
        bad["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("do not retry an uncertain move")
    );

    // 6. cloak_tacit_journal_status works locally under ReadProjects, stays side-effect free,
    //    and is blocked on remote leases and permission denials.
    let remote_journal = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"cloak_tacit_journal_status","arguments":{}}}),
        Some(&["cloak_tacit_journal_status".to_string()]),
    )
    .await;
    assert!(remote_journal.get("error").is_some());

    let denied_journal = call_mcp(
        &deny_b,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"cloak_tacit_journal_status","arguments":{}}}),
        None,
    )
    .await;
    assert!(denied_journal.get("error").is_some());

    let local_journal = call_mcp(
        &allow_b,
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"cloak_tacit_journal_status","arguments":{}}}),
        None,
    )
    .await;
    let j_text = local_journal["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let j_json: Value = serde_json::from_str(j_text).unwrap();
    assert_eq!(j_json["activeOpCount"], json!(0));
    assert_eq!(j_json["needsReconcileCount"], json!(0));

    // A generic WriteDrafts grant cannot authorize structured Starfish proposals.
    let tool = "cloak_starfish_propose_tx";
    let to = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
    let args = json!({"action":"withdraw","asset":"DAI","amount":"7.25","recipient":to});
    let call = |name: &str, args: &Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":args}})
    };
    let once = |scope| {
        PermissionCenter::open(tmp.path())
            .grant(
                Uuid::nil(),
                "agent",
                scope,
                PermissionDuration::Once,
                vec![],
                Utc::now(),
            )
            .unwrap()
    };
    let inbox = || PrivateInboxStore::open(tmp.path()).list();
    let before = inbox().len();
    once(ContextPermissionScope::WriteDrafts);
    let denied = call_mcp(&deny_b, call(tool, &args), None).await;
    assert_eq!(denied["error"]["data"]["code"], "permission_denied");
    once(ContextPermissionScope::DraftStarfishTx);
    let remote = call_mcp(&allow_b, call(tool, &args), Some(&[tool.into()])).await;
    assert_eq!(remote["error"]["data"]["code"], "remote_mcp_tool_forbidden");

    // Discovery and malformed requests must leave the one-time permission untouched.
    let query = call("cloak_find_integrations", &json!({"query":tool}));
    let found = call_mcp(&deny_b, query, None).await;
    let row = &found["result"]["structuredContent"]["actions"][0];
    assert_eq!(row["permissions"], json!(["draft_starfish_tx"]));
    assert_eq!(row["access"], "granted");
    assert_eq!(row["assignableRead"], false);
    assert_eq!(row["inputSchema"]["additionalProperties"], false);
    for (key, value) in [
        ("execute", json!(true)),
        ("folderPath", json!("out")),
        ("chainId", json!(1)),
        ("amount", json!(7.25)),
        ("recipient", json!("example-sensitive-input")),
    ] {
        let mut bad = args.clone();
        bad[key] = value;
        let failed = call_mcp(&deny_b, call(tool, &bad), None).await;
        assert_eq!(failed["error"]["data"]["code"], "invalid_starfish_proposal");
        assert!(!failed.to_string().contains("example-sensitive-input"));
    }
    let duplicate = call(tool, &args)
        .to_string()
        .replace(r#""amount":"#, r#""amount":"1","amount":"#);
    let resp = handle_mcp_jsonrpc(&deny_b, Uuid::nil(), "agent", duplicate.as_bytes()).await;
    let raw = to_bytes(resp.into_body(), 4096).await.unwrap();
    let failed: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(failed["error"]["data"]["code"], "invalid_starfish_proposal");
    assert_eq!(inbox().len(), before);

    let saved = call_mcp(&deny_b, call(tool, &args), None).await;
    let result = &saved["result"]["structuredContent"];
    assert_eq!(result["status"], "draft_saved");
    assert_eq!(result["canExecute"], false);
    assert_eq!(result["requiresOwnerReview"], true);
    assert!(!saved.to_string().contains(to));
    assert!(!saved.to_string().contains("7.25"));
    let id = result["inboxItemId"].as_str().unwrap();
    let draft = inbox().into_iter().find(|i| i.id.to_string() == id).unwrap();
    assert!(draft.content.contains("7.25 DAI pool shares"));
    let parsed = cloak_core::starfish_proposal::parse(&draft.content).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), args);
    let replay = call_mcp(&deny_b, call(tool, &args), None).await;
    assert_eq!(replay["error"]["data"]["code"], "permission_denied");
    assert_eq!(inbox().len(), before + 1);

    // 7. Both new tools stay local. Invalid arguments must not consume a one-use grant.
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../reference/fixtures/tacit-pay.v1.json"
    ))
    .unwrap();
    let address = vectors["unified"].as_str().unwrap();
    let args = json!({"address": address, "amountEth": "0.01", "chainId": 1});
    let pay_call = |name: &str, args: &Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":args}})
    };
    let check = "cloak_tacit_check_pay";
    let draft = "cloak_tacit_draft_pay";
    let inbox = || PrivateInboxStore::open(tmp.path()).list();
    let before = inbox().len();
    for name in [check, draft] {
        let blocked = call_mcp(&allow_b, pay_call(name, &args), Some(&[name.into()])).await;
        assert_eq!(blocked["error"]["data"]["code"], "remote_mcp_tool_forbidden");
        let denied = call_mcp(&deny_b, pay_call(name, &args), None).await;
        assert_eq!(denied["error"]["data"]["code"], "permission_denied");
    }
    let once = |scope, folder| {
        PermissionCenter::open(tmp.path())
            .grant_with_options(
                Uuid::nil(),
                "agent",
                scope,
                PermissionDuration::Once,
                vec![],
                folder,
                None,
                Utc::now(),
            )
            .unwrap()
    };
    // Existing generic grants do not grant either typed permission.
    once(ContextPermissionScope::ReadProjects, None);
    once(ContextPermissionScope::WriteDrafts, None);
    for name in [check, draft] {
        let denied = call_mcp(&deny_b, pay_call(name, &args), None).await;
        assert_eq!(denied["error"]["data"]["code"], "permission_denied");
    }
    once(ContextPermissionScope::CheckTacitPay, None);
    let checked = call_mcp(&deny_b, pay_call(check, &args), None).await;
    let result = &checked["result"]["structuredContent"];
    assert_eq!(result["review"]["amountWei"], "10000000000000000");
    assert_eq!(result["canExecute"], false);
    assert!(!checked.to_string().contains(address));
    assert_eq!(inbox().len(), before);

    // A folder grant cannot be widened to inbox access.
    once(ContextPermissionScope::DraftTacitPay, Some("out".into()));
    let folder = call_mcp(&deny_b, pay_call(draft, &args), None).await;
    assert_eq!(folder["error"]["data"]["code"], "folder_not_approved");
    once(ContextPermissionScope::DraftTacitPay, None);
    for (key, value) in [
        ("execute", json!(true)),
        ("folderPath", json!("other")),
        ("amountEth", json!(0.01)),
        ("chainId", json!(8453)),
        ("address", json!("#gift=example-sensitive-input")),
    ] {
        let mut bad = args.clone();
        bad[key] = value;
        let error = call_mcp(&deny_b, pay_call(draft, &bad), None).await;
        assert_eq!(error["error"]["data"]["code"], "invalid_tacit_pay");
        assert!(!error.to_string().contains("example-sensitive-input"));
    }
    assert_eq!(inbox().len(), before);
    let saved = call_mcp(&deny_b, pay_call(draft, &args), None).await;
    let saved = &saved["result"]["structuredContent"];
    assert_eq!(saved["status"], "draft_saved");
    assert_eq!(saved["canExecute"], false);
    assert_eq!(saved["reviewCode"], result["review"]["reviewCode"]);
    let id = saved["receipt"]["inboxItemId"].as_str().unwrap();
    let item = inbox().into_iter().find(|i| i.id.to_string() == id).unwrap();
    assert!(item.content.contains(saved["reviewCode"].as_str().unwrap()));
    assert!(item.content.contains("0.01 ETH"));
    assert!(!item.content.contains(address));
    let replay = call_mcp(&deny_b, pay_call(draft, &args), None).await;
    assert_eq!(replay["error"]["data"]["code"], "permission_denied");
    assert_eq!(inbox().len(), before + 1);
    assert!(
        !cloak_core::starfish_journal::default_starfish_journal_path(tmp.path()).exists(),
        "cloak_tacit_journal_status must be strictly side-effect free on read"
    );
}
