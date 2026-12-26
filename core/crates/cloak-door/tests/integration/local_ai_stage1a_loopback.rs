use std::time::{Duration, Instant};

use axum::{Router, http::StatusCode, routing::get};
use cloak_door::{
    ServingRouter, WorkerDescriptor, WorkerKind, WorkerState, canonicalize_loopback_to_numeric,
    check_external_capability_guard, discover_loopback_servers_with_custom,
    is_numeric_loopback_url, parse_semver_triple, verify_strict_model_echo,
};
use serde_json::json;

#[test]
fn m1_loopback_numeric_canonicalization_and_semver_parser() {
    assert_eq!(
        canonicalize_loopback_to_numeric("http://localhost:11234/").as_deref(),
        Some("http://127.0.0.1:11234")
    );
    assert_eq!(
        canonicalize_loopback_to_numeric("http://127.0.0.1:8000").as_deref(),
        Some("http://127.0.0.1:8000")
    );
    assert_eq!(
        canonicalize_loopback_to_numeric("http://[::1]:11434").as_deref(),
        Some("http://[::1]:11434")
    );
    for bad in [
        "http://127.0.0.1:8000?q=1",
        "http://127.0.0.1:8000#frag",
        "https://127.0.0.1:8000",
        "http://192.168.1.2:8000",
        "http://user:pass@127.0.0.1:8000",
    ] {
        assert_eq!(canonicalize_loopback_to_numeric(bad), None, "must reject {bad}");
        assert!(!is_numeric_loopback_url(bad), "must reject {bad}");
    }
    assert!(!is_numeric_loopback_url("http://localhost:11234"));
    assert!(is_numeric_loopback_url("http://127.0.0.1:11234"));

    assert_eq!(parse_semver_triple("v26.12.3"), Some((26, 12, 3)));
    assert_eq!(parse_semver_triple("26.12.4"), Some((26, 12, 4)));
    assert_eq!(parse_semver_triple("v26.12.4-rc1"), Some((26, 12, 4)));
    assert_eq!(parse_semver_triple("not-a-version"), None);
}

