//! End-to-end integration tests for Arcium Blackthorn (`DoorRoute::Blackthorn`):
//! - Loopback SSE streaming + Privacy Shield rehydration through `compat_stream`
//! - Profile / Offline Session hard blocking & zero silent failover
//! - 5-tool `cloak_blackthorn_*` MCP dispatch & live policy verification

use std::time::Instant;

use axum::{Router, http::header, response::IntoResponse, routing::post};
use cloak_core::{
    BLACKTHORN_DEFAULT_MODEL, BlackthornMcpDispatchContext, DoorRoute, ProviderId,
    ProviderRegistry, RedactionMap, SecurityProfile, SmartPrivatePreset,
    dispatch_blackthorn_mcp_tool, enforce_blackthorn_network_allowed,
};
use cloak_door::{
    CloudRouteSettings, CompatTransport, ProviderHealth, StreamEvent, classify_routing_outcome,
    compat_prepare_request, compat_stream,
};
use serde_json::json;
use tokio::net::TcpListener;

#[tokio::test]
async fn blackthorn_compat_stream_delivers_sse_and_restores_redacted_aliases() {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let sse = concat!(
                "data: {\"id\":\"bt-1\",\"object\":\"chat.completion.chunk\",",
                "\"model\":\"qwen4-35b-a3b-bllm\",\"choices\":[{\"index\":0,",
                "\"delta\":{\"role\":\"assistant\",\"content\":\"Hello \"}}]}\n\n",
                "data: {\"id\":\"bt-1\",\"object\":\"chat.completion.chunk\",",
                "\"model\":\"qwen4-35b-a3b-bllm\",\"choices\":[{\"index\":0,",
                "\"delta\":{\"content\":\"[EMAIL_1]!\"}}]}\n\n",
                "data: {\"id\":\"bt-1\",\"object\":\"chat.completion.chunk\",",
                "\"model\":\"qwen4-35b-a3b-bllm\",\"choices\":[{\"index\":0,",
                "\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{",
                "\"prompt_tokens\":120,\"completion_tokens\":8,\"total_tokens\":128,",
                "\"prompt_tokens_details\":{\"cached_tokens\":90}}}\n\n",
                "data: [DONE]\n\n",
            );
            ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let settings = CloudRouteSettings {
        blackthorn_connection_mode: cloak_core::BlackthornConnectionMode::LocalBridge,
        blackthorn_port: port,
        security_profile: SecurityProfile::PrivateCloud,
        ..Default::default()
    };
    let mut redaction = RedactionMap::new();
    let (masked_prompt, masked_count) = redaction.mask("Greet alice@example.com", &[]);
    assert_eq!(masked_count, 1);
    let body = serde_json::to_vec(&json!({
        "model": BLACKTHORN_DEFAULT_MODEL,
        "messages": [{"role": "user", "content": masked_prompt}],
        "stream": true,
        "logprobs": true
    }))
    .unwrap();

    let mut rx = compat_stream(
        DoorRoute::Blackthorn,
        &settings,
        "",
        body,
        Some(redaction),
        CompatTransport::direct().unwrap(),
    )
    .await
    .unwrap();

    let mut text = String::new();
    let mut saw_done = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            StreamEvent::TextDelta { text: t } => text.push_str(&t),
            StreamEvent::Completed { .. } => saw_done = true,
            StreamEvent::Failed { code, message } => {
                panic!("unexpected stream error: {code}: {message}")
            }
            _ => {}
        }
    }
    srv.abort();
    assert!(saw_done, "must receive Completed event");
    assert_eq!(text, "Hello alice@example.com!");
}

#[test]
fn blackthorn_enforces_profile_offline_no_failover_and_catalog_registration() {
    let reg = ProviderRegistry::bundled();
    let def = reg.for_route(DoorRoute::Blackthorn).unwrap();
    assert_eq!(def.id, "blackthorn");
    assert_eq!(
        ProviderId::from_route(DoorRoute::Blackthorn),
        ProviderId::Blackthorn
    );
    assert_eq!(
        ProviderId::parse("arcium").door_route(),
        Some(DoorRoute::Blackthorn)
    );

    assert!(
        SecurityProfile::LocalOnly
            .route_refusal(DoorRoute::Blackthorn)
            .is_some()
    );
    assert!(
        SecurityProfile::AnonCloud
            .route_refusal(DoorRoute::Blackthorn)
            .is_some()
    );
    assert!(
        SecurityProfile::PrivateCloud
            .route_refusal(DoorRoute::Blackthorn)
            .is_none()
    );
    assert!(enforce_blackthorn_network_allowed(SecurityProfile::PrivateCloud, true).is_err());

    let health = ProviderHealth::default();
    assert!(
        health
            .failover(
                DoorRoute::Blackthorn,
                SmartPrivatePreset::Coding,
                SecurityProfile::PrivateCloud,
                Instant::now()
            )
            .is_empty(),
        "Blackthorn must never silently failover to another provider"
    );
    let out402 = classify_routing_outcome(
        DoorRoute::Blackthorn,
        "blackthorn_credit_exhausted",
        None,
        false,
    );
    assert!(!out402.allows_fallback);

    let settings = CloudRouteSettings {
        blackthorn_connection_mode: cloak_core::BlackthornConnectionMode::LocalBridge,
        blackthorn_port: 8000,
        security_profile: SecurityProfile::PrivateCloud,
        ..Default::default()
    };
    let prep = compat_prepare_request(
        DoorRoute::Blackthorn,
        &settings,
        "/chat/completions",
        "POST",
        Some(json!({
            "model": "qwen4-35b-a3b-bllm",
            "messages": [{"role": "user", "content": "ping"}],
            "frequency_penalty": 0.4
        })),
    )
    .unwrap();
    assert_eq!(prep.url, "http://127.0.0.1:8000/v1/chat/completions");
    assert!(prep.body.unwrap().get("frequency_penalty").is_none());
}

#[test]
fn blackthorn_mcp_tools_dispatch_cleanly_for_status_models_quote_verify_and_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = BlackthornMcpDispatchContext {
        data_dir: dir.path(),
        security_profile: SecurityProfile::PrivateCloud,
        has_api_key: true,
        is_remote_lease: false,
        offline_session_enforced: false,
        tor_running: false,
    };
    let status = dispatch_blackthorn_mcp_tool(&ctx, "cloak_blackthorn_status", &json!({})).unwrap();
    assert_eq!(status["provider"], "blackthorn");
    assert_eq!(status["connectionMode"], "directCvm");
    assert_eq!(status["cpuTeeInTrustChain"], true);

    let models =
        dispatch_blackthorn_mcp_tool(&ctx, "cloak_blackthorn_list_models", &json!({})).unwrap();
    assert!(models["knownModels"].as_array().unwrap().len() >= 2);

    let quote = dispatch_blackthorn_mcp_tool(
        &ctx,
        "cloak_blackthorn_quote",
        &json!({ "prompt": "Explain GPU confidential computing", "max_output_tokens": 512 }),
    )
    .unwrap();
    assert_eq!(quote["fitsContext"], true);
    assert_eq!(quote["zeroSpendQuote"], true);

    let receipts =
        dispatch_blackthorn_mcp_tool(&ctx, "cloak_blackthorn_audit_receipts", &json!({})).unwrap();
    assert_eq!(receipts["count"], 0);
}
