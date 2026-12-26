//! Pearl M6 Qualification: End-to-end deterministic mock HTTP/SSE conformance matrix
//! through live loopback `DoorServer` (`127.0.0.1`) and 6-tool `cloak_pearl_*` MCP dispatcher.

use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::body::to_bytes;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, CloakConfig, ContextPermissionScope, DoorRoute,
    PEARL_EU_BASE_URL, PEARL_MCP_TOOLS, PearlCatalogSnapshot, PearlConnectionProfile,
    PearlModelRecord, PearlPersistedState, PearlResidency, PermissionCheckOutcome, ProjectProfile,
    SecurityProfile, SpendLedger, save_pearl_state,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    handle_mcp_jsonrpc, handle_mcp_jsonrpc_scoped,
};
use cloak_door::{
    BoxFuture, DoorFailure, DoorServer, DoorState, IncrementalSseTranslator, StreamEvent,
    UpstreamAdapter,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Default)]
enum NextUpstreamBehavior {
    #[default]
    Ok,
    Fail(u16, &'static str, &'static str),
}

struct MatrixPearlUpstream {
    complete_calls: AtomicUsize,
    models_calls: AtomicUsize,
    next_behavior: Mutex<NextUpstreamBehavior>,
}

impl MatrixPearlUpstream {
    fn new() -> Self {
        Self {
            complete_calls: AtomicUsize::new(0),
            models_calls: AtomicUsize::new(0),
            next_behavior: Mutex::new(NextUpstreamBehavior::Ok),
        }
    }

    fn set_next(&self, behavior: NextUpstreamBehavior) {
        *self.next_behavior.lock().unwrap() = behavior;
    }
}

impl UpstreamAdapter for MatrixPearlUpstream {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.models_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            assert_eq!(route, DoorRoute::Pearl);
            Ok(serde_json::to_vec(&json!({
                "object": "list",
                "data": [
                    {
                        "id": "pearl/eu-coder-v2",
                        "context_length": 131072,
                        "max_output_tokens": 8192,
                        "pricing": {"input_per_million": 0.5, "output_per_million": 1.5}
                    }
                ]
            }))
            .unwrap())
        })
    }

    fn complete<'a>(
        &'a self,
        route: DoorRoute,
        body: Vec<u8>,
        _identity: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        self.complete_calls.fetch_add(1, Ordering::SeqCst);
        let behavior = self.next_behavior.lock().unwrap().clone();
        Box::pin(async move {
            assert_eq!(route, DoorRoute::Pearl);
            match behavior {
                NextUpstreamBehavior::Fail(status, code, msg) => Err(DoorFailure::new(
                    axum::http::StatusCode::from_u16(status).unwrap(),
                    code,
                    msg,
                )),
                NextUpstreamBehavior::Ok => {
                    let req: Value = serde_json::from_slice(&body).unwrap();
                    let model = req["model"].as_str().unwrap_or("pearl/eu-coder-v2");
                    Ok(serde_json::to_vec(&json!({
                        "id": "chatcmpl-m6-matrix",
                        "object": "chat.completion",
                        "created": 1_760_000_000,
                        "model": model,
                        "choices": [{
                            "index": 0,
                            "message": {"role": "assistant", "content": "Matrix OK"},
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 20, "completion_tokens": 8, "total_tokens": 28, "input_cache_read": 12}
                    }))
                    .unwrap())
                }
            }
        })
    }
}

