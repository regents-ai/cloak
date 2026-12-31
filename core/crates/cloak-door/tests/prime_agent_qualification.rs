//! End-to-end Prime Agent connector qualification suite against live `DoorServer` + `AgentAutoWirer`.

use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};
use axum::http::StatusCode;
use cloak_core::{AgentAutoWirer, CloakConfig, DetectedCodingTool, DoorRoute, PrimeModelProfile, RedactionMap, SecurityProfile, SpendLedger, TargetShell};
use cloak_door::{DoorFailure, DoorServer, DoorState, IncrementalSseTranslator, StreamEvent, UpstreamAdapter, encode_openai_sse_chunk};
use futures_core::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc;

struct PrimeQualUpstream { cloud_calls: AtomicUsize, fail_mode: Mutex<Option<&'static str>>, seen_bodies: Mutex<Vec<Value>> }
impl PrimeQualUpstream { fn new() -> Self { Self { cloud_calls: AtomicUsize::new(0), fail_mode: Default::default(), seen_bodies: Default::default() } } }

impl UpstreamAdapter for PrimeQualUpstream {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move { Ok(serde_json::to_vec(&json!({"object":"list","data":[{"id": if route == DoorRoute::Local { "qwen35-4b-vmlx" } else { "qwen/qwen3-235b-a22b" }}]})).unwrap()) })
    }
    fn complete<'a>(&'a self, route: DoorRoute, body: Vec<u8>, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            if route.is_cloud() { self.cloud_calls.fetch_add(1, Ordering::SeqCst); }
            let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            self.seen_bodies.lock().unwrap().push(req.clone());
            if let Some("429") = *self.fail_mode.lock().unwrap() { return Err(DoorFailure::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Provider rate limited.")); }
            let msgs = req["messages"].as_array().cloned().unwrap_or_default();
            let reply = if let Some(out) = msgs.iter().find(|m| m["role"] == "tool").and_then(|m| m["content"].as_str()) {
                json!({"id":"c-t2","object":"chat.completion","model":"qwen/qwen3-235b-a22b","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","reasoning_content":"Verified.","content":format!("Final: {out}")}}]})
            } else if req["tools"][0]["function"]["name"] == "run_py" {
                json!({"id":"c-t1","object":"chat.completion","model":"qwen/qwen3-235b-a22b","choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"run_py","arguments":"{\"code\":\"print(2+2)\"}"}}]}}]})
            } else {
                json!({
                    "id":"c-text", "object":"chat.completion", "model":"qwen/qwen3-235b-a22b",
                    "choices":[{"index":0, "finish_reason":"stop", "message":{"role":"assistant", "content":"Ready."}}]
                })
            };
            Ok(serde_json::to_vec(&reply).unwrap())
        })
    }
    fn complete_stream<'a>(&'a self, route: DoorRoute, body: Vec<u8>, _: &'a str, map: Option<RedactionMap>) -> BoxFuture<'a, Result<mpsc::Receiver<StreamEvent>, DoorFailure>> {
        Box::pin(async move {
            if route.is_cloud() { self.cloud_calls.fetch_add(1, Ordering::SeqCst); }
            if let Some("429") = *self.fail_mode.lock().unwrap() { return Err(DoorFailure::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Provider rate limited.")); }
            self.seen_bodies.lock().unwrap().push(serde_json::from_slice(&body).unwrap_or(Value::Null));
            let (tx, rx) = mpsc::channel(32);
            let hang = *self.fail_mode.lock().unwrap() == Some("cancel_midstream");
            tokio::spawn(async move {
                let mut tr = IncrementalSseTranslator::new("api.pinference.ai", Some("qwen/qwen3-235b-a22b".into()), map);
                let chunks = [
                    "data: {\"id\":\"s1\",\"model\":\"qwen/qwen3-235b-a22b\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Plan for [EM\"}}]}\n\n",
                    "data: {\"id\":\"s1\",\"model\":\"qwen/qwen3-235b-a22b\",\"choices\":[{\"delta\":{\"reasoning_content\":\"AIL_1]\"}}]}\n\n",
                    "data: {\"id\":\"s1\",\"model\":\"qwen/qwen3-235b-a22b\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_frag\",\"type\":\"function\",\"function\":{\"name\":\"run_py\",\"arguments\":\"\"}}]}}]}\n\n",
                    "data: {\"id\":\"s1\",\"model\":\"qwen/qwen3-235b-a22b\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"cmd\\\":\\\"py\"}}]}}]}\n\n",
                    "data: {\"id\":\"s1\",\"model\":\"qwen/qwen3-235b-a22b\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"thon\\\",\\\"to\\\":\\\"[EM\"}}]}}]}\n\n",
                    "data: {\"id\":\"s1\",\"model\":\"qwen/qwen3-235b-a22b\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"AIL_1]\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ];
                for (i, c) in chunks.iter().enumerate() {
                    for ev in tr.push_bytes(c.as_bytes()) { if tx.send(ev).await.is_err() { return; } }
                    if hang && i == 2 { tokio::time::sleep(std::time::Duration::from_secs(5)).await; }
                }
            });
            Ok(rx)
        })
    }
}

