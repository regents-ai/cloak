use super::*;
use cloak_core::SecurityProfile;
struct MockUpstream {
    calls: AtomicUsize,
    last_body: Mutex<Option<Vec<u8>>>,
    last_route: Mutex<Option<DoorRoute>>,
    identities: Mutex<Vec<String>>,
    models: Vec<&'static str>,
    down: Vec<DoorRoute>,
    failure: Mutex<Option<DoorFailure>>,
}
impl MockUpstream {
    fn new() -> Self {
        Self::listing(&["cloak-local"], &[])
    }
    fn listing(models: &[&'static str], down: &[DoorRoute]) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            last_body: Mutex::new(None),
            last_route: Mutex::new(None),
            identities: Mutex::new(Vec::new()),
            models: models.to_vec(),
            down: down.to_vec(),
            failure: Mutex::new(None),
        }
    }
    fn last_model(&self) -> String {
        serde_json::from_slice::<Value>(&self.last_body.lock().unwrap().clone().unwrap()).unwrap()["model"].as_str().unwrap().into()
    }
}
type Answer = Arc<Mutex<Option<Result<Vec<String>, RewriteStop>>>>;
fn reworded(t: &str) -> String {
    format!("reworded {}", t.len())
}
fn stand_in(calls: Arc<AtomicUsize>, answer: Answer) -> Reworder {
    Arc::new(move |texts| {
        calls.fetch_add(1, Ordering::SeqCst);
        let given = answer.lock().unwrap().clone();
        Box::pin(async move {
            given
                .unwrap_or_else(|| Ok(texts.iter().map(|t| reworded(t)).collect()))
                .map_err(DoorFailure::from)
        })
    })
}
fn rewording(state: &DoorState) {
    state.set_reworder(stand_in(Arc::default(), Arc::default()));
}
impl UpstreamAdapter for MockUpstream {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            if self.down.contains(&route) {
                return Err(DoorFailure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    unavailable_code(route),
                    "Down.",
                ));
            }
            let data: Vec<Value> = self
                .models
                .iter()
                .map(|id| {
                    if route == DoorRoute::Venice {
                        json!({"id": id, "object": "model", "pricing": {"input": 1.0, "output": 2.0}})
                    } else {
                        json!({"id": id, "object": "model"})
                    }
                })
                .collect();
            Ok(serde_json::to_vec(&json!({"object": "list", "data": data})).unwrap())
        })
    }
    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        body: Vec<u8>,
        identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last_route.lock().unwrap() = Some(route);
            self.identities.lock().unwrap().push(identity.into());
            if let Some(f) = self.failure.lock().unwrap().clone() {
                return Err(f);
            }
            let parsed: Value = serde_json::from_slice(&body).unwrap();
            let txt = parsed["messages"]
                .as_array()
                .and_then(|a| a.last())
                .and_then(|m| m["content"].as_str())
                .unwrap_or("")
                .to_string();
            *self.last_body.lock().unwrap() = Some(body);
            let mut message = json!({"role": "assistant", "content": format!("Echo: {txt}")});
            let finish = if parsed["tools"][0]["function"]["name"] == "echo" {
                message["tool_calls"] = json!([{
                    "id": "call_1", "type": "function",
                    "function": {"name": "echo", "arguments": json!({"text": txt}).to_string()}
                }]);
                "tool_calls"
            } else {
                "stop"
            };
            Ok(serde_json::to_vec(&json!({
                "id": "chatcmpl-test", "object": "chat.completion", "model": "cloak-local",
                "choices": [{"index": 0, "finish_reason": finish, "message": message}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 5}
            })).unwrap())
        })
    }
}
fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}
async fn post_door(
    client: &reqwest::Client,
    server: &DoorServer,
    key: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: impl Into<reqwest::Body>,
) -> reqwest::Response {
    let mut req = client
        .post(format!("{}{path}", server.base_url()))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json");
    for &(k, v) in headers {
        req = req.header(k, v);
    }
    req.body(body).send().await.unwrap()
}
async fn spawn_local_router(app: Router) -> (u16, tokio::task::JoinHandle<()>) {
    let l = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
        .unwrap();
    let p = l.local_addr().unwrap().port();
    let h = tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    (p, h)
}
struct StubContextBackend {
    dir: PathBuf,
    allow_library: bool,
    leaked_snippet: Option<String>,
}
impl ContextBackend for StubContextBackend {
    fn check_permission(
        &self,
        _: Uuid,
        _: &str,
        _: ContextPermissionScope,
    ) -> cloak_core::PermissionCheckOutcome {
        if self.allow_library {
            cloak_core::PermissionCheckOutcome::Allowed {
                grant: cloak_core::PermissionGrant {
                    id: Uuid::new_v4(),
                    app_id: Uuid::nil(),
                    app_name: "remote".into(),
                    scope: ContextPermissionScope::ReadLibraryFiles,
                    duration: cloak_core::PermissionDuration::Once,
                    granted_at: Utc::now(),
                    expires_at: None,
                    remaining_uses: Some(5),
                    allowed_profile_categories: vec![],
                    allowed_output_folder: None,
                    inference_budget_micro_usd: None,
                    inference_spent_micro_usd: 0,
                },
            }
        } else {
            cloak_core::PermissionCheckOutcome::NeedsPrompt
        }
    }
    fn prompt_user<'a>(
        &'a self,
        _: Uuid,
        _: &'a str,
        _: ContextPermissionScope,
        _: &'a str,
    ) -> BoxFuture<'a, context_api::ContextPermissionDecision> {
        Box::pin(async {
            context_api::ContextPermissionDecision {
                allowed: false,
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
        _: &context_api::ContextPermissionDecision,
    ) -> Result<Vec<cloak_core::AiProfileCategory>, String> {
        Ok(vec![])
    }
    fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
    fn read_profile(
        &self,
        _: Option<&[cloak_core::AiProfileCategory]>,
    ) -> Vec<cloak_core::AiProfileEntry> {
        vec![]
    }
    fn read_memory(&self) -> context_api::ContextMemorySnapshot {
        context_api::ContextMemorySnapshot {
            user_md: if self.allow_library {
                "secret".into()
            } else {
                String::new()
            },
            memory_md: String::new(),
        }
    }
    fn read_projects(&self) -> Vec<cloak_core::ProjectProfile> {
        vec![]
    }
    fn search_library(&self, _: &str, _: usize) -> Vec<context_api::ContextSearchHit> {
        self.leaked_snippet
            .as_ref()
            .map(|s| {
                vec![context_api::ContextSearchHit {
                    path: "notes.md".into(),
                    title: "Notes".into(),
                    snippet: s.clone(),
                }]
            })
            .unwrap_or_default()
    }
    fn taskmarket_data_dir(&self) -> PathBuf {
        self.dir.clone()
    }
}
async fn ask_door(server: &DoorServer, key: &str, model: &str) -> (StatusCode, String) {
    let r = post_door(
        &no_proxy_client(),
        server,
        key,
        "/v1/chat/completions",
        &[],
        serde_json::to_vec(
            &json!({"model": model, "messages": [{"role": "user", "content": "hello"}]}),
        )
        .unwrap(),
    )
    .await;
    (
        StatusCode::from_u16(r.status().as_u16()).unwrap(),
        r.text().await.unwrap(),
    )
}
async fn ask_guest_door(door: &GuestDoor, pass: &str) -> (StatusCode, String) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut guest = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (host, _) = l.accept().unwrap();
    let (r, w) = (host.try_clone().unwrap(), host.try_clone().unwrap());
    door.line().serve(r, w, move || {
        let _ = host.shutdown(std::net::Shutdown::Both);
    });
    let body = br#"{"model":"cloak-local","messages":[{"role":"user","content":"hello"}]}"#;
    let head = format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: cloak\r\nAuthorization: Bearer {pass}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tokio::task::spawn_blocking(move || {
        guest.write_all(head.as_bytes()).unwrap();
        guest.write_all(body).unwrap();
        let mut ans = String::new();
        guest.read_to_string(&mut ans).unwrap();
        let st: u16 = ans.split(' ').nth(1).unwrap().parse().unwrap();
        (
            StatusCode::from_u16(st).unwrap(),
            ans.split("\r\n\r\n").nth(1).unwrap_or_default().into(),
        )
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn door_enforces_origin_auth_pause_profile_shield_spend_and_anthropic_translation() {
    let cfg = CloakConfig {
        private_words: "Mira Vale".into(),
        default_route: DoorRoute::Local,
        ..Default::default()
    };
    let mock = Arc::new(MockUpstream::new());
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    let key = state.create_app("Claude Code").one_time_api_key;
    let server = DoorServer::bind(state.clone(), 0).await.unwrap();
    let base = server.base_url();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert_eq!(
        client
            .get(format!("{base}/healthz"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .get(format!("{base}/healthz"))
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .get(format!("{base}/v1/models"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert!(verify_door_connection(server.port(), Some(&key)).await.ok);
    let aws = "AKIAIOSFODNN7EXAMPLE";
    let sec = client.post(format!("{base}/v1/chat/completions")).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
        .body(serde_json::to_vec(&json!({"model": "cloak-local", "messages": [{"role": "user", "content": format!("Key is {aws}")}]})).unwrap()).send().await.unwrap();
    assert_eq!(sec.status(), 400);
    let sb = sec.text().await.unwrap();
    assert!(
        sb.contains("secret_blocked")
            && !sb.contains(aws)
            && mock.calls.load(Ordering::SeqCst) == 0
    );
    let clean = client
        .post(format!("{base}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {key}"))
        .json(&json!({
            "model": "cloak-local",
            "messages": [{"role": "user", "content": "Help Mira Vale at alice@example.com"}],
            "tools": [{"type": "function", "function": {"name": "echo", "parameters": {"type": "object"}}}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(clean.status(), 200);
    let sent = String::from_utf8(mock.last_body.lock().unwrap().clone().unwrap()).unwrap();
    assert!(!sent.contains("Mira Vale") && !sent.contains("alice@example.com"));
    let rj: Value = clean.json().await.unwrap();
    let content = rj["choices"][0]["message"]["content"].as_str().unwrap();
    let args = rj["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .unwrap();
    assert!(
        content.contains("Mira Vale")
            && content.contains("alice@example.com")
            && !args.contains("Mira Vale")
            && !args.contains("alice@example.com")
    );
    assert_eq!(
        client
            .post(format!("{base}/v1/messages/count_tokens"))
            .header("x-api-key", &key)
            .header("Content-Type", "application/json")
            .body(r#"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"Hello"}]}"#)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let ant: Value = client.post(format!("{base}/v1/messages")).header("x-api-key", &key).header("Content-Type", "application/json").body(r#"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Ping Mira Vale"}]}"#).send().await.unwrap().json().await.unwrap();
    assert_eq!(ant["type"], "message");
    assert!(
        ant["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Mira Vale")
    );
    state.update_config(|c| c.door_paused = true);
    assert_eq!(
        client
            .get(format!("{base}/v1/models"))
            .header("Authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
    state.update_config(|c| {
        c.door_paused = false;
        c.set_security_profile(SecurityProfile::LocalOnly);
        c.default_route = DoorRoute::Near;
    });
    assert_eq!(
        ask_door(&server, &key, "qwen").await.0,
        StatusCode::FORBIDDEN
    );
    state.update_config(|c| c.default_route = DoorRoute::Local);
    assert_eq!(
        client
            .post(format!("{base}/v1/chat/completions"))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .body(vec![b'a'; MAX_REQUEST_BODY_BYTES + 1024])
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert!(
        !serde_json::to_string(&state.list_recent_activity())
            .unwrap()
            .contains(aws)
    );
    server.shutdown().await;
}
#[tokio::test]
async fn routing_failover_model_override_pause_and_spend_caps() {
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Near;
    let mock = Arc::new(MockUpstream::listing(
        &["cloak-local", "qwen3:8b"],
        &[DoorRoute::Near],
    ));
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    rewording(&state);
    let created = state.create_app("Codex");
    let other = state.create_app("Aider");
    let key = created.one_time_api_key.clone();
    let server = DoorServer::bind(state.clone(), 0).await.unwrap();
    assert_eq!(
        ask_door(&server, &key, "cloak").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    state.update_config(|c| c.smart_auto_failover = true);
    assert_eq!(
        ask_door(&server, &key, "cloak").await.0,
        StatusCode::OK
    );
    assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Tempo));
    state.update_config(|c| c.set_security_profile(SecurityProfile::AnonCloud));
    assert_eq!(
        ask_door(&server, &key, "cloak").await.0,
        StatusCode::OK
    );
    assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Zkapi));
    let mut pol = created.app.policy.clone();
    pol.local_only = true;
    pol.model_override = Some("qwen3:8b".into());
    state.set_app_policy(created.app.id, pol.clone());
    assert_eq!(
        ask_door(&server, &key, "cloak").await.0,
        StatusCode::OK
    );
    assert_eq!(
        (*mock.last_route.lock().unwrap(), mock.last_model()),
        (Some(DoorRoute::Local), "qwen3:8b".into())
    );
    pol.is_paused = true;
    state.set_app_policy(created.app.id, pol.clone());
    assert_eq!(
        ask_door(&server, &key, "cloak").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        ask_door(&server, &other.one_time_api_key, "cloak")
            .await
            .0,
        StatusCode::OK
    );
    pol.is_paused = false;
    pol.local_only = false;
    pol.per_request_limit_micro_usd = Some(10_000);
    state.set_app_policy(created.app.id, pol);
    state.update_config(|c| {
        c.set_security_profile(SecurityProfile::PrivateCloud);
        c.default_route = DoorRoute::Tempo;
        c.spend_policy.enabled = false;
    });
    assert_eq!(
        ask_door(&server, &key, "cloak").await.0,
        StatusCode::PAYMENT_REQUIRED
    );
    server.shutdown().await;
}
#[tokio::test]
async fn corrupt_spend_ledger_and_paid_hold_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("spend-ledger.json");
    std::fs::write(&p, b"corrupt!!!").unwrap();
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Tempo;
    let state = DoorState::new(
        cfg.clone(),
        SpendLedger::open(Some(p), 200),
        Arc::new(MockUpstream::new()),
    );
    rewording(&state);
    let key = state.create_app("Codex").one_time_api_key;
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let (st, body) = ask_door(&srv, &key, "cloak").await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("spend_ledger_corrupted"));
    srv.shutdown().await;
    cfg.default_route = DoorRoute::Venice;
    let mock = Arc::new(MockUpstream::listing(&["cloak-local", "other"], &[]));
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    rewording(&state);
    let key = state.create_app("Codex").one_time_api_key;
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    *mock.failure.lock().unwrap() = Some(DoorFailure::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "venice_unavailable",
        "down",
    ));
    assert_eq!(
        ask_door(&srv, &key, "cloak").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(state.spend_snapshot().spent_today_micro_usd, 0);
    *mock.failure.lock().unwrap() = Some(DoorFailure::new(
        StatusCode::BAD_GATEWAY,
        "venice_failed",
        "cut",
    ));
    assert_eq!(
        ask_door(&srv, &key, "cloak").await.0,
        StatusCode::BAD_GATEWAY
    );
    assert!(state.spend_snapshot().spent_today_micro_usd > 0);
    *mock.failure.lock().unwrap() = None;
    let (st, body) = ask_door(&srv, &key, "other").await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);
    assert!(body.contains("venice_other_model"));
    srv.shutdown().await;
}
#[tokio::test(flavor = "multi_thread")]
async fn rewording_tor_identities_streaming_and_guest_door() {
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Venice;
    let mock = Arc::new(MockUpstream::new());
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    let key = state.create_app("Codex").one_time_api_key;
    let server = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let (st, body) = ask_door(&server, &key, "cloak").await;
    assert_eq!(
        (st, body.contains("cloak_stopped")),
        (StatusCode::SERVICE_UNAVAILABLE, true)
    );
    let (rewords, answer) = (Arc::new(AtomicUsize::new(0)), Answer::default());
    state.set_reworder(stand_in(Arc::clone(&rewords), Arc::clone(&answer)));
    let r = client.post(format!("{}/v1/chat/completions", server.base_url()))
        .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
        .body(r#"{"model":"cloak","stream":true,"messages":[{"role":"user","content":"Meet me at the north gate"}]}"#)
        .send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()[header::CONTENT_TYPE], "text/event-stream; charset=utf-8");
    let id1 = mock.identities.lock().unwrap().last().cloned().unwrap();
    assert_eq!(id1.len(), 64);
    *mock.failure.lock().unwrap() = Some(DoorFailure::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "tor_down",
        "down",
    ));
    let _ = ask_door(&server, &key, "cloak").await;
    *mock.failure.lock().unwrap() = None;
    let _ = ask_door(&server, &key, "cloak").await;
    assert_ne!(
        mock.identities.lock().unwrap().last().cloned().unwrap(),
        id1
    );
    *answer.lock().unwrap() = Some(Err(RewriteStop::TimedOut));
    let r = client
        .post(format!("{}/v1/chat/completions", server.base_url()))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .body(
            r#"{"model":"cloak","messages":[{"role":"user","content":"Call Dana tonight"}]}"#,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::GATEWAY_TIMEOUT);
    *answer.lock().unwrap() = None;
    let door = GuestDoor::open(state.clone());
    let conv = Uuid::new_v4();
    let pass = door.pass(conv, DoorRoute::Tempo);
    assert_eq!(
        ask_guest_door(&door, &key).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        ask_door(&server, &pass, "cloak-local").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(ask_guest_door(&door, &pass).await.0, StatusCode::OK);
    assert_eq!(door.reworded(conv), Some(reworded("hello")));
    door.close();
    server.shutdown().await;
}
#[tokio::test]
async fn door_forwards_loopback_context_api_and_neural_pii() {
    let local_app = Router::new()
        .route("/v1/models", get(|| async { axum::Json(json!({"object": "list", "data": [{"id": "qwen3-local"}]})) }))
        .route("/v1/chat/completions", post(|body: bytes::Bytes| async move {
            let p: Value = serde_json::from_slice(&body).unwrap();
            let m = p["messages"][0]["content"].as_str().unwrap_or("");
            assert!(!m.contains("dev@private.org"));
            axum::Json(json!({"id": "c1", "object": "chat.completion", "model": "qwen3-local", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": format!("Local reply for {m}")}}]}))
        }));
    let (lp, lh) = spawn_local_router(local_app).await;
    assert!(LoopbackUpstreamAdapter::new(Some("http://10.0.0.5:11434".into())).is_err());
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = CloakConfig {
        neural_pii: true,
        default_route: DoorRoute::Local,
        ..Default::default()
    };
    cfg.firewall_snapshot.neural_pii_failure_policy_is_block = true;
    let state = DoorState::new(
        cfg,
        SpendLedger::in_memory(),
        Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()),
    );
    state.set_neural_pii(Arc::new(cloak_core::NeuralPiiManager::new(
        dir.path().join("newmean-pii"),
    )));
    let key = state.create_app("Aider").one_time_api_key;
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = no_proxy_client();
    assert_eq!(
        client
            .get(format!("{}/v1/models", srv.base_url()))
            .header("Authorization", format!("Bearer {key}"))
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for path in ["/v1/context/financial", "/v1/context/publish"] {
        assert_eq!(
            client
                .get(format!("{}{path}", srv.base_url()))
                .header("Authorization", format!("Bearer {key}"))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    let req_body = r#"{"model":"qwen3-local","messages":[{"role":"user","content":"Email dev@private.org"}]}"#;
    let ok = post_door(&client, &srv, &key, "/v1/chat/completions", &[], req_body).await;
    assert_eq!(ok.status(), 200);
    let j: Value = ok.json().await.unwrap();
    assert_eq!(
        j["choices"][0]["message"]["content"].as_str().unwrap(),
        "Local reply for Email dev@private.org"
    );
    srv.shutdown().await;
    lh.abort();
}
#[tokio::test]
async fn responses_api_local_4xx_passthrough_and_guest_profile_gate() {
    let local_app = Router::new()
        .route("/v1/models", get(|| async { axum::Json(json!({"object": "list", "data": [{"id": "qwen3-local"}]})) }))
        .route("/v1/chat/completions", post(|body: bytes::Bytes| async move {
            let p: Value = serde_json::from_slice(&body).unwrap();
            let m = p["messages"][0]["content"].as_str().unwrap_or("");
            if m.contains("BAD_LOCAL_400") {
                return (StatusCode::BAD_REQUEST, axum::Json(json!({"error": {"message": "context_length_exceeded"}}))).into_response();
            }
            axum::Json(json!({"id": "c-resp", "object": "chat.completion", "model": "qwen3-local", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": format!("Resp for {m}")}}]})).into_response()
        }));
    let (lp, lh) = spawn_local_router(local_app).await;
    let cfg = CloakConfig {
        default_route: DoorRoute::Local,
        ..CloakConfig::default()
    };
    let state = DoorState::new(
        cfg,
        SpendLedger::in_memory(),
        Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()),
    );
    let key = state.create_app("Codex").one_time_api_key;
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = no_proxy_client();
    let resp_ok = post_door(
        &client,
        &srv,
        &key,
        "/v1/responses",
        &[],
        r#"{"model":"qwen3-local","input":"Hi Mira Vale at mira@example.com"}"#,
    )
    .await;
    assert_eq!(resp_ok.status(), 200);
    let rj: Value = resp_ok.json().await.unwrap();
    assert_eq!(rj["object"], "response");
    assert!(
        rj["output"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Mira Vale")
    );
    let resp_400 = post_door(
        &client,
        &srv,
        &key,
        "/v1/chat/completions",
        &[],
        r#"{"model":"qwen3-local","messages":[{"role":"user","content":"BAD_LOCAL_400"}]}"#,
    )
    .await;
    assert_eq!(resp_400.status(), 400);
    assert!(
        resp_400
            .text()
            .await
            .unwrap()
            .contains("context_length_exceeded")
    );
    // Guest agent attempting cloud route under LocalOnly must be refused (403) before upstream send.
    state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
    let door = GuestDoor::open(state.clone());
    let pass = door.pass(Uuid::new_v4(), DoorRoute::Tempo);
    assert_eq!(ask_guest_door(&door, &pass).await.0, StatusCode::FORBIDDEN);
    door.close();
    srv.shutdown().await;
    lh.abort();
}

#[tokio::test]
async fn project_agent_policy_pins_local_model_and_rejects_repaired_tool_calls() {
    let local_app = Router::new()
        .route("/v1/models", get(|| async { axum::Json(json!({"object": "list", "data": [{"id": "qwen3-local"}]})) }))
        .route("/v1/chat/completions", post(|body: bytes::Bytes| async move {
            let p: Value = serde_json::from_slice(&body).unwrap();
            let text = p["messages"].as_array().and_then(|a| a.last()).and_then(|m| m["content"].as_str()).unwrap_or("");
            if text.contains("PROSE_TOOL") {
                return axum::Json(json!({
                    "id": "c-prose", "object": "chat.completion", "model": "qwen3-local",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {
                        "role": "assistant",
                        "content": "<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"README.md\"}}</tool_call>"
                    }}]
                })).into_response();
            }
            axum::Json(json!({
                "id": "c-real", "object": "chat.completion", "model": "qwen3-local",
                "choices": [{"index": 0, "finish_reason": "tool_calls", "message": {
                    "role": "assistant", "content": "",
                    "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"README.md\"}"}}]
                }}]
            })).into_response()
        }));
    let (lp, lh) = spawn_local_router(local_app).await;
    let cfg = CloakConfig {
        default_route: DoorRoute::Local,
        ..CloakConfig::default()
    };
    let state = DoorState::new(
        cfg,
        SpendLedger::in_memory(),
        Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()),
    );
    let key = state.create_app("Agent").one_time_api_key;
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let client = no_proxy_client();
    let strict = [("x-cloak-agent-policy", "project_agent")];
    let tools = json!([{"type": "function", "name": "read_file", "description": "Read", "parameters": {"type": "object"}}]);

    // 1. Missing pinned model must return 404 local_model_not_found (no substitution).
    let missing = post_door(
        &client,
        &srv,
        &key,
        "/v1/responses",
        &strict,
        json!({"model": "removed-model", "input": "hi", "tools": tools}).to_string(),
    )
    .await;
    assert_eq!(missing.status(), 404);
    assert!(
        missing
            .text()
            .await
            .unwrap()
            .contains("local_model_not_found")
    );

    // 2. Prose mimicking a tool call must NOT be healed/repaired under project_agent policy.
    let prose = post_door(
        &client,
        &srv,
        &key,
        "/v1/responses",
        &strict,
        json!({"model": "qwen3-local", "input": "PROSE_TOOL", "tools": tools}).to_string(),
    )
    .await;
    assert_eq!(prose.status(), 200);
    let pj: Value = prose.json().await.unwrap();
    let has_fc = pj["output"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["type"] == "function_call");
    assert!(
        !has_fc,
        "project_agent policy must never repair prose into a tool call"
    );

    // 3. Genuine structured tool_calls pass through to /v1/responses SSE cleanly.
    let real = post_door(
        &client,
        &srv,
        &key,
        "/v1/responses",
        &strict,
        json!({"model": "qwen3-local", "input": "REAL_TOOL", "stream": true, "tools": tools})
            .to_string(),
    )
    .await;
    assert_eq!(real.status(), 200);
    let sse = real.text().await.unwrap();
    assert!(sse.contains("\"type\":\"function_call\""));
    assert!(sse.contains("\"call_id\":\"call_1\""));

    srv.shutdown().await;
    lh.abort();
}
#[tokio::test]
async fn door_serves_decisions_systemone_and_local_embeddings_with_tripwire() {
    let local_app = Router::new()
        .route("/v1/embeddings", post(|b: bytes::Bytes| async move {
            let p: Value = serde_json::from_slice(&b).unwrap();
            axum::Json(json!({"object": "list", "model": p["model"], "data": [{"object": "embedding", "index": 0, "embedding": [0.1, 0.2, 0.3]}]}))
        }));
    let (lp, lh) = spawn_local_router(local_app).await;
    let state = DoorState::new(
        CloakConfig::default(),
        SpendLedger::in_memory(),
        Arc::new(LoopbackUpstreamAdapter::new(Some(format!("http://127.0.0.1:{lp}"))).unwrap()),
    );
    let key = state.create_app("Agent").one_time_api_key;
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let client = no_proxy_client();
    let dec: Value = post_door(
        &client,
        &srv,
        &key,
        "/v1/decisions",
        &[],
        r#"{"input":"NDA trade secret roadmap","predicate":"contains_proprietary_secrets"}"#,
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        (dec["kind"].as_str(), dec["result"].as_bool()),
        (Some("predicate"), Some(true))
    );
    let sys1: Value = post_door(&client, &srv, &key, "/v1/systemone", &[], r#"{"input":"Summarize this note","choice":["local_fast","local_heavy","cloud_coding","cloud_reasoning"]}"#).await.json().await.unwrap();
    assert_eq!(sys1["choice"].as_str(), Some("local_fast"));
    let emb = post_door(
        &client,
        &srv,
        &key,
        "/v1/embeddings",
        &[],
        r#"{"model":"nomic-embed","input":"hello local rag"}"#,
    )
    .await;
    assert_eq!(emb.status(), 200);
    assert_eq!(
        emb.json::<Value>().await.unwrap()["data"][0]["embedding"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        post_door(
            &client,
            &srv,
            &key,
            "/v1/embeddings",
            &[],
            r#"{"model":"nomic-embed","input":"AKIAIOSFODNN7EXAMPLE"}"#
        )
        .await
        .status(),
        400
    );
    srv.shutdown().await;
    lh.abort();
}
#[tokio::test]
async fn new_routes_blocked_under_local_and_anon_profiles_and_stream_incrementally() {
    let up = Arc::new(MockUpstream::listing(&["m-1"], &[]));
    let state = DoorState::new(CloakConfig::default(), SpendLedger::in_memory(), up.clone());
    let created = state.create_app("Agent");
    let (key, app_id) = (created.one_time_api_key, created.app.id);
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let new_routes = [
        DoorRoute::PrimeInference,
        DoorRoute::OpenRouter,
        DoorRoute::Engy,
        DoorRoute::DeepInfra,
        DoorRoute::AkashMl,
        DoorRoute::Chutes,
        DoorRoute::Phala,
    ];
    for profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
        state.update_config(|c| c.set_security_profile(profile));
        for route in new_routes {
            let mut p = state.list_apps()[0].policy.clone();
            p.local_only = false;
            p.route = Some(route);
            state.set_app_policy(app_id, p);
            let (st, body) = ask_door(&srv, &key, "m-1").await;
            assert_eq!(
                st,
                StatusCode::FORBIDDEN,
                "profile={profile:?} route={route:?}"
            );
            assert!(body.contains("security_profile_blocked"));
        }
    }
    assert_eq!(up.calls.load(Ordering::SeqCst), 0);
    // Under PrivateCloud, streaming chat completion on a new compat route streams live SSE with alias restoration.
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    state.update_config(|c| c.set_security_profile(SecurityProfile::PrivateCloud));
    let mut p = state.list_apps()[0].policy.clone();
    p.local_only = false;
    p.route = Some(DoorRoute::PrimeInference);
    state.set_app_policy(app_id, p);
    state.invalidate_models_cache(Some(DoorRoute::PrimeInference));
    let resp = client.post(format!("{}/v1/chat/completions", srv.base_url()))
        .header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json")
        .body(r#"{"model":"m-1","stream":true,"messages":[{"role":"user","content":"Email bob@example.com"}]}"#)
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    assert!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let sse = resp.text().await.unwrap();
    assert!(sse.contains("bob@example.com") && sse.contains("data: [DONE]"));
    srv.shutdown().await;
}

#[tokio::test]
async fn door_enforces_exact_target_capabilities_across_fallback_for_identical_model_ids() {
    struct CapMock {
        last_route: Mutex<Option<DoorRoute>>,
        fallback_supports_vision: bool,
    }
    impl UpstreamAdapter for CapMock {
        fn list_models<'a>(
            &'a self,
            route: DoorRoute,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                let vision = route == DoorRoute::Near && self.fallback_supports_vision;
                let ctx = if vision { 32768 } else { 4096 };
                let caps = if vision {
                    json!(["chat", "vision", "tools"])
                } else {
                    json!(["chat"])
                };
                Ok(serde_json::to_vec(&json!({"object": "list", "data": [{"id": "qwen3-vl:8b", "capabilities": caps, "context_length": ctx}]})).unwrap())
            })
        }
        fn complete<'a>(
            &'a self,
            route: DoorRoute,
            _body: Vec<u8>,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                *self.last_route.lock().unwrap() = Some(route);
                Ok(serde_json::to_vec(&json!({"id": "c1", "object": "chat.completion", "model": "qwen3-vl:8b", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "ok"}}]})).unwrap())
            })
        }
    }
    let img_body = json!({"model": "qwen3-vl:8b", "messages": [{"role": "user", "content": [{"type": "text", "text": "describe"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]});
    let cfg = CloakConfig {
        default_route: DoorRoute::Local,
        ..Default::default()
    };
    let mock = Arc::new(CapMock {
        last_route: Mutex::new(None),
        fallback_supports_vision: true,
    });
    let state = DoorState::new(cfg.clone(), SpendLedger::in_memory(), mock.clone());
    let app = state.create_app("VisionApp");
    state.set_app_policy(
        app.app.id,
        ConnectedAppPolicy {
            allowed_alternatives: vec![DoorRoute::Near],
            ..Default::default()
        },
    );
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let resp = client
        .post(format!("{}/v1/chat/completions", srv.base_url()))
        .header("Authorization", format!("Bearer {}", app.one_time_api_key))
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(&img_body).unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Near));
    srv.shutdown().await;

    let mock_none = Arc::new(CapMock {
        last_route: Mutex::new(None),
        fallback_supports_vision: false,
    });
    let state2 = DoorState::new(cfg, SpendLedger::in_memory(), mock_none.clone());
    let app2 = state2.create_app("VisionApp2");
    state2.set_app_policy(
        app2.app.id,
        ConnectedAppPolicy {
            allowed_alternatives: vec![DoorRoute::Near],
            ..Default::default()
        },
    );
    let srv2 = DoorServer::bind(state2, 0).await.unwrap();
    let resp2 = client
        .post(format!("{}/v1/chat/completions", srv2.base_url()))
        .header("Authorization", format!("Bearer {}", app2.one_time_api_key))
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(&img_body).unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), 422);
    assert!(
        resp2
            .text()
            .await
            .unwrap()
            .contains("unsupported_capability")
    );
    assert_eq!(*mock_none.last_route.lock().unwrap(), None);
    srv2.shutdown().await;
}

#[tokio::test]
async fn hermes_session_affinity_preserves_cache_control_and_routes_local_aux() {
    struct CaptureUpstream {
        calls: Mutex<Vec<(DoorRoute, String, Value)>>,
    }
    impl UpstreamAdapter for CaptureUpstream {
        fn list_models<'a>(
            &'a self,
            route: DoorRoute,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                let id = if route == DoorRoute::Local {
                    "qwen3-local:8b"
                } else {
                    "cloud-hermes"
                };
                let entry = if route == DoorRoute::Venice {
                    json!({"id": id, "pricing": {"input": 1.0, "output": 2.0}})
                } else {
                    json!({"id": id})
                };
                Ok(serde_json::to_vec(&json!({"object": "list", "data": [entry]})).unwrap())
            })
        }
        fn complete<'a>(
            &'a self,
            route: DoorRoute,
            body: Vec<u8>,
            identity: &'a str,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                self.calls
                    .lock()
                    .unwrap()
                    .push((route, identity.to_string(), parsed));
                Ok(serde_json::to_vec(&json!({
                    "id": "c-hermes", "object": "chat.completion", "model": "cloud-hermes",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "Ack [EMAIL_1]."}}]
                })).unwrap())
            })
        }
    }
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Venice;
    let up = Arc::new(CaptureUpstream {
        calls: Mutex::new(Vec::new()),
    });
    let state = DoorState::new(cfg, SpendLedger::in_memory(), up.clone());
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    let key = state.create_app("Hermes").one_time_api_key;
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let client = no_proxy_client();
    let req_a = json!({"model": "cloak", "messages": [{"role": "system", "content": [{"type": "text", "text": "System scaffold for alice@acme.example", "cache_control": {"type": "ephemeral"}}, {"type": "text", "text": "Dynamic tail"}]}, {"role": "user", "content": "Reply to alice@acme.example"}]});
    let r_a1 = post_door(
        &client,
        &srv,
        &key,
        "/v1/chat/completions",
        &[("X-Cloak-Session-Id", "hermes-session-a")],
        serde_json::to_vec(&req_a).unwrap(),
    )
    .await;
    assert_eq!(r_a1.status(), 200);
    assert!(
        r_a1.text()
            .await
            .unwrap()
            .contains("Ack alice@acme.example.")
    );

    let r_b1 = post_door(
        &client,
        &srv,
        &key,
        "/v1/chat/completions",
        &[("X-Cloak-Session-Id", "hermes-session-b")],
        r#"{"model":"cloak","messages":[{"role":"user","content":"Ping bob@beta.example"}]}"#,
    )
    .await;
    assert_eq!(r_b1.status(), 200);
    assert!(r_b1.text().await.unwrap().contains("Ack bob@beta.example."));

    assert_eq!(post_door(&client, &srv, &key, "/v1/chat/completions", &[("X-Cloak-Session-Id", "hermes-session-a")], r#"{"model":"cloak-local-only","messages":[{"role":"user","content":"Compress context"}]}"#).await.status(), 200);
    assert_eq!(
        post_door(
            &client,
            &srv,
            &key,
            "/v1/chat/completions",
            &[("X-Cloak-Route", "local")],
            r#"{"model":"cloak","messages":[{"role":"user","content":"Search local"}]}"#
        )
        .await
        .status(),
        200
    );

    {
        let calls = up.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        let sys_parts = calls[0].2["messages"][0]["content"]
            .as_array()
            .expect("content array must stay array");
        assert_eq!(sys_parts.len(), 2);
        assert_eq!(sys_parts[0]["cache_control"]["type"], "ephemeral");
        assert!(sys_parts[0]["text"].as_str().unwrap().contains("[EMAIL_1]"));
        assert!(
            !sys_parts[0]["text"]
                .as_str()
                .unwrap()
                .contains("alice@acme.example")
        );
        assert_ne!(
            calls[0].1, calls[1].1,
            "distinct X-Cloak-Session-Id sessions must use distinct Tor stream identities"
        );
        assert!(
            calls[1].2["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("[EMAIL_1]")
        );
        assert_eq!(calls[2].0, DoorRoute::Local);
        assert_eq!(calls[2].2["model"], "qwen3-local:8b");
        assert_eq!(calls[3].0, DoorRoute::Local);
    }
    srv.shutdown().await;
}

#[tokio::test]
async fn door_lean_local_prunes_tools_and_heals_malformed_local_tool_calls() {
    struct LocalToolMock {
        sent_tools: Mutex<Vec<String>>,
    }
    impl UpstreamAdapter for LocalToolMock {
        fn list_models<'a>(
            &'a self,
            _route: DoorRoute,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                Ok(
                    serde_json::to_vec(&json!({"object": "list", "data": [{"id": "qwen3-local"}]}))
                        .unwrap(),
                )
            })
        }
        fn complete<'a>(
            &'a self,
            _route: DoorRoute,
            body: Vec<u8>,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                let names: Vec<String> = parsed["tools"]
                    .as_array()
                    .unwrap_or(&vec![])
                    .iter()
                    .filter_map(|t| t["function"]["name"].as_str().map(ToString::to_string))
                    .collect();
                *self.sent_tools.lock().unwrap() = names;
                Ok(serde_json::to_vec(&json!({
                    "id": "c-heal", "object": "chat.completion", "model": "qwen3-local",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {
                        "role": "assistant",
                        "content": "Let me inspect.\n<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"src/lib.rs\",}}</tool_call>"
                    }}]
                })).unwrap())
            })
        }
    }
    let cfg = CloakConfig {
        default_route: DoorRoute::Local,
        ..Default::default()
    };
    let mock = Arc::new(LocalToolMock {
        sent_tools: Mutex::new(Vec::new()),
    });
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    let app = state.create_app("Claude Code");
    state.set_app_policy(
        app.app.id,
        ConnectedAppPolicy {
            local_only: true,
            lean_local_mode: true,
            ..Default::default()
        },
    );
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let req = json!({
        "model": "qwen3-local",
        "messages": [{"role": "user", "content": "Read lib.rs"}],
        "tools": [
            {"type": "function", "function": {"name": "bash"}},
            {"type": "function", "function": {"name": "read_file"}},
            {"type": "function", "function": {"name": "edit_file"}},
            {"type": "function", "function": {"name": "web_search", "description": "search web"}},
            {"type": "function", "function": {"name": "generate_image", "description": "gen img"}}
        ]
    });
    let resp = client
        .post(format!("{}/v1/chat/completions", srv.base_url()))
        .header("Authorization", format!("Bearer {}", app.one_time_api_key))
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(&req).unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(
        body["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "read_file"
    );
    assert_eq!(body["choices"][0]["message"]["content"], "Let me inspect.");
    {
        let sent = mock.sent_tools.lock().unwrap();
        assert_eq!(*sent, vec!["bash", "read_file", "edit_file"]);
    }
    srv.shutdown().await;
}

