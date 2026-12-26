use chrono::Utc;
use cloak_core::{
    DoorRoute, EncryptedCredentialStore, NormalizedTokenUsage, PEARL_EU_BASE_URL,
    PEARL_GLOBAL_BASE_URL, PEARL_MCP_READ_TOOLS, PEARL_MCP_TOOLS, PearlCapability,
    PearlConnectionProfile, PearlError, PearlMcpDispatchContext, PearlReceiptInput,
    PearlResidency, PearlSpendCapDecision, PearlUsageReceipt, PrivacyShield, SecretStore,
    SecurityProfile, StorePromptsPosture, ToolApprovalDecision, ToolRiskTier,
    build_cache_stable_chat_request, canonicalize_and_gate_tool_call, check_pearl_spend_cap,
    dispatch_pearl_mcp_tool, enforce_pearl_profile, has_stored_pearl_api_key,
    is_remote_mcp_safe_tool, load_pearl_state, map_http_status_error, parse_models_response,
    pearl_mcp_tool_definitions, pearl_state_path, redact_diagnostic_text, resolve_model_strict,
    save_pearl_state, validate_custom_base_url, validate_json_against_schema,
    validate_pearl_endpoint_for_residency, validate_pearl_request_capabilities,
    validate_vision_image_data_uri,
};
use serde_json::json;

#[test]
fn security_profile_gating_and_registry_taxonomy() {
    assert!(enforce_pearl_profile(SecurityProfile::LocalOnly).is_err());
    assert!(enforce_pearl_profile(SecurityProfile::AnonCloud).is_err());
    assert!(enforce_pearl_profile(SecurityProfile::PrivateCloud).is_ok());
    assert!(SecurityProfile::LocalOnly.route_refusal(DoorRoute::Pearl).is_some());
    assert!(SecurityProfile::AnonCloud.route_refusal(DoorRoute::Pearl).is_some());
    assert!(SecurityProfile::PrivateCloud.route_refusal(DoorRoute::Pearl).is_none());
}

#[test]
fn residency_urls_ssrf_and_endpoint_isolation() {
    let global = PearlConnectionProfile::default();
    assert_eq!(global.resolved_base_url().unwrap(), PEARL_GLOBAL_BASE_URL);
    assert!(validate_pearl_endpoint_for_residency(&global, &format!("{PEARL_GLOBAL_BASE_URL}/models")).is_ok());
    assert!(validate_pearl_endpoint_for_residency(&global, &format!("{PEARL_EU_BASE_URL}/models")).is_err());

    let eu = PearlConnectionProfile { residency: PearlResidency::EnterpriseEu, ..Default::default() };
    assert_eq!(eu.resolved_base_url().unwrap(), PEARL_EU_BASE_URL);
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_EU_BASE_URL}/chat/completions")).is_ok());
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_EU_BASE_URL}/completions")).is_ok());
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_GLOBAL_BASE_URL}/chat/completions")).is_err());
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_EU_BASE_URL}/admin/keys")).is_err());
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_EU_BASE_URL}/evil/models")).is_err());
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_EU_BASE_URL}/models?debug=1")).is_err());
    assert!(validate_pearl_endpoint_for_residency(&eu, &format!("{PEARL_EU_BASE_URL}/models#frag")).is_err());
    assert!(validate_pearl_endpoint_for_residency(&eu, "https://user:pass@inference-eu.pearlresearch.ai/v1/models").is_err());

    for bad in [
        "http://inference.pearlresearch.ai/v1",
        "https://localhost:8443/v1",
        "https://localhost./v1",
        "https://sub.localhost/v1",
        "https://127.0.0.1/v1",
        "https://127.0.0.2/v1",
        "https://0.0.0.0/v1",
        "https://169.254.169.254/latest/meta-data",
        "https://10.0.0.5/v1",
        "https://172.16.0.1/v1",
        "https://192.168.1.10/v1",
        "https://100.64.0.1/v1",
        "https://100.127.255.254/v1",
        "https://198.18.0.1/v1",
        "https://[::1]/v1",
        "https://[::]/v1",
        "https://[fe80::1]/v1",
        "https://[fc00::1]/v1",
        "https://[fd12:3456::1]/v1",
        "https://[ff02::1]/v1",
        "https://[::ffff:127.0.0.1]/v1",
        "https://[::ffff:169.254.169.254]/v1",
        "https://[::ffff:100.64.0.1]/v1",
        "https://user:pass@inference.example.com/v1",
        "https://inference.example.com/v1?debug=1",
        "https://inference.example.com/v1#frag",
        "https://inference.example.com/v1/../admin",
        "https://inference.example.com/v1/%2e%2e/admin",
    ] {
        assert!(validate_custom_base_url(bad).is_err(), "expected rejection for {bad}");
    }
    assert_eq!(
        validate_custom_base_url("https://eu-gateway.pearl.example.com/v1/").unwrap(),
        "https://eu-gateway.pearl.example.com/v1"
    );
}