#[tokio::test]
async fn prime_agent_end_to_end_qualification_suite() {
    let home_dir = tempfile::tempdir().unwrap();
    let (home, up) = (home_dir.path(), Arc::new(PrimeQualUpstream::new()));
    let mut cfg = CloakConfig::default();
    cfg.set_security_profile(SecurityProfile::PrivateCloud);
    cfg.default_route = DoorRoute::PrimeInference;
    cfg.chat_models.insert(DoorRoute::PrimeInference, "qwen/qwen3-235b-a22b".into());
    let state = DoorState::new(cfg.clone(), SpendLedger::in_memory(), up.clone());
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t.into_iter().map(|s| format!("REWORDED:{s}")).collect()) })));
    let created = state.create_app("Prime Agent");
    let (key, app_id) = (created.one_time_api_key, created.app.id);
    let mut pol = state.list_apps()[0].policy.clone();
    pol.local_only = false;
    // This sample intentionally sends the second turn's tool output to the simulated cloud provider.
    pol.local_tool_results = false;
    pol.route = Some(DoorRoute::PrimeInference);
    state.set_app_policy(app_id, pol);
    let srv = DoorServer::bind(state.clone(), 0).await.unwrap();
    let openai_url = format!("{}/v1", srv.base_url());
    let tool = DetectedCodingTool { id: "prime-agent".into(), name: "Prime Agent".into(), path: "/usr/local/bin/prime-agent".into(), wired: false, wsl: false };
    let prof = PrimeModelProfile::from_config(&cfg, Some(DoorRoute::PrimeInference), false);
    AgentAutoWirer::wire_with_options(&tool, &srv.base_url(), &openai_url, &key, home, None, TargetShell::Unix, Some(&prof)).unwrap();
    let m0 = &serde_json::from_slice::<Value>(&std::fs::read(home.join(".prime/agent/models.json")).unwrap()).unwrap()["providers"]["cloak"]["models"][0];
    assert!(m0["contextWindow"].as_u64().unwrap() >= 4_096 && m0["maxTokens"].as_u64().unwrap() >= 256);
    assert_eq!((m0["compat"]["supportsStore"].as_bool(), m0["compat"]["sendSessionAffinityHeaders"].as_bool()), (Some(false), Some(false)));

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let post = |body: Value| client.post(format!("{openai_url}/chat/completions")).header("Authorization", format!("Bearer {key}")).header("Content-Type", "application/json").body(body.to_string()).send();
    assert_eq!(post(json!({"model":"cloak","store":true,"messages":[{"role":"user","content":"hi"}]})).await.unwrap().status(), 400);

    let sse = post(json!({"model":"cloak","stream":true,"tools":[{"type":"function","function":{"name":"run_py","parameters":{"type":"object"}}}],"messages":[{"role":"user","content":"Run script for alice@example.com"}]})).await.unwrap().text().await.unwrap();
    let (mut reasoning, mut tc_ids, mut tc_names, mut tc_args, mut saw_tc_finish) = (String::new(), Vec::new(), Vec::new(), String::new(), false);
    for line in sse.lines().filter_map(|l| l.strip_prefix("data: ")).filter(|d| *d != "[DONE]") {
        let ch = &serde_json::from_str::<Value>(line).unwrap()["choices"][0];
        if ch["finish_reason"].as_str() == Some("tool_calls") { saw_tc_finish = true; }
        if let Some(r) = ch["delta"]["reasoning_content"].as_str() { reasoning.push_str(r); }
        for tc in ch["delta"]["tool_calls"].as_array().into_iter().flatten() {
            assert_eq!(tc["index"].as_u64(), Some(0));
            if let Some(id) = tc.get("id") { assert!(!id.is_null()); tc_ids.push(id.as_str().unwrap().to_string()); }
            if let Some(n) = tc["function"].get("name") { assert!(!n.is_null()); tc_names.push(n.as_str().unwrap().to_string()); }
            if let Some(a) = tc["function"].get("arguments").and_then(Value::as_str) { tc_args.push_str(a); }
        }
    }
    assert_eq!((tc_ids.as_slice(), tc_names.as_slice(), saw_tc_finish, reasoning.as_str()), (&["call_frag".to_string()][..], &["run_py".to_string()][..], true, "Plan for alice@example.com"));
    let parsed_args: Value = serde_json::from_str(&tc_args).expect("reassembled fragmented JSON");
    assert_eq!((parsed_args["cmd"].as_str(), parsed_args["to"].as_str()), (Some("python"), Some("[EMAIL_1]")));

    let t1: Value = post(json!({"model":"cloak","tools":[{"type":"function","function":{"name":"run_py"}}],"messages":[{"role":"user","content":"Compute 2+2"}]})).await.unwrap().json().await.unwrap();
    assert_eq!(t1["choices"][0]["finish_reason"].as_str(), Some("tool_calls"));
    let t2: Value = post(json!({"model":"cloak","messages":[{"role":"user","content":"Compute 2+2"},{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"run_py","arguments":"{\"code\":\"print(2+2)\"}"}}]},{"role":"tool","tool_call_id":"call_1","content":"{\"stdout\":\"4\"}"}]})).await.unwrap().json().await.unwrap();
    assert_eq!(t2["choices"][0]["message"]["content"].as_str(), Some("Final: {\"stdout\":\"4\"}"));
    assert_eq!(up.seen_bodies.lock().unwrap().last().unwrap()["messages"][2]["content"].as_str(), Some("{\"stdout\":\"4\"}"));

    *up.fail_mode.lock().unwrap() = Some("429");
    assert_eq!(post(json!({"model":"cloak","stream":true,"messages":[{"role":"user","content":"retry"}]})).await.unwrap().status(), 429);
    *up.fail_mode.lock().unwrap() = Some("cancel_midstream");
    let mut mid = post(json!({"model":"cloak","stream":true,"messages":[{"role":"user","content":"cancel"}]})).await.unwrap();
    let _ = mid.chunk().await.unwrap(); drop(mid);
    *up.fail_mode.lock().unwrap() = None;
    assert_eq!(post(json!({"model":"cloak","messages":[{"role":"user","content":"after cancel"}]})).await.unwrap().status(), 200);

    let before_cloud = up.cloud_calls.load(Ordering::SeqCst);
    state.update_config(|c| c.set_security_profile(SecurityProfile::LocalOnly));
    let mut pol2 = state.list_apps()[0].policy.clone(); pol2.allowed_alternatives = vec![DoorRoute::Near, DoorRoute::PrimeInference];
    state.set_app_policy(app_id, pol2);
    let local_prof = PrimeModelProfile::from_config(&state.config(), Some(DoorRoute::PrimeInference), false);
    assert!(AgentAutoWirer::sync_prime_agent_profile(&openai_url, &local_prof, home, None).unwrap());
    let synced: Value = serde_json::from_slice(&std::fs::read(home.join(".prime/agent/models.json")).unwrap()).unwrap();
    assert_eq!((synced["providers"]["cloak"]["apiKey"].as_str(), synced["providers"]["cloak"]["models"][0]["contextWindow"].as_u64()), (Some(key.as_str()), Some(32_768)));
    let blocked = post(json!({"model":"cloak","messages":[{"role":"user","content":"escape"}]})).await.unwrap();
    assert_eq!(blocked.status(), 403); assert!(blocked.text().await.unwrap().contains("security_profile_blocked"));
    assert_eq!(up.cloud_calls.load(Ordering::SeqCst), before_cloud);
    let cont = encode_openai_sse_chunk("m", &StreamEvent::ToolCallDelta { index: 0, id: None, name: None, arguments_delta: "}".into() }).unwrap();
    assert!(!cont.contains("\"id\"") && !cont.contains("\"name\"") && cont.contains("\"arguments\":\"}\""));
    srv.shutdown().await;
}