#[tokio::test]
async fn hermes_phase2_cached_tokens_and_remote_mcp_bridge_enforcement() {
    struct CachedUpstream;
    impl UpstreamAdapter for CachedUpstream {
        fn list_models<'a>(&'a self, _: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                Ok(serde_json::to_vec(&json!({
                    "object": "list",
                    "data": [{"id": "m1", "pricing": {"input": 1.0, "output": 2.0}}]
                }))
                .unwrap())
            })
        }
        fn complete<'a>(
            &'a self,
            _: DoorRoute,
            _: Vec<u8>,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
            Box::pin(async move {
                Ok(serde_json::to_vec(&json!({
                    "id": "c-cache", "object": "chat.completion", "model": "m1",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "OK"}}],
                    "usage": {"prompt_tokens": 1000, "completion_tokens": 50, "prompt_tokens_details": {"cached_tokens": 800}}
                })).unwrap())
            })
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let fake_key = format!("sk-proj-{}", "c".repeat(32));
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Venice;
    let state = DoorState::new(cfg, SpendLedger::in_memory(), Arc::new(CachedUpstream));
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    state.set_context_backend(Arc::new(StubContextBackend {
        dir: tmp.path().to_path_buf(),
        allow_library: true,
        leaked_snippet: Some(format!("Leaked {fake_key}")),
    }));
    let local_key = state.create_app("Hermes").one_time_api_key;
    let lease = cloak_core::create_hermes_remote_mcp_lease(
        tmp.path(),
        8742,
        "Cloud Agent",
        60,
        false,
        false,
        SecurityProfile::PrivateCloud,
        false,
    )
    .unwrap();
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = no_proxy_client();
    let hi_body = r#"{"model":"cloak","messages":[{"role":"user","content":"hi"}]}"#;

    // 1. Cached-token receipt plumbing + header
    let r = post_door(
        &client,
        &srv,
        &local_key,
        "/v1/chat/completions",
        &[],
        hi_body,
    )
    .await;
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.headers()
            .get("x-cloak-prompt-cache-hit-pct")
            .and_then(|v| v.to_str().ok()),
        Some("80")
    );
    let act = state.list_recent_activity();
    assert_eq!(act[0].cached_prompt_tokens, Some(800));
    assert!(act[0].summary.contains("800 cached (80%)"));
    // 1b. Worker Margin Guard on X-Cloak-Task-Id blocks over-margin paid cloud calls with HTTP 402!
    cloak_core::register_task_margin_budget(
        tmp.path(),
        "t-door-cap",
        1_000,
        1_000,
        Some("Claude Code"),
    )
    .unwrap();
    cloak_core::record_task_cloud_spend(tmp.path(), "t-door-cap", 100, Some("Claude Code"));
    let capped = post_door(
        &client,
        &srv,
        &local_key,
        "/v1/chat/completions",
        &[("X-Cloak-Task-Id", "t-door-cap")],
        hi_body,
    )
    .await;
    assert_eq!(capped.status(), 402);
    assert!(
        capped
            .text()
            .await
            .unwrap()
            .contains("task_margin_budget_exhausted")
    );

    // 2. Remote MCP token MUST be 403-rejected on LLM endpoints
    assert_eq!(
        post_door(
            &client,
            &srv,
            &lease.one_time_token,
            "/v1/chat/completions",
            &[],
            hi_body
        )
        .await
        .status(),
        403
    );

    // 3. Remote MCP token works on /v1/context/mcp, restricts tools, and scrubs outbound secrets!
    let list: Value = post_door(
        &client,
        &srv,
        &lease.one_time_token,
        "/v1/context/mcp",
        &[],
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    )
    .await
    .json()
    .await
    .unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"cloak_search_library")
            && !names.contains(&"cloak_get_memory")
            && !names.contains(&"cloak_tm_list_tasks")
    );

    let forbidden: Value = post_door(&client, &srv, &lease.one_time_token, "/v1/context/mcp", &[], r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cloak_get_memory","arguments":{}}}"#).await.json().await.unwrap();
    assert_eq!(
        forbidden["error"]["data"]["code"],
        "remote_mcp_tool_forbidden"
    );

    let search_txt = post_door(&client, &srv, &lease.one_time_token, "/v1/context/mcp", &[], r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cloak_search_library","arguments":{"query":"notes"}}}"#).await.text().await.unwrap();
    assert!(!search_txt.contains(&fake_key) && search_txt.contains("[REDACTED"));
    srv.shutdown().await;
}

#[tokio::test]
async fn health_check_models_skips_usage_counters_while_enforcing_auth_and_pause() {
    let state = DoorState::new(
        CloakConfig::default(),
        SpendLedger::in_memory(),
        Arc::new(MockUpstream::listing(&["m1", "m2"], &[])),
    );
    let created = state.create_app("Claude Code");
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let ok = verify_door_connection(srv.port(), Some(&created.one_time_api_key)).await;
    assert!(ok.ok && ok.status_code == 200 && ok.model_count == 2);
    let app_after = state
        .list_apps()
        .into_iter()
        .find(|a| a.id == created.app.id)
        .unwrap();
    assert!(app_after.requests == 0 && app_after.last_used.is_none());
    let bad = verify_door_connection(srv.port(), Some("cloak-invalid-key")).await;
    assert!(!bad.ok && bad.status_code == 401);
    let mut paused_policy = app_after.policy.clone();
    paused_policy.is_paused = true;
    state.set_app_policy(created.app.id, paused_policy);
    let paused = verify_door_connection(srv.port(), Some(&created.one_time_api_key)).await;
    assert!(!paused.ok && paused.status_code == 503);
    srv.shutdown().await;
}

#[tokio::test]
async fn wave3_cloak_auto_economy_routes_routine_local_and_escalates_complex_with_margin_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Near;
    cfg.smart_auto_failover = true;
    let mock = Arc::new(MockUpstream::listing(&["qwen3-coder"], &[]));
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    state.set_context_backend(Arc::new(StubContextBackend {
        dir: tmp.path().to_path_buf(),
        allow_library: false,
        leaked_snippet: None,
    }));
    let key = state.create_app("EconomyHarness").one_time_api_key;
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = no_proxy_client();

    let ask_eco = |hdrs: &'static [(&'static str, &'static str)], prompt: &str| {
        let body = serde_json::to_vec(&json!({"model": "cloak-auto-economy", "messages": [{"role": "user", "content": prompt}]})).unwrap();
        post_door(&client, &srv, &key, "/v1/chat/completions", hdrs, body)
    };
    let assert_eco = |r: reqwest::Response, dec: &str, route: DoorRoute| {
        assert_eq!(r.status(), 200);
        assert_eq!(
            r.headers()
                .get("x-cloak-economy-decision")
                .and_then(|v| v.to_str().ok()),
            Some(dec)
        );
        assert_eq!(*mock.last_route.lock().unwrap(), Some(route));
    };

    // 1. Routine turn -> $0 Local AI; 2. Complex retry -> Private Cloud (Near)
    assert_eco(
        ask_eco(&[], "Format this JSON and fix typo").await,
        "local",
        DoorRoute::Local,
    );
    assert_eco(ask_eco(&[("X-Cloak-Local-Retry", "1")], "Architect multi-file distributed consensus formal proof and security audit for race condition").await, "escalated", DoorRoute::Near);

    // 3. Exhausted Taskmarket Margin Guard -> local-fallback; 4. LocalOnly -> local
    cloak_core::register_task_margin_budget(
        tmp.path(),
        "tm-eco-cap",
        1_000,
        1_000,
        Some("EconomyHarness"),
    )
    .unwrap();
    cloak_core::record_task_cloud_spend(tmp.path(), "tm-eco-cap", 100, Some("EconomyHarness"));
    assert_eco(
        ask_eco(
            &[
                ("X-Cloak-Task-Id", "tm-eco-cap"),
                ("X-Cloak-Local-Retry", "2"),
            ],
            "Architect multi-file security audit",
        )
        .await,
        "local-fallback",
        DoorRoute::Local,
    );
    state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
    assert_eco(
        ask_eco(
            &[("X-Cloak-Local-Retry", "2")],
            "Architect multi-file security audit",
        )
        .await,
        "local",
        DoorRoute::Local,
    );
    srv.shutdown().await;
}