#[test]
fn dynamic_catalog_parsing_and_strict_zero_fallback_selection() {
    let raw = br#"{
        "object": "list",
        "data": [
            {
                "id": "pearl/reasoning-pro",
                "owned_by": "pearl",
                "context_window": 131072,
                "pricing": {"input_per_million": 0.6, "output_per_million": 1.8, "cached_input_per_million": 0.15},
                "capabilities": {"vision": true, "tools": true, "reasoning": true, "structured_outputs": true, "completions": true}
            },
            {
                "id": "pearl/bad-price",
                "pricing": {"input": "Infinity", "output": -5.0}
            },
            {
                "id": "pearl/reasoning-pro"
            }
        ]
    }"#;
    let snap = parse_models_response(raw, PearlResidency::Global, "inference.pearlresearch.ai".into(), "abcdef123456".into(), Utc::now()).unwrap();
    assert_eq!(snap.models.len(), 2, "duplicate IDs should dedup");
    let bad = snap.models.iter().find(|m| m.id == "pearl/bad-price").unwrap();
    assert_eq!(bad.input_usd_per_mtok, None, "non-finite pricing must be stripped");
    assert_eq!(bad.output_usd_per_mtok, None, "negative pricing must be stripped");

    let pro = resolve_model_strict(&snap, "pearl/reasoning-pro").unwrap();
    assert!(pro.capabilities.contains(&PearlCapability::Vision));
    assert!(pro.capabilities.contains(&PearlCapability::Tools));
    assert!(pro.capabilities.contains(&PearlCapability::Reasoning));
    assert!(pro.capabilities.contains(&PearlCapability::StructuredJson));
    assert!(pro.capabilities.contains(&PearlCapability::Completions));

    let missing = resolve_model_strict(&snap, "pearl/non-existent");
    assert!(matches!(missing, Err(PearlError::ModelNotFound(_))));
    assert!(matches!(resolve_model_strict(&snap, "  "), Err(PearlError::ModelNotFound(_))));
}