#[test]
fn m6_e2e_split_utf8_sse_reasoning_cache_and_partial_eof() {
    let mut tr = IncrementalSseTranslator::new(
        "inference-eu.pearlresearch.ai",
        Some("pearl/eu-coder-v2".into()),
        None,
    );
    let payload = concat!(
        "data: {\"id\":\"m6-1\",\"model\":\"pearl/eu-coder-v2\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":{\"content\":\"思考中 🚀\"}},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"m6-1\",\"model\":\"pearl/eu-coder-v2\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Café 東京 ✅\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"m6-1\",\"model\":\"pearl/eu-coder-v2\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":64,\"completion_tokens\":16,\"input_cache_read\":40,\"completion_tokens_details\":{\"reasoning_tokens\":10}}}\n\n",
        "data: [DONE]\n\n"
    );

    // Feed 1 byte at a time to split every multi-byte UTF-8 sequence across chunk boundaries.
    let mut events = Vec::new();
    for b in payload.as_bytes() {
        events.extend(tr.push_bytes(&[*b]));
    }
    let reasoning: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ReasoningDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let content: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning, "思考中 🚀");
    assert_eq!(content, "Café 東京 ✅");
    let usage = events
        .iter()
        .find_map(|e| match e {
            StreamEvent::Completed { usage, .. } => usage.as_ref(),
            _ => None,
        })
        .expect("completed usage");
    assert_eq!(usage.cached_prompt_tokens, Some(40));
    assert_eq!(usage.reasoning_tokens, Some(10));

    // Premature EOF after tokens MUST NOT fabricate Completed; finish_eof must surface partial stream failure.
    let mut tr_eof = IncrementalSseTranslator::new(
        "inference-eu.pearlresearch.ai",
        Some("pearl/eu-coder-v2".into()),
        None,
    );
    let partial = "data: {\"id\":\"m6-2\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Halfway\"},\"finish_reason\":null}]}\n\n";
    let partial_events = tr_eof.push_bytes(partial.as_bytes());
    assert!(
        partial_events
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta { text } if text == "Halfway"))
    );
    let eof_events = tr_eof.finish_eof();
    assert!(
        !eof_events
            .iter()
            .any(|e| matches!(e, StreamEvent::Completed { .. })),
        "premature EOF must never emit Completed"
    );
}