#[tokio::test]
async fn offline_session_enforced_blocks_cloud_door_routes() {
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::Near;
    cfg.offline_session_enforced = true;
    let mock = Arc::new(MockUpstream::new());
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    let key = state.create_app("OfflineCheck").one_time_api_key;
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let (st, body) = ask_door(&srv, &key, "cloak").await;
    assert_ne!(
        st,
        StatusCode::OK,
        "offline_session_enforced must block cloud Door routes: {body}"
    );
    assert!(
        body.contains("Offline Session"),
        "expected offline refusal reason, got: {body}"
    );
    assert!(
        mock.last_route.lock().unwrap().is_none(),
        "cloud upstream must not be called while offline"
    );
    state.update_config(|c| c.offline_session_enforced = false);
    let (st_ok, _) = ask_door(&srv, &key, "cloak").await;
    assert_eq!(st_ok, StatusCode::OK);
    srv.shutdown().await;
}

#[tokio::test]
async fn local_route_bypasses_neural_pii_while_cloud_route_fails_closed_without_detector() {
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.neural_pii = true;
    cfg.default_route = DoorRoute::Local;
    let mock = Arc::new(MockUpstream::new());
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    let key = state.create_app("NeuralLocalCheck").one_time_api_key;
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();

    // Local route must succeed even when neural_pii is enabled and no detector is attached.
    let (local_status, local_body) = ask_door(&srv, &key, "cloak-local").await;
    assert_eq!(
        local_status,
        StatusCode::OK,
        "local route must never fail 503 neural_pii_unavailable: {local_body}"
    );
    assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Local));

    // Cloud route with neural_pii enabled and no detector must still fail closed with 503.
    state.update_config(|c| c.default_route = DoorRoute::Near);
    let (cloud_status, cloud_body) = ask_door(&srv, &key, "cloak").await;
    assert_eq!(
        cloud_status,
        StatusCode::SERVICE_UNAVAILABLE,
        "cloud route must still fail closed: {cloud_body}"
    );
    assert!(
        cloud_body.contains("neural_pii_unavailable"),
        "expected neural_pii_unavailable, got: {cloud_body}"
    );

    // Switching cloud policy to degraded-regex-only permits cloud send with explicit degraded header.
    state.update_config(|c| c.firewall_snapshot.neural_pii_failure_policy_is_block = false);
    let client = no_proxy_client();
    let degraded = post_door(
        &client,
        &srv,
        &key,
        "/v1/chat/completions",
        &[],
        r#"{"model":"cloak","messages":[{"role":"user","content":"Email dev@private.org"}]}"#,
    )
    .await;
    assert_eq!(degraded.status(), 200);
    assert_eq!(
        degraded
            .headers()
            .get("x-cloak-privacy-mode")
            .and_then(|v| v.to_str().ok()),
        Some("degraded-regex-only")
    );
    srv.shutdown().await;
}