#[test]
fn dynamic_metadata_and_capability_gated_controls() {
    let raw = br#"{
        "data": [
            {
                "id": "pearl/vision-reasoner",
                "context_window": 131072,
                "max_output_tokens": 16384,
                "quantization": "FP8",
                "capabilities": {"vision": true, "reasoning": true},
                "supported_parameters": ["top_k", "MIN_P", "reasoning", "top_k"]
            },
            {
                "id": "pearl/text-only",
                "context_window": 32768,
                "max_completion_tokens": 4096,
                "architecture": {"quantization": "BF16"},
                "capabilities": {"vision": false, "reasoning": false},
                "supported_parameters": ["temperature"]
            }
        ]
    }"#;
    let snap = parse_models_response(raw, PearlResidency::Global, "inference.pearlresearch.ai".into(), "abcdef123456".into(), Utc::now()).unwrap();
    let vr = resolve_model_strict(&snap, "pearl/vision-reasoner").unwrap();
    assert_eq!(vr.max_output_tokens, Some(16384));
    assert_eq!(vr.quantization.as_deref(), Some("FP8"));
    assert_eq!(vr.supported_parameters, vec!["min_p", "reasoning", "top_k"]);
    assert!(vr.supports_vision());
    assert!(vr.supports_parameter("top_k"));
    assert!(vr.supports_parameter("min_p"));
    assert!(vr.supports_parameter("reasoning"));

    let full_body = json!({
        "model": "pearl/vision-reasoner",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}],
        "top_k": 40,
        "min_p": 0.05,
        "reasoning": {"effort": "high"}
    });
    assert!(validate_pearl_request_capabilities(vr, &full_body).is_ok());

    let text = resolve_model_strict(&snap, "pearl/text-only").unwrap();
    assert_eq!(text.max_output_tokens, Some(4096));
    assert_eq!(text.quantization.as_deref(), Some("BF16"));
    assert!(!text.supports_vision());

    let img_err = validate_pearl_request_capabilities(text, &json!({
        "model": "pearl/text-only",
        "messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]
    })).unwrap_err();
    assert_eq!(img_err.code(), "pearl_unsupported_control");
    assert_eq!(img_err.http_status(), 422);
    assert!(img_err.is_definite_pre_charge());
    assert_eq!(img_err.retry_delay_ms(0, false), None);

    for bad_param in [json!({"top_k": 20}), json!({"min_p": 0.1}), json!({"reasoning": {"effort": "medium"}})] {
        let err = validate_pearl_request_capabilities(text, &bad_param).unwrap_err();
        assert_eq!(err.code(), "pearl_unsupported_control");
        assert_eq!(err.http_status(), 422);
    }

    // Watchdog P1 regression: model advertising only `supported_parameters: ["reasoning_effort"]`
    // must accept both `reasoning: {effort}` and `reasoning_effort`, matching macOS PearlTypes.swift.
    let effort_snap = parse_models_response(
        br#"{"data":[{"id":"pearl/effort-only","supported_parameters":["reasoning_effort"]}]}"#,
        PearlResidency::Global,
        "inference.pearlresearch.ai".into(),
        "abcdef123456".into(),
        Utc::now(),
    ).unwrap();
    let effort_model = resolve_model_strict(&effort_snap, "pearl/effort-only").unwrap();
    assert!(effort_model.supports_parameter("reasoning"));
    assert!(effort_model.supports_parameter("reasoning_effort"));
    assert!(validate_pearl_request_capabilities(effort_model, &json!({"reasoning": {"effort": "high"}})).is_ok());
    assert!(validate_pearl_request_capabilities(effort_model, &json!({"reasoning_effort": "high"})).is_ok());
    assert!(validate_pearl_request_capabilities(effort_model, &json!({"top_k": 20})).is_err());
}

#[test]
fn cache_stable_request_strips_reasoning_and_sorts_tools() {
    let history = vec![
        json!({"role": "user", "content": "Solve x"}),
        json!({"role": "assistant", "content": "42", "reasoning": "secret chain", "reasoning_content": "chain2", "reasoning_text": "chain3"}),
    ];
    let tools = vec![
        json!({"type": "function", "function": {"name": "zebra_tool"}}),
        json!({"type": "function", "function": {"name": "alpha_tool"}}),
    ];
    let body = build_cache_stable_chat_request("pearl/m1", Some("Be concise."), &history, &tools, true);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], "system");
    assert!(msgs[2].get("reasoning").is_none());
    assert!(msgs[2].get("reasoning_content").is_none());
    assert!(msgs[2].get("reasoning_text").is_none());
    let sorted_tools = body["tools"].as_array().unwrap();
    assert_eq!(sorted_tools[0]["function"]["name"], "alpha_tool");
    assert_eq!(sorted_tools[1]["function"]["name"], "zebra_tool");
    assert_eq!(body["stream_options"]["include_usage"], true);
}

#[test]
fn inline_vision_uri_and_bounded_json_schema_validation() {
    assert!(validate_vision_image_data_uri("data:image/png;base64,iVBORw0KGgo=").is_ok());
    assert!(validate_vision_image_data_uri("https://evil.example.com/img.png").is_err());
    assert!(validate_vision_image_data_uri("file:///etc/passwd").is_err());

    let schema = json!({
        "type": "object",
        "required": ["summary", "score"],
        "properties": {
            "summary": {"type": "string", "minLength": 2, "pattern": "^[A-Za-z ]+$"},
            "score": {"type": "number", "minimum": 0, "maximum": 1}
        },
        "additionalProperties": false
    });
    let ok = validate_json_against_schema(&json!({"summary": "All good", "score": 0.9}), &schema);
    assert!(ok.valid);
    assert_eq!(ok.validated_by, "Cloak");

    let bad = validate_json_against_schema(&json!({"summary": "123", "score": 2.0, "extra": true}), &schema);
    assert!(!bad.valid);
    assert!(bad.errors.len() >= 3);

    // Overlong pattern (> 512 bytes) fails closed without panic.
    let huge_pat = "a".repeat(600);
    let pat_res = validate_json_against_schema(&json!("aaa"), &json!({"type": "string", "pattern": huge_pat}));
    assert!(!pat_res.valid);

    // Excessive schema nesting (> 32) fails closed cleanly.
    let mut deep_schema = json!({"type": "object"});
    let mut deep_val = json!({});
    for _ in 0..40 {
        deep_schema = json!({"type": "object", "properties": {"a": deep_schema}});
        deep_val = json!({"a": deep_val});
    }
    let deep_res = validate_json_against_schema(&deep_val, &deep_schema);
    assert!(!deep_res.valid);
}

