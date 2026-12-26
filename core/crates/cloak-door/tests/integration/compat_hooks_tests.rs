use std::collections::BTreeMap;
use cloak_core::{DoorRoute, EvidenceStatus, SecurityProfile};
use cloak_door::{
    CloudRouteSettings, compat_postprocess, compat_postprocess_with_evidence,
    compat_prepare_request,
};
use serde_json::json;

#[test]
fn compat_hooks_enforce_openrouter_engy_prime_and_chutes_fail_closed() {
    // OpenRouter with require_zdr=true and EMPTY allowed_hosts MUST still set allow_fallbacks=false!
    let or_cfg = CloudRouteSettings { openrouter_require_zdr: true, openrouter_allowed_hosts: vec![], ..Default::default() };
    let or_req = compat_prepare_request(
        DoorRoute::OpenRouter, &or_cfg, "/chat/completions", "POST",
        Some(json!({ "model": "anthropic/claude-sonnet-4.5", "messages": [{"role":"user","content":"hi"}] })),
    ).unwrap();
    let or_body = or_req.body.unwrap();
    assert_eq!(or_body["plugins"], json!([]));
    assert_eq!(or_body["provider"]["zdr"], json!(true));
    assert_eq!(or_body["provider"]["allow_fallbacks"], json!(false));
    assert_eq!(or_body["provider"]["require_parameters"], json!(true));

    // Engy emits nested provider.{zdr, regions, require_proof} + fail-closed 503 error mapping.
    let engy_cfg = CloudRouteSettings {
        engy_require_zdr: true, engy_allowed_regions: vec!["eu".into(), "us".into()], engy_request_toploc: true,
        ..Default::default()
    };
    let engy_req = compat_prepare_request(
        DoorRoute::Engy, &engy_cfg, "/chat/completions", "POST",
        Some(json!({ "model": "deepseek-ai/DeepSeek-V3", "messages": [{"role":"user","content":"hi"}] })),
    ).unwrap();
    let eb = engy_req.body.unwrap();
    assert_eq!(eb["provider"]["zdr"], json!(true));
    assert_eq!(eb["provider"]["regions"], json!(["eu", "us"]));
    assert_eq!(eb["provider"]["require_proof"], json!(true));
    assert_eq!(engy_req.headers.get("x-engy-zdr").map(String::as_str), Some("true"));
    let err503 = compat_postprocess(DoorRoute::Engy, &engy_cfg, 503, false, b"no worker").unwrap_err();
    assert_eq!(err503.code, "engy_no_eligible_worker");

    // Engy TOPLOC rejects empty, whitespace, boolean false, control-char, and empty object/array payloads.
    for bogus_hdr in ["", "   ", "false", "null", "none", "0", "bad\x07ctrl"] {
        let hdrs = BTreeMap::from([("x-engy-toploc-proof".into(), bogus_hdr.into())]);
        let (_, ev) = compat_postprocess_with_evidence(DoorRoute::Engy, &engy_cfg, 200, false, &hdrs, br#"{"toploc_proof":false}"#).unwrap();
        assert_eq!(ev, EvidenceStatus::None, "bogus header {bogus_hdr:?} must not trigger ProofReceivedUnverified");
    }
    for bogus_body in [br#"{"toploc_proof":""}"#.as_slice(), br#"{"toploc_proof":"   "}"#, br#"{"toploc_proof":{}}"#, br#"{"engy":{"toploc_proof":[]}}"#] {
        let (_, ev) = compat_postprocess_with_evidence(DoorRoute::Engy, &engy_cfg, 200, false, &BTreeMap::new(), bogus_body).unwrap();
        assert_eq!(ev, EvidenceStatus::None);
    }
    let (_, obj_ev) = compat_postprocess_with_evidence(DoorRoute::Engy, &engy_cfg, 200, false, &BTreeMap::new(), br#"{"engy":{"toploc_proof":{"hash":"0xdeadbeef"}}}"#).unwrap();
    assert!(matches!(obj_ev, EvidenceStatus::ProofReceivedUnverified { ref kind, .. } if kind == "toploc"));

    // DeepInfra annotates third-party routed models honestly while preserving direct models.
    let di_raw = br#"{"object":"list","data":[{"id":"deepseek-ai/DeepSeek-V3","owned_by":"deepinfra"},{"id":"openai/gpt-5","owned_by":"openai"},{"id":"anthropic/claude-sonnet-4","owned_by":"anthropic"}]}"#;
    let di_norm: serde_json::Value = serde_json::from_slice(&compat_postprocess(DoorRoute::DeepInfra, &CloudRouteSettings::default(), 200, true, di_raw).unwrap()).unwrap();
    assert_eq!(di_norm["data"].as_array().unwrap().len(), 3);
    assert!(di_norm["data"][0].get("thirdPartyRouted").is_none());
    assert_eq!(di_norm["data"][1]["thirdPartyRouted"], json!(true));
    assert_eq!(di_norm["data"][2]["hostBadge"], json!("Third-party (not direct ZDR)"));
    assert!(compat_postprocess(DoorRoute::DeepInfra, &CloudRouteSettings::default(), 200, true, b"not-json").is_err());

    // All 5 long-tail routes refuse HTTP 302 redirects fail-closed with redirect_refused.
    for route in [DoorRoute::DeepInfra, DoorRoute::AkashMl, DoorRoute::PrimeInference, DoorRoute::Chutes, DoorRoute::Engy] {
        let redir = compat_postprocess(route, &CloudRouteSettings::default(), 302, false, b"").unwrap_err();
        assert_eq!(redir.code, "redirect_refused");
        let unauth = compat_postprocess(route, &CloudRouteSettings::default(), 401, false, br#"{"error":{"message":"bad key"}}"#).unwrap_err();
        assert_eq!(unauth.code, "provider_unauthorized");
        let limited = compat_postprocess(route, &CloudRouteSettings::default(), 429, false, b"").unwrap_err();
        assert_eq!(limited.code, "rate_limited");
        let srv = compat_postprocess(route, &CloudRouteSettings::default(), 500, false, b"boom").unwrap_err();
        assert_eq!(srv.code, "provider_upstream_error");
    }

    // Prime forwards x-prime-team-id and filters out Prime Gateway models when show_gateway=false.
    let prime_cfg = CloudRouteSettings { prime_team_id: Some("team-9".into()), prime_show_gateway_models: false, ..Default::default() };
    let prime_req = compat_prepare_request(DoorRoute::PrimeInference, &prime_cfg, "/models", "GET", None).unwrap();
    assert_eq!(prime_req.headers.get("x-prime-team-id").map(String::as_str), Some("team-9"));
    let raw_models = br#"{"object":"list","data":[{"id":"intellect-3","owned_by":"prime-intellect"},{"id":"openai/gpt-5","owned_by":"openai"}]}"#;
    let filtered: serde_json::Value = serde_json::from_slice(&compat_postprocess(DoorRoute::PrimeInference, &prime_cfg, 200, true, raw_models).unwrap()).unwrap();
    assert_eq!(filtered["data"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["data"][0]["id"], "intellect-3");

    // Chutes E2EE enabled fails closed with 501 chutes_e2ee_not_configured.
    let chutes_cfg = CloudRouteSettings { chutes_e2ee_enabled: true, ..Default::default() };
    let err = compat_prepare_request(DoorRoute::Chutes, &chutes_cfg, "/chat/completions", "POST", Some(json!({}))).unwrap_err();
    assert_eq!(err.code, "chutes_e2ee_not_configured");
}

#[test]
fn compat_postprocess_extracts_engy_toploc_and_openrouter_respects_security_profile() {
    let engy_cfg = CloudRouteSettings { engy_request_toploc: true, ..Default::default() };
    let hdrs = BTreeMap::from([("x-engy-toploc-proof".into(), "proof-hex".into())]);
    let (_, ev) = compat_postprocess_with_evidence(DoorRoute::Engy, &engy_cfg, 200, false, &hdrs, b"{}").unwrap();
    assert!(matches!(ev, EvidenceStatus::ProofReceivedUnverified { ref kind, .. } if kind == "toploc"));

    let (_, none_ev) = compat_postprocess_with_evidence(DoorRoute::Engy, &engy_cfg, 200, false, &BTreeMap::new(), b"{}").unwrap();
    assert_eq!(none_ev, EvidenceStatus::None);

    // OpenRouter attribution headers must NOT leak outside PrivateCloud.
    let mut anon_or = CloudRouteSettings {
        openrouter_attribution: true,
        security_profile: SecurityProfile::AnonCloud,
        ..Default::default()
    };
    let req_anon = compat_prepare_request(
        DoorRoute::OpenRouter, &anon_or, "/chat/completions", "POST",
        Some(json!({ "model": "anthropic/claude-sonnet-4", "messages": [] })),
    ).unwrap();
    assert!(!req_anon.headers.contains_key("http-referer"));
    assert!(!req_anon.headers.contains_key("x-title"));

    anon_or.security_profile = SecurityProfile::PrivateCloud;
    let req_cloud = compat_prepare_request(
        DoorRoute::OpenRouter, &anon_or, "/chat/completions", "POST",
        Some(json!({ "model": "anthropic/claude-sonnet-4", "messages": [] })),
    ).unwrap();
    assert_eq!(req_cloud.headers.get("x-title").map(String::as_str), Some("Regents Cloak"));
}

#[test]
fn malibu_hooks_enforce_n_equals_1_quota_mapping_and_opt_in_attribution_gate() {
    // Default Malibu config: zero attribution headers, enforces n = 1 when omitted.
    let base_cfg = CloudRouteSettings {
        malibu_attribution: false,
        security_profile: SecurityProfile::PrivateCloud,
        ..Default::default()
    };
    let req = compat_prepare_request(
        DoorRoute::Malibu,
        &base_cfg,
        "/chat/completions",
        "POST",
        Some(json!({ "model": "glm-5.3-flash-uncensored", "messages": [{"role": "user", "content": "hi"}] })),
    )
    .unwrap();
    assert_eq!(req.url, "https://api.malibu.tech/v1/chat/completions");
    assert_eq!(req.body.as_ref().unwrap()["n"], json!(1));
    assert!(!req.headers.contains_key("http-referer"));
    assert!(!req.headers.contains_key("x-cloak-referral"));

    // Rejects n != 1 fail-closed before hitting upstream.
    let bad_n = compat_prepare_request(
        DoorRoute::Malibu,
        &base_cfg,
        "/chat/completions",
        "POST",
        Some(json!({ "model": "glm-5.3-flash-uncensored", "n": 2, "messages": [] })),
    )
    .unwrap_err();
    assert_eq!(bad_n.code, "malibu_unsupported_n");

    // Attribution opt-in MUST NOT leak outside PrivateCloud (AnonCloud / LocalOnly).
    let anon_cfg = CloudRouteSettings {
        malibu_attribution: true,
        security_profile: SecurityProfile::AnonCloud,
        ..Default::default()
    };
    let req_anon = compat_prepare_request(
        DoorRoute::Malibu,
        &anon_cfg,
        "/chat/completions",
        "POST",
        Some(json!({ "model": "glm-5.3-flash-uncensored", "messages": [] })),
    )
    .unwrap();
    assert!(!req_anon.headers.contains_key("http-referer"));
    assert!(!req_anon.headers.contains_key("x-cloak-referral"));

    // Attribution opt-in emits headers strictly under PrivateCloud.
    let cloud_cfg = CloudRouteSettings {
        malibu_attribution: true,
        security_profile: SecurityProfile::PrivateCloud,
        ..Default::default()
    };
    let req_cloud = compat_prepare_request(
        DoorRoute::Malibu,
        &cloud_cfg,
        "/chat/completions",
        "POST",
        Some(json!({ "model": "glm-5.3-flash-uncensored", "messages": [] })),
    )
    .unwrap();
    assert_eq!(req_cloud.headers.get("x-title").map(String::as_str), Some("Regents Cloak"));
    assert_eq!(req_cloud.headers.get("x-cloak-referral").map(String::as_str), Some("regents-cloak"));

    // HTTP 429 quota_exhausted maps to explicit malibu_quota_exhausted error code.
    let quota_err = compat_postprocess(
        DoorRoute::Malibu,
        &cloud_cfg,
        429,
        false,
        br#"{"error":{"code":"quota_exhausted","message":"daily limit reached"}}"#,
    )
    .unwrap_err();
    assert_eq!(quota_err.code, "malibu_quota_exhausted");

    // Empty or cloak-local model defaults to glm-5.3-flash-uncensored; HTTP 503 maps to malibu_no_ready_host.
    let def_req = compat_prepare_request(
        DoorRoute::Malibu,
        &cloud_cfg,
        "/chat/completions",
        "POST",
        Some(json!({ "model": "cloak-local", "messages": [] })),
    )
    .unwrap();
    assert_eq!(def_req.body.as_ref().unwrap()["model"], json!("glm-5.3-flash-uncensored"));

    let busy_err = compat_postprocess(
        DoorRoute::Malibu,
        &cloud_cfg,
        503,
        false,
        b"no free slots",
    )
    .unwrap_err();
    assert_eq!(busy_err.code, "malibu_no_ready_host");
    assert!(compat_postprocess(DoorRoute::Malibu, &cloud_cfg, 200, true, b"not-json").is_err());
}

#[test]
fn gray_hooks_inject_routing_header_usage_and_extract_tdx_receipt_evidence() {
    let pin = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let cfg = CloudRouteSettings {
        gray_routing_mode: cloak_core::GrayRoutingMode::Interactive,
        gray_trusted_hosts: true,
        gray_exclude_relay_changes: true,
        gray_via_tor: false,
        gray_pin_ref: Some(pin.into()),
        security_profile: SecurityProfile::PrivateCloud,
        ..Default::default()
    };
    let req = compat_prepare_request(
        DoorRoute::Gray,
        &cfg,
        "/chat/completions",
        "POST",
        Some(json!({ "model": "", "messages": [{"role": "user", "content": "hi"}], "stream": true })),
    )
    .unwrap();
    assert_eq!(req.url, "https://api.gray.ai/v1/chat/completions");
    let body = req.body.as_ref().unwrap();
    assert_eq!(body["model"], json!("deepseek/deepseek-v4.1-flash"));
    assert_eq!(body["stream_options"]["include_usage"], json!(true));
    assert_eq!(req.headers.get("x-gray-client").map(String::as_str), Some("other-agent"));
    let routing: serde_json::Value =
        serde_json::from_str(req.headers.get("x-gray-routing").unwrap()).unwrap();
    assert_eq!(routing["mode"], json!("interactive"));
    assert_eq!(routing["trusted_hosts"], json!(true));
    assert_eq!(routing["relay_changes"], json!("exclude"));
    assert_eq!(routing["only"], json!([pin]));

    // x-receipt-id is recorded honestly as ProofReceivedUnverified (never inline verified).
    let hdrs = BTreeMap::from([("x-receipt-id".into(), "rcpt_tdx_demo_001".into())]);
    let (_, ev) = compat_postprocess_with_evidence(
        DoorRoute::Gray,
        &cfg,
        200,
        false,
        &hdrs,
        br#"{"id":"chatcmpl-1","choices":[]}"#,
    )
    .unwrap();
    assert!(matches!(
        ev,
        EvidenceStatus::ProofReceivedUnverified { ref kind, ref note }
            if kind == "gray_tdx_receipt" && note.contains("rcpt_tdx_demo_001")
    ));

    // HTTP 402 maps to gray_insufficient_credits; 302 refuses redirect; 400 maps cleanly.
    let err402 = compat_postprocess(
        DoorRoute::Gray,
        &cfg,
        402,
        false,
        br#"{"error":{"code":"insufficient_credits","message":"balance empty"}}"#,
    )
    .unwrap_err();
    assert_eq!(err402.code, "gray_insufficient_balance");
    let err302 = compat_postprocess(DoorRoute::Gray, &cfg, 302, false, b"").unwrap_err();
    assert_eq!(err302.code, "redirect_refused");
}