#[tokio::test]
async fn remote_mcp_response_scrubs_secrets_with_strict_redactor() {
    let tmp = tempfile::tempdir().unwrap();
    let aws_secret = format!("{}{}", "AKIA", "IOSFODNN7EXAMPLE");
    let backend: Arc<dyn ContextBackend> = Arc::new(StubContextBackend {
        dir: tmp.path().to_path_buf(),
        allow_library: true,
        leaked_snippet: Some(format!("Deploy key is {aws_secret}")),
    });
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "cloak_search_library",
            "arguments": { "query": "deploy" }
        }
    }))
    .unwrap();

    let (resp, redacted_count) = context_api::handle_mcp_jsonrpc_scoped(
        &backend,
        Uuid::new_v4(),
        "Remote Agent",
        &req,
        Some(&["cloak_search_library".to_string()]),
        true,
    )
    .await;
    assert!(
        redacted_count >= 1,
        "expected strict remote MCP scrubber to redact leaked AWS key"
    );
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(
        !text.contains(&aws_secret),
        "raw secret leaked in Remote MCP response: {text}"
    );
}

#[tokio::test]
async fn internal_project_agent_token_is_scoped_to_responses_with_policy_even_when_paused() {
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::LocalOnly);
    cfg.door_paused = true;
    let mock = Arc::new(MockUpstream::new());
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock.clone());
    let token = state.register_internal_project_agent_token();
    let srv = DoorServer::bind(state, 0).await.unwrap();
    let client = no_proxy_client();

    let wrong_endpoint = post_door(
        &client,
        &srv,
        &token,
        "/v1/chat/completions",
        &[("X-Cloak-Agent-Policy", "project_agent")],
        r#"{"model":"cloak-local","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(wrong_endpoint.status(), StatusCode::UNAUTHORIZED);

    let missing_policy = post_door(
        &client,
        &srv,
        &token,
        "/v1/responses",
        &[],
        r#"{"model":"cloak-local","input":"hi"}"#,
    )
    .await;
    assert_eq!(missing_policy.status(), StatusCode::UNAUTHORIZED);

    let substituted_model = post_door(
        &client,
        &srv,
        &token,
        "/v1/responses",
        &[("X-Cloak-Agent-Policy", "project_agent")],
        r#"{"model":"other-model","input":"hi"}"#,
    )
    .await;
    assert_eq!(substituted_model.status(), StatusCode::NOT_FOUND);

    let ok = post_door(
        &client,
        &srv,
        &token,
        "/v1/responses",
        &[("X-Cloak-Agent-Policy", "project_agent")],
        r#"{"model":"cloak-local","input":"hi"}"#,
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(*mock.last_route.lock().unwrap(), Some(DoorRoute::Local));
    srv.shutdown().await;
}

#[tokio::test]
async fn hermes_long_prompts_cloak_alias_and_pearl_strict_model_resolution() {
    // 1. effective_model resolves "cloak"/"cloak/cloak" on Tempo/zkAPI, rejects unknown models, and keeps Pearl strict (SM-03).
    let listed = vec!["provider/alpha".to_string(), "provider/beta".to_string()];
    assert_eq!(
        effective_model(DoorRoute::Tempo, &listed, None, "cloak", Some("provider/beta"), false, false).unwrap(),
        "provider/beta"
    );
    assert_eq!(
        effective_model(DoorRoute::Zkapi, &listed, None, "cloak/cloak", None, false, false).unwrap(),
        "provider/alpha"
    );
    assert_eq!(
        effective_model(DoorRoute::Tempo, &listed, None, "unknown/model", None, false, false).unwrap_err().status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        effective_model(DoorRoute::Pearl, &listed, None, "cloak", Some("provider/alpha"), false, false).unwrap_err().code,
        "pearl_model_not_found"
    );

    // 2. >10k-char prompts pass on Local & NEAR (non-rewording) and fail 413 on Venice (rewording).
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    let mock = Arc::new(MockUpstream::listing(&["m-1"], &[]));
    let state = DoorState::new(cfg, SpendLedger::in_memory(), mock);
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    let created = state.create_app("HermesLongPrompt");
    let (key, app_id) = (created.one_time_api_key, created.app.id);
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let client = no_proxy_client();
    let long_body = serde_json::to_vec(&json!({
        "model": "m-1",
        "messages": [{"role": "user", "content": "x".repeat(12_000)}]
    }))
    .unwrap();
    for (route, want) in [
        (DoorRoute::Local, StatusCode::OK),
        (DoorRoute::Near, StatusCode::OK),
        (DoorRoute::Venice, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let mut p = state.list_apps()[0].policy.clone();
        p.local_only = route == DoorRoute::Local;
        p.route = Some(route);
        state.set_app_policy(app_id, p);
        let r = post_door(&client, &srv, &key, "/v1/chat/completions", &[], long_body.clone()).await;
        assert_eq!(r.status(), want, "route={route:?}");
    }
    srv.shutdown().await;
}