#[test]
fn tool_call_canonicalization_risk_tiers_and_secret_blocking() {
    let ro = canonicalize_and_gate_tool_call("read_document", r#"{"b":2,"a":1}"#, None);
    assert_eq!(ro.risk_tier, ToolRiskTier::ReadOnly);
    assert_eq!(ro.decision, ToolApprovalDecision::AutoAllowedReadOnly);
    assert_eq!(ro.canonical_args_json, r#"{"a":1,"b":2}"#);

    let mutating = canonicalize_and_gate_tool_call("write_file", r#"{"path":"out.md"}"#, None);
    assert_eq!(mutating.risk_tier, ToolRiskTier::Mutating);
    assert!(matches!(mutating.decision, ToolApprovalDecision::PendingHumanApproval { risk_tier: ToolRiskTier::Mutating, .. }));

    let high = canonicalize_and_gate_tool_call("shell_exec", r#"{"cmd":"ls"}"#, None);
    assert_eq!(high.risk_tier, ToolRiskTier::HighRisk);
    assert!(matches!(high.decision, ToolApprovalDecision::PendingHumanApproval { risk_tier: ToolRiskTier::HighRisk, .. }));

    let secret = canonicalize_and_gate_tool_call(
        "read_note",
        r#"{"token":"sk-prl-infapi-abcdefghijklmnopqrstuvwxyz123456"}"#,
        None,
    );
    assert_eq!(secret.risk_tier, ToolRiskTier::SecretBearing);
    assert!(matches!(secret.decision, ToolApprovalDecision::Blocked { .. }));
    assert!(!secret.canonical_args_json.contains("sk-prl-infapi"));
}

#[test]
fn retry_matrix_http_error_mapping_spend_caps_and_key_redaction() {
    let e401 = map_http_status_error(401, br#"{"error":{"message":"bad key sk-prl-infapi-1234567890abcdef123456"}}"#, None, None);
    assert_eq!(e401.code(), "pearl_unauthorized");
    assert!(e401.is_definite_pre_charge());
    assert_eq!(e401.retry_delay_ms(0, false), None);
    assert!(!e401.to_string().contains("sk-prl-infapi-1234567890"));

    let e402 = map_http_status_error(402, br#"{"error":{"message":"out of credits"}}"#, None, None);
    assert_eq!(e402.code(), "pearl_credit_exhausted");
    assert_eq!(e402.http_status(), 402);
    assert!(e402.is_definite_pre_charge());
    assert_eq!(e402.retry_delay_ms(0, false), None);

    let e404 = map_http_status_error(404, br#"{}"#, None, Some("pearl/missing"));
    assert_eq!(e404.code(), "pearl_model_not_found");
    assert_eq!(e404.retry_delay_ms(0, false), None);

    let e302 = map_http_status_error(302, b"", None, None);
    assert_eq!(e302.code(), "pearl_redirect_refused");

    let e429 = map_http_status_error(429, br#"{}"#, Some(4), None);
    assert_eq!(e429.retry_delay_ms(0, false), Some(4_000));
    assert_eq!(e429.retry_delay_ms(1, false), Some(4_000));
    assert_eq!(e429.retry_delay_ms(2, false), None, "bounded to max 2 retries");
    assert_eq!(e429.retry_delay_ms(0, true), None, "never retry after first emitted token");

    let e503 = map_http_status_error(503, br#"{}"#, None, None);
    assert!(!e503.is_definite_pre_charge());
    assert!(e503.retry_delay_ms(0, false).is_some());
    assert_eq!(e503.retry_delay_ms(0, true), None);

    let profile = PearlConnectionProfile { daily_spend_cap_micro_usd: 1_000_000, per_request_cap_micro_usd: 400_000, ..Default::default() };
    assert!(matches!(check_pearl_spend_cap(&profile, 100_000, 100_000), PearlSpendCapDecision::Allowed { .. }));
    assert!(matches!(check_pearl_spend_cap(&profile, 700_000, 150_000), PearlSpendCapDecision::NearCap { used_percent: 85, .. }));
    assert!(matches!(check_pearl_spend_cap(&profile, 0, 500_000), PearlSpendCapDecision::Blocked { .. }));
    assert!(matches!(check_pearl_spend_cap(&profile, 900_000, 200_000), PearlSpendCapDecision::Blocked { .. }));

    // Pearl key detection matches "Pearl API Key" and never double-matches generic OpenAI `sk-`.
    let bare = "key=sk-prl-infapi-0123456789abcdef01234567";
    let bare_findings = PrivacyShield::detect_secrets(bare);
    assert_eq!(bare_findings.len(), 1);
    assert_eq!(bare_findings[0].kind, "Pearl API Key");
    let header = "Authorization: Bearer sk-prl-infapi-0123456789abcdef01234567";
    let header_kinds: Vec<String> = PrivacyShield::detect_secrets(header).into_iter().map(|f| f.kind).collect();
    assert!(header_kinds.iter().any(|k| k == "Pearl API Key"));
    assert!(!header_kinds.iter().any(|k| k == "OpenAI API Key"));
    assert!(!redact_diagnostic_text(header).contains("sk-prl-infapi-0123456789"));
}

#[test]
fn state_persistence_corrupt_quarantine_mcp_tools_and_mediation_latency() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(pearl_state_path(dir.path()), b"{not valid json").unwrap();
    let recovered = load_pearl_state(dir.path());
    assert!(recovered.quarantined_corrupt_path.is_some());

    let mut st = recovered;
    st.profile.residency = PearlResidency::EnterpriseEu;
    st.profile.store_prompts = StorePromptsPosture::UnknownUserDeclared;
    let snap = parse_models_response(
        br#"{"data":[{"id":"pearl/eu-model","pricing":{"input":0.4,"output":1.2}}]}"#,
        PearlResidency::EnterpriseEu,
        "inference-eu.pearlresearch.ai".into(),
        "112233445566".into(),
        Utc::now(),
    ).unwrap();
    st.cached_catalog = Some(snap);
    let usage = NormalizedTokenUsage { prompt_tokens: Some(120), completion_tokens: Some(40), cached_prompt_tokens: Some(60), ..Default::default() };
    st.recent_receipts.push(PearlUsageReceipt::new_redacted(
        &st.profile,
        PearlReceiptInput {
            endpoint_host: "inference-eu.pearlresearch.ai",
            model_id: "pearl/eu-model",
            upstream_request_id: Some("req-sk-prl-infapi-0123456789abcdef01234567"),
            usage: Some(&usage),
            estimated_micro_usd: Some(96),
            status: "completed",
            partial_stream: false,
            client_stopped: false,
            raw_summary: "Sent with sk-prl-infapi-0123456789abcdef01234567",
            ..Default::default()
        },
    ));
    assert!(!st.recent_receipts[0].redacted_summary.contains("sk-prl-infapi-0123456789"));
    save_pearl_state(dir.path(), &st).unwrap();

    // Real credential check: cached_catalog alone MUST NOT report has_stored_pearl_api_key == true.
    assert!(!has_stored_pearl_api_key(dir.path()));
    let mut creds = EncryptedCredentialStore::open(dir.path().join("credentials.enc"), SecretStore::new(dir.path())).unwrap();
    creds.set_provider_api_key("pearl", Some("sk-prl-infapi-0123456789abcdef01234567".into())).unwrap();
    assert!(has_stored_pearl_api_key(dir.path()));

    let defs = pearl_mcp_tool_definitions();
    assert_eq!(defs.len(), PEARL_MCP_TOOLS.len());
    assert_eq!(defs.len(), 6);
    for ro in PEARL_MCP_READ_TOOLS {
        assert!(is_remote_mcp_safe_tool(ro), "{ro} should be allowed for remote read leases");
    }
    assert!(!is_remote_mcp_safe_tool("cloak_pearl_propose_run"));
    let pearl_desc = cloak_core::domain_mcp_registry().iter().find(|d| d.domain_id == "pearl").expect("pearl domain registered");
    assert_eq!(pearl_desc.posture_support, "privateCloudOnly");
    assert_eq!(pearl_desc.read_tools.len() + pearl_desc.propose_tools.len(), 6);
    assert!(pearl_desc.remote_safe && !pearl_desc.remote_propose_safe);
    let mut grants = std::collections::BTreeMap::new();
    grants.insert("pearl".into(), cloak_core::DomainGrant { read: true, propose: true });
    let lease = cloak_core::create_remote_mcp_lease(
        dir.path(),
        8742,
        &cloak_core::RemoteMcpLeaseOptions { allow_context_read: false, domain_grants: grants, ..Default::default() },
        SecurityProfile::PrivateCloud,
        false,
    ).unwrap();
    for ro in PEARL_MCP_READ_TOOLS {
        assert!(lease.lease.allowed_tools.iter().any(|t| t == ro), "missing remote pearl read tool {ro}");
    }
    assert!(!lease.lease.allowed_tools.iter().any(|t| t == "cloak_pearl_propose_run"), "propose_run must never be granted remotely");

    let ctx_local = PearlMcpDispatchContext {
        data_dir: dir.path(),
        security_profile: SecurityProfile::LocalOnly,
        has_api_key: true,
        is_remote_lease: false,
        offline_session_enforced: false,
        tor_running: false,
    };
    assert!(dispatch_pearl_mcp_tool(&ctx_local, "cloak_pearl_propose_run", &json!({"model": "pearl/eu-model", "prompt": "hi"})).is_err());

    let ctx_offline = PearlMcpDispatchContext {
        data_dir: dir.path(),
        security_profile: SecurityProfile::PrivateCloud,
        has_api_key: true,
        is_remote_lease: false,
        offline_session_enforced: true,
        tor_running: false,
    };
    let offline_err = dispatch_pearl_mcp_tool(&ctx_offline, "cloak_pearl_propose_run", &json!({"model": "pearl/eu-model", "prompt": "hi"})).unwrap_err();
    assert_eq!(offline_err.code(), "network_gate_blocked");
    assert_eq!(offline_err.http_status(), 403);
    let offline_status = dispatch_pearl_mcp_tool(&ctx_offline, "cloak_pearl_status", &json!({})).unwrap();
    assert_eq!(offline_status["offlineSessionEnforced"], true);
    assert_eq!(offline_status["allowedBySecurityProfile"], false);

    let ctx_offline_remote = PearlMcpDispatchContext {
        data_dir: dir.path(),
        security_profile: SecurityProfile::PrivateCloud,
        has_api_key: true,
        is_remote_lease: true,
        offline_session_enforced: true,
        tor_running: false,
    };
    let offline_remote_err = dispatch_pearl_mcp_tool(&ctx_offline_remote, "cloak_pearl_status", &json!({})).unwrap_err();
    assert_eq!(offline_remote_err.code(), "network_gate_blocked");
    assert_eq!(offline_remote_err.http_status(), 403);

    let ctx_ok = PearlMcpDispatchContext {
        data_dir: dir.path(),
        security_profile: SecurityProfile::PrivateCloud,
        has_api_key: true,
        is_remote_lease: false,
        offline_session_enforced: false,
        tor_running: false,
    };
    let status = dispatch_pearl_mcp_tool(&ctx_ok, "cloak_pearl_status", &json!({})).unwrap();
    assert_eq!(status["allowedBySecurityProfile"], true);
    assert_eq!(status["storePromptsNotice"], "Store prompts: Unknown / user declared");

    let proposal = dispatch_pearl_mcp_tool(&ctx_ok, "cloak_pearl_propose_run", &json!({"model": "pearl/eu-model", "prompt": "Summarize"})).unwrap();
    assert_eq!(proposal["status"], "pendingHumanApproval");
    assert!(proposal["endpoint"].as_str().unwrap().starts_with(PEARL_EU_BASE_URL));

    // Secret-bearing prompt blocked by Privacy Shield in propose_run.
    assert!(dispatch_pearl_mcp_tool(&ctx_ok, "cloak_pearl_propose_run", &json!({"model": "pearl/eu-model", "prompt": "key sk-prl-infapi-0123456789abcdef01234567"})).is_err());
}