#[tokio::test]
async fn m1_discover_custom_endpoints_mlx_serve_omlx_and_mlx_exl3_caveats() {
    // 1. mlx-serve v26.12.3 warming (503) + lossy INT8 experts -> flags #1752 upgrade & INT8 caveat
    let mlx_old = Router::new()
        .route(
            "/health",
            get(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    r#"{"status":"warming","server":"mlx-serve","version":"v26.12.3","int8_experts":true}"#,
                )
            }),
        )
        .route(
            "/v1/models",
            get(|| async { r#"{"object":"list","data":[{"id":"qwen4-35b-a3b-4bit"}]}"# }),
        );
    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let u1 = format!("http://{}", l1.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l1, mlx_old).await;
    });

    // 2. mlx-serve v26.12.4 ready (200) -> no #1752 warning
    let mlx_new = Router::new()
        .route(
            "/health",
            get(|| async {
                (
                    StatusCode::OK,
                    r#"{"status":"ok","server":"mlx-serve","version":"v26.12.4","strict_model_ids":true}"#,
                )
            }),
        )
        .route(
            "/v1/models",
            get(|| async { r#"{"object":"list","data":[{"id":"qwen4-35b-a3b-4bit"}]}"# }),
        );
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let u2 = format!("http://{}", l2.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l2, mlx_new).await;
    });

    // 3. oMLX with RAM-only KV cache
    let omlx = Router::new()
        .route(
            "/health",
            get(|| async {
                (
                    StatusCode::OK,
                    r#"{"status":"ok","server":"omlx","kv_cache_mode":"ram_only"}"#,
                )
            }),
        )
        .route(
            "/v1/models",
            get(|| async { r#"{"object":"list","data":[{"id":"inkling-2-mini-oq2h-v2"}]}"# }),
        );
    let l3 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let u3 = format!("http://{}", l3.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l3, omlx).await;
    });

    // 4. mlx-exl3 preview server (text-only + greedy verifier caveat)
    let exl3 = Router::new()
        .route(
            "/health",
            get(|| async { (StatusCode::OK, r#"{"status":"ok","server":"mlx-exl3"}"#) }),
        )
        .route(
            "/v1/models",
            get(|| async { r#"{"object":"list","data":[{"id":"qwen4-35b-a3b-exl3-v2-vl"}]}"# }),
        );
    let l4 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let u4 = format!("http://{}", l4.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l4, exl3).await;
    });

    let found = discover_loopback_servers_with_custom(
        Duration::from_millis(1200),
        &[u1.clone(), u2.clone(), u3.clone(), u4.clone()],
    )
    .await;

    let s1 = found.iter().find(|s| s.base_url == u1).expect("mlx-serve 26.12.3 discovered");
    assert_eq!(s1.kind, "mlx-serve");
    assert_eq!(s1.health_status.as_deref(), Some("warming"));
    assert!(s1.caveat_badges.iter().any(|b| b.contains("26.12.4")));
    assert!(s1.caveat_badges.iter().any(|b| b.contains("INT8+Experts")));

    let s2 = found.iter().find(|s| s.base_url == u2).expect("mlx-serve 26.12.4 discovered");
    assert_eq!(s2.kind, "mlx-serve");
    assert!(!s2.caveat_badges.iter().any(|b| b.contains("26.12.4")));

    let s3 = found.iter().find(|s| s.base_url == u3).expect("oMLX discovered");
    assert_eq!(s3.kind, "oMLX");
    assert!(s3.caveat_badges.iter().any(|b| b.contains("RAM-Only KV")));

    let s4 = found.iter().find(|s| s.base_url == u4).expect("mlx-exl3 discovered");
    assert_eq!(s4.kind, "mlx-exl3");
    assert_eq!(
        s4.model_capabilities.get("qwen4-35b-a3b-exl3-v2-vl"),
        Some(&vec!["chat".to_string()]),
        "mlx-exl3 must override vision/tools to text-only chat"
    );
    assert!(s4.caveat_badges.iter().any(|b| b.contains("Greedy Verifier")));
    assert!(s4.caveat_badges.iter().any(|b| b.contains("Text-Only")));
}

#[test]
fn m1_mlx_exl3_capability_guard_and_strict_model_echo() {
    let text_req = json!({
        "model": "qwen4-exl3",
        "messages": [{"role": "user", "content": "Hello"}]
    });
    assert!(check_external_capability_guard("mlx-exl3", &text_req).is_ok());

    let vision_req = json!({
        "model": "qwen4-exl3",
        "messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]
    });
    assert!(check_external_capability_guard("mlx-exl3", &vision_req).is_err());

    let rf_req = json!({
        "model": "qwen4-exl3",
        "response_format": {"type": "json_object"},
        "messages": [{"role": "user", "content": "Return JSON"}]
    });
    assert!(check_external_capability_guard("mlx-exl3", &rf_req).is_err());

    let tools_req = json!({
        "model": "qwen4-exl3",
        "tools": [{"type": "function", "function": {"name": "read_file"}}],
        "messages": [{"role": "user", "content": "Call tool"}]
    });
    assert!(check_external_capability_guard("mlx-exl3", &tools_req).is_err());

    assert!(verify_strict_model_echo("qwen4-35b", Some("qwen4-35b")).is_ok());
    assert!(verify_strict_model_echo("qwen4-35b", Some("fallback-model")).is_err());
    assert!(verify_strict_model_echo("qwen4-35b", None).is_err());
}

#[test]
fn sm10_serving_router_cancel_quiescence_holds_slot_and_blocks_eviction() {
    let mut router = ServingRouter::new(4, 32, Duration::from_secs(30));
    let t0 = Instant::now();
    router.register_worker(
        WorkerDescriptor {
            id: "managed-mlx-1".into(),
            kind: WorkerKind::ManagedMlxServe,
            endpoint: "http://127.0.0.1:49152".into(),
            model_ids: vec!["qwen4-35b".into()],
            max_concurrency: 1,
            state: WorkerState::Healthy,
        },
        t0,
    );

    let sel = router.acquire("qwen4-35b", None, t0).expect("initial acquire succeeds");
    assert_eq!(sel.worker_id, "managed-mlx-1");
    assert_eq!(sel.kind, WorkerKind::ManagedMlxServe);

    // Move in-flight request into cancelling-until-quiescent hold + begin drain
    assert!(router.begin_cancel_slot("managed-mlx-1"));
    assert!(router.begin_drain("managed-mlx-1"));
    assert_eq!(
        router.worker_state("managed-mlx-1"),
        Some(WorkerState::Draining),
        "must remain Draining while GPU cancellation is not yet quiescent"
    );
    assert!(router.acquire("qwen4-35b", None, t0).is_none());

    // Once GPU compute is quiescent, draining worker transitions cleanly to Evicted.
    router.mark_quiescent_slot("managed-mlx-1", Some(120.0), false);
    assert_eq!(router.worker_state("managed-mlx-1"), Some(WorkerState::Evicted));
}