#[tokio::test]
async fn m6_e2e_door_error_matrix_secret_block_unsupported_paths_and_profile_gates() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = Arc::new(MatrixPearlUpstream::new());
    let mut cfg = CloakConfig::default();
    cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    cfg.default_route = DoorRoute::Pearl;
    let state = DoorState::new(
        cfg,
        SpendLedger::open(Some(dir.path().join("spend.json")), 200),
        upstream.clone(),
    );
    state.set_context_backend(Arc::new(MatrixMcpBackend {
        data_dir: dir.path().to_path_buf(),
    }));
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    let pass = state.create_app("Pearl M6 Matrix").one_time_api_key;
    let server = DoorServer::bind(state.clone(), 0).await.unwrap();
    let base = server.base_url();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Unsupported OpenAI endpoints reject locally (404) BEFORE upstream sees any call,
    //    and /v1/embeddings NEVER routes to Pearl cloud (strictly local-only, 503 when local runner absent).
    for path in [
        "/v1/images/generations",
        "/v1/audio/speech",
        "/v1/batches",
        "/v1/assistants",
    ] {
        let resp = client
            .post(format!("{base}{path}"))
            .header("authorization", format!("Bearer {pass}"))
            .json(&json!({"model": "pearl/eu-coder-v2", "input": "test"}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "expected 404 rejection on unsupported endpoint {path}, got {}",
            resp.status()
        );
    }
    let emb_resp = client
        .post(format!("{base}/v1/embeddings"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({"model": "pearl/eu-coder-v2", "input": "test"}))
        .send()
        .await
        .unwrap();
    assert!(
        emb_resp.status() == StatusCode::FORBIDDEN
            || emb_resp.status() == StatusCode::SERVICE_UNAVAILABLE,
        "expected local-only refusal on /v1/embeddings, got {}",
        emb_resp.status()
    );
    assert_eq!(upstream.complete_calls.load(Ordering::SeqCst), 0);

    // 2. Privacy Shield blocks leaked sk-prl-infapi-* key pre-send without echoing raw key.
    let fake_key = "sk-prl-infapi-9876543210fedcba98765432";
    let secret_resp = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({
            "model": "pearl/eu-coder-v2",
            "messages": [{"role": "user", "content": format!("use key {fake_key}")}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(secret_resp.status(), StatusCode::BAD_REQUEST);
    let secret_body = secret_resp.text().await.unwrap();
    assert!(
        !secret_body.contains(fake_key),
        "error body must never echo raw Pearl API key"
    );
    assert_eq!(upstream.complete_calls.load(Ordering::SeqCst), 0);

    // 3. HTTP error matrix propagation (400, 401, 402, 429, 503) with zero silent fallback.
    for (status, code, msg) in [
        (400u16, "pearl_bad_request", "Invalid sampling parameter"),
        (401u16, "pearl_unauthorized", "Invalid Pearl key"),
        (
            402u16,
            "pearl_credit_exhausted",
            "Top up at platform.pearlresearch.ai",
        ),
        (429u16, "pearl_rate_limited", "Rate limit exceeded"),
        (503u16, "pearl_upstream_error", "Transient error"),
    ] {
        upstream.set_next(NextUpstreamBehavior::Fail(status, code, msg));
        let resp = client
            .post(format!("{base}/v1/chat/completions"))
            .header("authorization", format!("Bearer {pass}"))
            .json(&json!({
                "model": "pearl/eu-coder-v2",
                "messages": [{"role": "user", "content": "Hello"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status, "status mismatch for {code}");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["error"]["code"], code);
    }

    // 4. SecurityProfile::LocalOnly and AnonCloud fail closed with 403 before upstream is contacted.
    upstream.set_next(NextUpstreamBehavior::Ok);
    let before_profile_block = upstream.complete_calls.load(Ordering::SeqCst);
    for blocked_profile in [SecurityProfile::LocalOnly, SecurityProfile::AnonCloud] {
        state.update_config(|c| c.firewall_snapshot.security_profile = blocked_profile);
        let resp = client
            .post(format!("{base}/v1/chat/completions"))
            .header("authorization", format!("Bearer {pass}"))
            .json(&json!({
                "model": "pearl/eu-coder-v2",
                "messages": [{"role": "user", "content": "Should be blocked"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(
        upstream.complete_calls.load(Ordering::SeqCst),
        before_profile_block
    );

    // 5. Restoring PrivateCloud allows Pearl completion cleanly.
    state.update_config(|c| c.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud);
    let ok_resp = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({
            "model": "pearl/eu-coder-v2",
            "messages": [{"role": "user", "content": "Ready?"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_json: Value = ok_resp.json().await.unwrap();
    assert_eq!(ok_json["choices"][0]["message"]["content"], "Matrix OK");
}

struct MatrixMcpBackend {
    data_dir: PathBuf,
}

impl ContextBackend for MatrixMcpBackend {
    fn check_permission(
        &self,
        _: Uuid,
        _: &str,
        _: ContextPermissionScope,
    ) -> PermissionCheckOutcome {
        PermissionCheckOutcome::NeedsPrompt
    }
    fn prompt_user<'a>(
        &'a self,
        _: Uuid,
        _: &'a str,
        _: ContextPermissionScope,
        _: &'a str,
    ) -> BoxFuture<'a, ContextPermissionDecision> {
        Box::pin(async move {
            ContextPermissionDecision {
                allowed: true,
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
    fn taskmarket_data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }
    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
        Some((SecurityProfile::PrivateCloud, None, None))
    }
    fn offline_session_enforced(&self) -> bool {
        false
    }
    fn pearl_has_api_key(&self) -> bool {
        true
    }
}

async fn mcp_call(
    backend: &Arc<dyn ContextBackend>,
    app_id: Uuid,
    agent: &str,
    body: Value,
) -> Value {
    let resp = handle_mcp_jsonrpc(backend, app_id, agent, body.to_string().as_bytes()).await;
    serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn m6_e2e_all_six_pearl_mcp_tools_local_vs_remote_lease() {
    let dir = tempfile::tempdir().unwrap();
    let state = PearlPersistedState {
        profile: PearlConnectionProfile {
            residency: PearlResidency::EnterpriseEu,
            selected_model_id: Some("pearl/eu-coder-v2".into()),
            ..Default::default()
        },
        cached_catalog: Some(PearlCatalogSnapshot {
            residency: PearlResidency::EnterpriseEu,
            endpoint_origin: "inference-eu.pearlresearch.ai".into(),
            key_fingerprint_prefix: "aabbccddeeff".into(),
            fetched_at: chrono::Utc::now(),
            models: vec![PearlModelRecord {
                id: "pearl/eu-coder-v2".into(),
                owned_by: Some("pearl".into()),
                created: None,
                context_window: Some(131_072),
                max_output_tokens: Some(8_192),
                quantization: Some("fp8".into()),
                input_usd_per_mtok: Some(0.5),
                output_usd_per_mtok: Some(1.5),
                cached_input_usd_per_mtok: Some(0.1),
                capabilities: vec![],
                supported_parameters: vec![],
            }],
        }),
        recent_receipts: vec![],
        daily_spend: Default::default(),
        quarantined_corrupt_path: None,
    };
    save_pearl_state(dir.path(), &state).unwrap();
    let backend: Arc<dyn ContextBackend> = Arc::new(MatrixMcpBackend {
        data_dir: dir.path().to_path_buf(),
    });
    let app_id = Uuid::new_v4();

    // 1. tools/list exposes all 6 cloak_pearl_* MCP tools.
    let list = mcp_call(
        &backend,
        app_id,
        "M6 Agent",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in PEARL_MCP_TOOLS {
        assert!(
            names.contains(expected),
            "missing Pearl MCP tool {expected}"
        );
    }

    // 2. Local cloak_pearl_propose_run succeeds on EU endpoint.
    let prop = mcp_call(&backend, app_id, "M6 Agent", json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "cloak_pearl_propose_run", "arguments": {"model": "pearl/eu-coder-v2", "prompt": "Review diff"}}
    })).await;
    let prop_val = &prop["result"]["structuredContent"];
    assert_eq!(
        prop_val["endpoint"],
        format!("{PEARL_EU_BASE_URL}/chat/completions")
    );
    assert_eq!(prop_val["status"], "pendingHumanApproval");

    // 3. Remote lease is strictly blocked from cloak_pearl_propose_run even if listed.
    let allow = vec!["cloak_pearl_status".to_string()];
    let remote_req = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "cloak_pearl_propose_run", "arguments": {"model": "pearl/eu-coder-v2", "prompt": "hi"}}
    });
    let (remote_resp, _) = handle_mcp_jsonrpc_scoped(
        &backend,
        app_id,
        "Remote Agent",
        remote_req.to_string().as_bytes(),
        Some(&allow),
        true,
    )
    .await;
    let remote_denied: Value = serde_json::from_slice(
        &to_bytes(remote_resp.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(
        remote_denied.get("error").is_some(),
        "remote lease must never invoke cloak_pearl_propose_run"
    );

    // 4. cloak_pearl_validate_json returns Validated by Cloak; cloak_pearl_check_tool_call gates shell_exec.
    let val_res = mcp_call(
        &backend,
        app_id,
        "M6 Agent",
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": {"name": "cloak_pearl_validate_json", "arguments": {
                "schema": {"type": "object", "required": ["ok"]},
                "candidate": "{\"ok\":true}"
            }}
        }),
    )
    .await;
    let val_json = &val_res["result"]["structuredContent"];
    assert_eq!(val_json["valid"], true);
    assert_eq!(val_json["validatedBy"], "Cloak");

    let gate_res = mcp_call(&backend, app_id, "M6 Agent", json!({
        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {"name": "cloak_pearl_check_tool_call", "arguments": {"name": "shell_exec", "arguments": "{\"cmd\":\"ls\"}"}}
    })).await;
    let gate_json = &gate_res["result"]["structuredContent"];
    assert_eq!(gate_json["riskTier"], "highRisk");
    assert_eq!(gate_json["decision"]["decision"], "pendingHumanApproval");
}
