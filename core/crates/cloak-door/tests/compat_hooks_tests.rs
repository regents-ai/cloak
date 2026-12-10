use cloak_core::DoorRoute;
use cloak_door::{CloudRouteSettings, compat_postprocess, compat_prepare_request};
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
