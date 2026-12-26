use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use axum::body::to_bytes;
use cloak_core::{
    AiProfileCategory, AiProfileEntry, CloakConfig, ContextPermissionScope, DoorRoute,
    NormalizedTokenUsage, PEARL_EU_BASE_URL, PEARL_GLOBAL_BASE_URL, PearlResidency,
    PermissionCheckOutcome, ProjectProfile, SecurityProfile, SmartPrivatePreset, SpendLedger,
};
use cloak_door::context_api::{
    ContextBackend, ContextMemorySnapshot, ContextPermissionDecision, ContextSearchHit,
    handle_mcp_jsonrpc, handle_mcp_jsonrpc_scoped,
};
use cloak_door::{
    BoxFuture, CloudRouteSettings, DoorFailure, DoorServer, DoorState, IncrementalSseTranslator,
    OpenAiCompatHooks, PearlHooks, ProviderHealth, RoutingOutcomeKind, StreamEvent,
    UpstreamAdapter, classify_routing_outcome, compat_postprocess, compat_prepare_request,
    encode_openai_sse_chunk,
};
use serde_json::{Value, json};
use uuid::Uuid;

#[test]
fn sm01_sse_parses_structured_reasoning_and_preserves_cache_usage() {
    let mut tr = IncrementalSseTranslator::new("inference.pearlresearch.ai", Some("pearl/r1".into()), None);
    let sse = concat!(
        "data: {\"id\":\"chatcmpl-1\",\"model\":\"pearl/r1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":{\"text\":\"step 1\"}},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"model\":\"pearl/r1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_text\":\" step 2\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"model\":\"pearl/r1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Final answer\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"model\":\"pearl/r1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"model\":\"pearl/r1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":{}},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":25,\"input_cache_read\":80,\"completion_tokens_details\":{\"reasoning_tokens\":15}}}\n\n",
        "data: [DONE]\n\n"
    );
    let events = tr.push_bytes(sse.as_bytes());
    let reasoning: String = events.iter().filter_map(|e| match e {
        StreamEvent::ReasoningDelta { text } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(reasoning, "step 1 step 2");

    let text: String = events.iter().filter_map(|e| match e {
        StreamEvent::TextDelta { text } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(text, "Final answer");

    let completed = events.iter().find_map(|e| match e {
        StreamEvent::Completed { usage, .. } => usage.as_ref(),
        _ => None,
    }).expect("completed event with usage");
    assert_eq!(completed.prompt_tokens, Some(100));
    assert_eq!(completed.completion_tokens, Some(25));
    assert_eq!(completed.cached_prompt_tokens, Some(80));
    assert_eq!(completed.reasoning_tokens, Some(15));

    let encoded = encode_openai_sse_chunk(
        "pearl/r1",
        &StreamEvent::Completed {
            finish_reason: "stop".into(),
            usage: Some(NormalizedTokenUsage {
                prompt_tokens: Some(100),
                completion_tokens: Some(25),
                cached_prompt_tokens: Some(80),
                reasoning_tokens: Some(15),
                ..Default::default()
            }),
            cost: None,
            tool_calls: Vec::new(),
        },
    ).expect("encoded completed chunk");
    assert!(encoded.contains("\"cached_tokens\":80"));
    assert!(encoded.contains("\"reasoning_tokens\":15"));
}

#[test]
fn sm07_failover_word_boundaries_and_pearl_no_fallback_on_402_429() {
    let benign = classify_routing_outcome(DoorRoute::OpenRouter, "http_4040_custom_err", None, false);
    assert_eq!(benign.kind, RoutingOutcomeKind::Unavailable);
    let parser = classify_routing_outcome(DoorRoute::OpenRouter, "v401_parser_issue", None, false);
    assert_eq!(parser.kind, RoutingOutcomeKind::Unavailable);

    let pearl_402 = classify_routing_outcome(DoorRoute::Pearl, "pearl_credit_exhausted", None, false);
    assert_eq!(pearl_402.kind, RoutingOutcomeKind::FundingRequired);
    assert!(!pearl_402.allows_fallback);

    let pearl_429 = classify_routing_outcome(DoorRoute::Pearl, "pearl_rate_limited", Some(5), false);
    assert_eq!(pearl_429.kind, RoutingOutcomeKind::TemporarilyBusy);
    assert!(!pearl_429.allows_fallback);
    assert_eq!(pearl_429.cooldown_secs, 5);

    // Watchdog P1 regression: Pearl MUST NEVER allow fallback on Unavailable, Tor error, 5xx, or unknown vendor codes.
    for code in ["pearl_upstream_error", "pearl_tor_required", "http_503", "totally_unknown_vendor_err"] {
        let out = classify_routing_outcome(DoorRoute::Pearl, code, None, false);
        assert!(!out.allows_fallback, "expected allows_fallback == false for Pearl on '{code}'");
    }
    let health = ProviderHealth::default();
    let now = Instant::now();
    assert!(health.failover(DoorRoute::Pearl, SmartPrivatePreset::Coding, SecurityProfile::PrivateCloud, now).is_empty());
    assert!(!health.plan(SmartPrivatePreset::Coding, SecurityProfile::PrivateCloud, |_| true, now).contains(&DoorRoute::Pearl));
}

#[test]
fn pearl_compat_hooks_residency_body_prep_and_error_postprocess() {
    let eu_settings = CloudRouteSettings {
        pearl_residency: PearlResidency::EnterpriseEu,
        ..Default::default()
    };
    let req_body = json!({
        "model": "pearl/eu-1",
        "messages": [
            {"role": "assistant", "content": "prev", "reasoning": "drop me"},
            {"role": "user", "content": [{"type": "text", "text": "look"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}
        ],
        "tools": [
            {"type": "function", "function": {"name": "z_tool"}},
            {"type": "function", "function": {"name": "a_tool"}}
        ]
    });
    let prepared = compat_prepare_request(DoorRoute::Pearl, &eu_settings, "/chat/completions", "POST", Some(req_body)).unwrap();
    assert_eq!(prepared.url, format!("{PEARL_EU_BASE_URL}/chat/completions"));
    let body = prepared.body.unwrap();
    assert!(body["messages"][0].get("reasoning").is_none());
    assert_eq!(body["tools"][0]["function"]["name"], "a_tool");

    let bad_img = json!({
        "model": "pearl/eu-1",
        "messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "https://example.com/a.png"}}]}]
    });
    assert!(compat_prepare_request(DoorRoute::Pearl, &eu_settings, "/chat/completions", "POST", Some(bad_img)).is_err());

    let err_302 = compat_postprocess(DoorRoute::Pearl, &eu_settings, 302, false, b"").unwrap_err();
    assert_eq!(err_302.code, "pearl_redirect_refused");
    let err_402 = compat_postprocess(DoorRoute::Pearl, &eu_settings, 402, false, br#"{"error":{"message":"no credits"}}"#).unwrap_err();
    assert_eq!(err_402.code, "pearl_credit_exhausted");

    // Watchdog P1 regression: PearlHooks::validate_url enforces strict residency isolation & custom HTTPS support.
    let global_hooks = PearlHooks::default();
    assert_eq!(global_hooks.base_url(), PEARL_GLOBAL_BASE_URL);
    assert!(global_hooks.validate_url(&format!("{PEARL_GLOBAL_BASE_URL}/models")).is_ok());
    assert!(global_hooks.validate_url(&format!("{PEARL_EU_BASE_URL}/models")).is_err());

    let eu_hooks = PearlHooks { residency: PearlResidency::EnterpriseEu, custom_base_url: None };
    assert!(eu_hooks.validate_url(&format!("{PEARL_EU_BASE_URL}/chat/completions")).is_ok());
    assert!(eu_hooks.validate_url(&format!("{PEARL_GLOBAL_BASE_URL}/chat/completions")).is_err());

    let custom_hooks = PearlHooks {
        residency: PearlResidency::EnterpriseCustom,
        custom_base_url: Some("https://eu-proxy.pearl.example.com/v1".into()),
    };
    assert!(custom_hooks.validate_url("https://eu-proxy.pearl.example.com/v1/chat/completions").is_ok());
    assert!(custom_hooks.validate_url("https://eu-proxy.pearl.example.com/v1/evil/models").is_err());
    assert!(custom_hooks.validate_url(&format!("{PEARL_GLOBAL_BASE_URL}/models")).is_err());
}

struct MockPearlUpstream {
    model_calls: AtomicUsize,
    second_catalog_enabled: AtomicUsize,
}

impl UpstreamAdapter for MockPearlUpstream {
    fn list_models<'a>(&'a self, route: DoorRoute) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        let count = self.model_calls.fetch_add(1, Ordering::SeqCst);
        let enable_second = self.second_catalog_enabled.load(Ordering::SeqCst) > 0;
        Box::pin(async move {
            assert_eq!(route, DoorRoute::Pearl);
            let payload = if count == 0 && !enable_second {
                json!({"object": "list", "data": [{"id": "pearl/v1", "pricing": {"input": "Infinity", "output": 1.0}}]})
            } else {
                json!({"object": "list", "data": [{"id": "pearl/v1"}, {"id": "pearl/v2", "pricing": {"input": 0.5, "output": 1.5}}]})
            };
            Ok(serde_json::to_vec(&payload).unwrap())
        })
    }

    fn complete<'a>(&'a self, route: DoorRoute, body: Vec<u8>, _identity: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DoorFailure>> {
        Box::pin(async move {
            assert_eq!(route, DoorRoute::Pearl);
            let req: Value = serde_json::from_slice(&body).unwrap();
            let model = req["model"].as_str().unwrap_or("unknown");
            Ok(serde_json::to_vec(&json!({
                "id": "chatcmpl-pearl-test",
                "object": "chat.completion",
                "created": 1_760_000_000,
                "model": model,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": format!("ok:{model}")}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 12, "completion_tokens": 6, "total_tokens": 18, "input_cache_read": 4}
            })).unwrap())
        })
    }
}

#[tokio::test]
async fn sm03_sm04_pearl_zero_fallback_one_shot_refresh_and_legacy_completions() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = Arc::new(MockPearlUpstream {
        model_calls: AtomicUsize::new(0),
        second_catalog_enabled: AtomicUsize::new(0),
    });
    let mut cfg = CloakConfig::default();
    cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    cfg.default_route = DoorRoute::Pearl;
    let state = DoorState::new(cfg, SpendLedger::open(Some(dir.path().join("spend.json")), 200), upstream.clone());
    state.set_context_backend(Arc::new(OfflinePearlMcpBackend {
        dir: dir.path().to_path_buf(),
        profile: SecurityProfile::PrivateCloud,
        offline: false,
    }));
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    let pass = state.create_app("OpenCode Pearl Test").one_time_api_key;
    let server = DoorServer::bind(state, 0).await.unwrap();
    let base = server.base_url();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Missing model returns 404 pearl_model_not_found after 1-shot catalog refresh (NEVER substitutes pearl/v1!).
    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({"model": "pearl/does-not-exist", "messages": [{"role": "user", "content": "hi"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
    let parsed: Value = resp.json().await.unwrap();
    assert_eq!(parsed["error"]["code"], "pearl_model_not_found");
    assert_eq!(upstream.model_calls.load(Ordering::SeqCst), 2, "initial fetch + 1-shot refresh");

    // 2. Newly listed model `pearl/v2` succeeds on POST /v1/completions via Door translation.
    upstream.second_catalog_enabled.store(1, Ordering::SeqCst);
    let resp2 = client
        .post(format!("{base}/v1/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({"model": "pearl/v2", "prompt": "Hello legacy completion"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), reqwest::StatusCode::OK);
    let parsed2: Value = resp2.json().await.unwrap();
    assert_eq!(parsed2["object"], "text_completion");
    assert_eq!(parsed2["choices"][0]["text"], "ok:pearl/v2");

    // 3. Watchdog P1 regression: malformed JSON or empty/missing prompt on POST /v1/completions returns HTTP 400.
    let bad_json = client
        .post(format!("{base}/v1/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .header("content-type", "application/json")
        .body("{not-valid-json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_json.status(), reqwest::StatusCode::BAD_REQUEST);

    let empty_prompt = client
        .post(format!("{base}/v1/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({"model": "pearl/v2", "prompt": "   "}))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_prompt.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. Next-release AC-11/AC-02: Door rejects vision images or unsupported top_k/min_p/reasoning on text-only Pearl models pre-charge (HTTP 422 pearl_unsupported_control).
    let unsupported_vision = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({
            "model": "pearl/v2",
            "messages": [{"role": "user", "content": [{"type": "text", "text": "describe"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unsupported_vision.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let unsupported_vision_json: Value = unsupported_vision.json().await.unwrap();
    assert_eq!(unsupported_vision_json["error"]["code"], "pearl_unsupported_control");

    let unsupported_topk = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({
            "model": "pearl/v2",
            "messages": [{"role": "user", "content": "hi"}],
            "top_k": 40
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unsupported_topk.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let unsupported_topk_json: Value = unsupported_topk.json().await.unwrap();
    assert_eq!(unsupported_topk_json["error"]["code"], "pearl_unsupported_control");

    server.shutdown().await;
}

struct OfflinePearlMcpBackend {
    dir: PathBuf,
    profile: SecurityProfile,
    offline: bool,
}

impl ContextBackend for OfflinePearlMcpBackend {
    fn check_permission(&self, _: Uuid, _: &str, _: ContextPermissionScope) -> PermissionCheckOutcome {
        PermissionCheckOutcome::NeedsPrompt
    }
    fn prompt_user<'a>(&'a self, _: Uuid, _: &'a str, _: ContextPermissionScope, _: &'a str) -> BoxFuture<'a, ContextPermissionDecision> {
        Box::pin(async move {
            ContextPermissionDecision { allowed: true, duration: None, allowed_profile_categories: vec![] }
        })
    }
    fn record_grant_and_consume(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &ContextPermissionDecision) -> Result<Vec<AiProfileCategory>, String> { Ok(vec![]) }
    fn record_denial(&self, _: Uuid, _: &str, _: ContextPermissionScope, _: &str) {}
    fn read_profile(&self, _: Option<&[AiProfileCategory]>) -> Vec<AiProfileEntry> { vec![] }
    fn read_memory(&self) -> ContextMemorySnapshot { ContextMemorySnapshot { user_md: String::new(), memory_md: String::new() } }
    fn read_projects(&self) -> Vec<ProjectProfile> { vec![] }
    fn search_library(&self, _: &str, _: usize) -> Vec<ContextSearchHit> { vec![] }
    fn taskmarket_data_dir(&self) -> PathBuf { self.dir.clone() }
    fn taskmarket_runtime_context(&self) -> Option<(SecurityProfile, Option<u16>, Option<String>)> {
        Some((self.profile, None, None))
    }
    fn offline_session_enforced(&self) -> bool { self.offline }
    fn pearl_has_api_key(&self) -> bool { true }
}

#[tokio::test]
async fn watchdog_pearl_mcp_enforces_offline_session_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let backend: Arc<dyn ContextBackend> = Arc::new(OfflinePearlMcpBackend {
        dir: dir.path().to_path_buf(),
        profile: SecurityProfile::PrivateCloud,
        offline: true,
    });

    // 1. Strict Offline Session blocks cloak_pearl_propose_run fail-closed with 403 / network_gate_blocked.
    let propose_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "cloak_pearl_propose_run",
            "arguments": {"model": "pearl/v1", "prompt": "Summarize"}
        }
    });
    let resp = handle_mcp_jsonrpc(&backend, Uuid::nil(), "agent", propose_req.to_string().as_bytes()).await;
    let body: Value = serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(body["error"]["data"]["code"], json!("network_gate_blocked"));

    // 2. Strict Offline Session blocks remote-lease cloak_pearl_* tools fail-closed with network_gate_blocked.
    let status_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "cloak_pearl_status", "arguments": {}}
    });
    let allow = vec!["cloak_pearl_status".to_string()];
    let (remote_resp, _) = handle_mcp_jsonrpc_scoped(
        &backend, Uuid::nil(), "remote-agent", status_req.to_string().as_bytes(), Some(&allow), true,
    ).await;
    let remote_body: Value = serde_json::from_slice(&to_bytes(remote_resp.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(remote_body["error"]["data"]["code"], json!("network_gate_blocked"));

    // 3. Local cloak_pearl_status honestly reports offlineSessionEnforced = true and allowedBySecurityProfile = false.
    let local_resp = handle_mcp_jsonrpc(&backend, Uuid::nil(), "agent", status_req.to_string().as_bytes()).await;
    let local_body: Value = serde_json::from_slice(&to_bytes(local_resp.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(local_body["result"]["structuredContent"]["offlineSessionEnforced"], json!(true));
    assert_eq!(local_body["result"]["structuredContent"]["allowedBySecurityProfile"], json!(false));
}

#[test]
fn watchdog_p1_cloud_route_settings_preserves_pearl_residency_custom_url_and_tor() {
    // 1. Enterprise EU + Tor MUST NOT silently downgrade to Global clearnet via CloudRouteSettings::from_config.
    let mut eu_cfg = CloakConfig::default();
    eu_cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    eu_cfg.firewall_snapshot.token_tor = false;
    eu_cfg.pearl_residency = PearlResidency::EnterpriseEu;
    eu_cfg.pearl_tor = true;

    let eu_settings = CloudRouteSettings::from_config(&eu_cfg);
    assert_eq!(eu_settings.pearl_residency, PearlResidency::EnterpriseEu);
    assert!(eu_settings.pearl_tor, "pearl_tor must stay true even when token_tor is false");
    assert_eq!(eu_settings.pearl_custom_base_url, None);

    let prepared_eu = compat_prepare_request(
        DoorRoute::Pearl,
        &eu_settings,
        "/chat/completions",
        "POST",
        Some(json!({"model": "pearl/eu-1", "messages": [{"role": "user", "content": "hi"}]})),
    ).unwrap();
    assert_eq!(prepared_eu.url, format!("{PEARL_EU_BASE_URL}/chat/completions"));
    assert!(!prepared_eu.url.starts_with(PEARL_GLOBAL_BASE_URL));

    // 2. Enterprise Custom HTTPS + Tor preserves custom base URL and Tor flag.
    let mut custom_cfg = CloakConfig::default();
    custom_cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    custom_cfg.pearl_residency = PearlResidency::EnterpriseCustom;
    custom_cfg.pearl_custom_base_url = Some("https://eu-proxy.pearl.example.com/v1".into());
    custom_cfg.pearl_tor = true;

    let custom_settings = CloudRouteSettings::from_config(&custom_cfg);
    assert_eq!(custom_settings.pearl_residency, PearlResidency::EnterpriseCustom);
    assert_eq!(custom_settings.pearl_custom_base_url.as_deref(), Some("https://eu-proxy.pearl.example.com/v1"));
    assert!(custom_settings.pearl_tor);

    let prepared_custom = compat_prepare_request(
        DoorRoute::Pearl,
        &custom_settings,
        "/models",
        "GET",
        None,
    ).unwrap();
    assert_eq!(prepared_custom.url, "https://eu-proxy.pearl.example.com/v1/models");

    // 3. Persistence round-trip + backwards-compatible serde defaults for legacy config.json files.
    let saved = serde_json::to_vec(&custom_cfg).unwrap();
    let reloaded: CloakConfig = serde_json::from_slice(&saved).unwrap();
    assert_eq!(reloaded.pearl_residency, PearlResidency::EnterpriseCustom);
    assert_eq!(reloaded.pearl_custom_base_url.as_deref(), Some("https://eu-proxy.pearl.example.com/v1"));
    assert!(reloaded.pearl_tor);

    let mut legacy_json = serde_json::to_value(CloakConfig::default()).unwrap();
    let obj = legacy_json.as_object_mut().unwrap();
    obj.remove("pearlResidency");
    obj.remove("pearlCustomBaseUrl");
    obj.remove("pearlTor");
    let legacy: CloakConfig = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(legacy.pearl_residency, PearlResidency::Global);
    assert_eq!(legacy.pearl_custom_base_url, None);
    assert!(!legacy.pearl_tor);
}

#[tokio::test]
async fn sm2_pearl_door_enforces_spend_cap_and_records_durable_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let mut initial = cloak_core::PearlPersistedState::default();
    initial.profile.daily_spend_cap_micro_usd = 500_000;
    initial.profile.per_request_cap_micro_usd = 500_000;
    initial.profile.max_concurrency = 2;
    cloak_core::save_pearl_state(dir.path(), &initial).unwrap();

    let upstream = Arc::new(MockPearlUpstream {
        model_calls: AtomicUsize::new(0),
        second_catalog_enabled: AtomicUsize::new(1),
    });
    let mut cfg = CloakConfig::default();
    cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    cfg.default_route = DoorRoute::Pearl;
    let state = DoorState::new(cfg, SpendLedger::open(Some(dir.path().join("spend.json")), 200), upstream);
    state.set_context_backend(Arc::new(OfflinePearlMcpBackend {
        dir: dir.path().to_path_buf(),
        profile: SecurityProfile::PrivateCloud,
        offline: false,
    }));
    state.set_reworder(Arc::new(|t| Box::pin(async move { Ok(t) })));
    let pass = state.create_app("Aider Pearl SM2").one_time_api_key;
    let server = DoorServer::bind(state, 0).await.unwrap();
    let base = server.base_url();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Successful localhost Door turn settles durably into pearl_state.json + redacted receipts.
    let ok_resp = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({"model": "pearl/v2", "messages": [{"role": "user", "content": "hi"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    let after_ok = cloak_core::load_pearl_state(dir.path());
    assert_eq!(after_ok.recent_receipts.len(), 1);
    assert!(after_ok.settled_today_micro_usd(chrono::Utc::now()) > 0);

    // 2. Lowering daily cap below already-settled spend blocks next Door agent turn with HTTP 402 pearl_spend_cap_exceeded.
    let mut tightened = after_ok;
    tightened.profile.daily_spend_cap_micro_usd = 1;
    cloak_core::save_pearl_state(dir.path(), &tightened).unwrap();
    let blocked = client
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {pass}"))
        .json(&json!({"model": "pearl/v2", "messages": [{"role": "user", "content": "second"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), reqwest::StatusCode::PAYMENT_REQUIRED);
    let blocked_json: Value = blocked.json().await.unwrap();
    assert_eq!(blocked_json["error"]["code"], "pearl_spend_cap_exceeded");

    server.shutdown().await;
}
