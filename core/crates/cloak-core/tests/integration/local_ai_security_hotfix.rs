use std::fs;
use axum::{Router, http::StatusCode, routing::post};
use cloak_core::{
    DataRecipeFormat, DataRecipeRequest, LoraJobStore, LoraTrainingJobSpec, RecipeConversationInput,
    RecipeTurnInput, SecurityProfile, build_training_dataset, dispatch_local_ai_mcp_tool,
    import_external_agent_sessions, is_strict_loopback_endpoint, qualify_speculative_loopback,
};
use serde_json::json;

#[tokio::test]
async fn sm23_strict_loopback_blocks_ssrf_and_redirects() {
    assert!(is_strict_loopback_endpoint("http://127.0.0.1:8000"));
    assert!(is_strict_loopback_endpoint("http://127.0.0.1:11434/v1"));
    assert!(is_strict_loopback_endpoint("http://[::1]:8000"));

    for bad in [
        "http://127.0.0.1:@evil.com/",
        "http://[::1].evil.com/",
        "http://localhost:8000",
        "https://127.0.0.1:8000",
        "http://user:pass@127.0.0.1:8000",
        "http://127.0.0.1:8000?redirect=1",
        "http://127.0.0.1:8000#frag",
        "http://127.0.0.2:8000",
        "http://example.com:8000",
    ] {
        assert!(!is_strict_loopback_endpoint(bad), "expected rejection for {bad}");
    }

    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async { (StatusCode::FOUND, [(axum::http::header::LOCATION, "https://example.com/")]) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let err = qualify_speculative_loopback(&base, "target", "draft").await.unwrap_err();
    assert!(err.contains("HTTP 302"), "expected non-2xx rejection on redirect, got: {err}");
}

#[test]
fn sm24_lora_propose_blocks_flag_injection_traversal_and_preserves_running_jobs() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let store = LoraJobStore::new(&data);

    let base_spec = || LoraTrainingJobSpec {
        model_repo_or_path: "mlx-community/Qwen3.5-4B-MLX-4bit".into(),
        dataset_dir: data.join("datasets/run1").to_string_lossy().into_owned(),
        adapter_out_dir: data.join("adapters/run1").to_string_lossy().into_owned(),
        iters: 50,
        lora_rank: 16,
        batch_size: 1,
        learning_rate: 1e-4,
        max_seq_length: 2048,
        resume_adapter_file: None,
        early_stop_patience: 3,
    };

    for bad in [
        { let mut s = base_spec(); s.model_repo_or_path = "--eval".into(); s },
        { let mut s = base_spec(); s.dataset_dir = "-c".into(); s },
        { let mut s = base_spec(); s.adapter_out_dir = "../escape".into(); s },
        { let mut s = base_spec(); s.adapter_out_dir = outside.join("pwn").to_string_lossy().into_owned(); s },
        { let mut s = base_spec(); s.model_repo_or_path = "repo\n--eval".into(); s },
        { let mut s = base_spec(); s.resume_adapter_file = Some("--resume".into()); s },
        { let mut s = base_spec(); s.iters = 0; s },
        { let mut s = base_spec(); s.learning_rate = f64::NAN; s },
    ] {
        let label = format!("{bad:?}");
        assert!(store.propose_job(bad).is_err(), "expected invalid spec rejection: {label}");
    }

    let mut active = store.propose_job(base_spec()).unwrap();
    active.status = "running".into();
    store.save(std::slice::from_ref(&active)).unwrap();

    for i in 0..35 {
        let mut s = base_spec();
        s.adapter_out_dir = format!("adapters/run-{i}");
        store.propose_job(s).unwrap();
    }
    let loaded = store.load().unwrap();
    assert_eq!(loaded.len(), 32);
    assert!(loaded.iter().any(|j| j.job_id == active.job_id && j.status == "running"));
}

#[test]
fn sm25_independent_secret_and_pii_flags_in_dataset_and_session_import() {
    let fake_key = "AKIAIOSFODNN7EXAMPLE";
    let conv = RecipeConversationInput {
        id: "c1".into(),
        title: "Test".into(),
        system_prompt: None,
        turns: vec![RecipeTurnInput {
            user: format!("Use key {fake_key} and email alice@example.com"),
            assistant: Some("Confirmed for alice@example.com".into()),
            thinking: None,
            rejected_assistant: None,
        }],
    };
    let pii_only = build_training_dataset(&DataRecipeRequest {
        format: DataRecipeFormat::Chatml,
        conversations: vec![conv.clone()],
        source_files: vec![],
        data_dir: None,
        include_taskmarket_playbooks: false,
        scrub_secrets: false,
        mask_pii: true,
        private_words: vec![],
        include_thinking: false,
        host_ram_bytes: 16 * 1_073_741_824,
        output_path: None,
    }).unwrap();
    assert_eq!(pii_only.secrets_redacted_count, 0);
    assert!(pii_only.pii_entities_masked_count >= 1);
    assert!(pii_only.preview_lines[0].contains(fake_key));
    assert!(!pii_only.preview_lines[0].contains("alice@example.com"));

    let secrets_only = build_training_dataset(&DataRecipeRequest {
        format: DataRecipeFormat::Chatml,
        conversations: vec![conv],
        source_files: vec![],
        data_dir: None,
        include_taskmarket_playbooks: false,
        scrub_secrets: true,
        mask_pii: false,
        private_words: vec![],
        include_thinking: false,
        host_ram_bytes: 16 * 1_073_741_824,
        output_path: None,
    }).unwrap();
    assert!(secrets_only.secrets_redacted_count >= 1);
    assert_eq!(secrets_only.pii_entities_masked_count, 0);
    assert!(!secrets_only.preview_lines[0].contains(fake_key));
    assert!(secrets_only.preview_lines[0].contains("alice@example.com"));

    let tmp = tempfile::tempdir().unwrap();
    let claude = tmp.path().join(".claude/projects/demo");
    fs::create_dir_all(&claude).unwrap();
    fs::write(
        claude.join("s1.jsonl"),
        format!("{{\"role\":\"user\",\"content\":\"Key {fake_key} for alice@example.com\"}}\n{{\"role\":\"assistant\",\"content\":\"OK\"}}\n"),
    ).unwrap();
    let imp = import_external_agent_sessions(tmp.path(), &[], false, true, &[], 5);
    assert_eq!(imp.secrets_redacted, 0);
    assert!(imp.pii_masked >= 1);
    assert!(imp.conversations[0].turns[0].user.contains(fake_key));
    assert!(!imp.conversations[0].turns[0].user.contains("alice@example.com"));
}

#[test]
fn sm22_mcp_path_confinement_blocks_out_of_root_and_secret_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let home = tmp.path().join("home");
    let lm_dir = home.join(".lmstudio/models");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&lm_dir).unwrap();
    fs::create_dir_all(&outside).unwrap();

    let outside_gguf = outside.join("secret.gguf");
    let inside_env = lm_dir.join(".env");
    let inside_txt = lm_dir.join("notes.txt");
    fs::write(&outside_gguf, b"GGUF").unwrap();
    fs::write(&inside_env, b"SECRET=1").unwrap();
    fs::write(&inside_txt, b"hello").unwrap();

    for path in [&outside_gguf, &inside_env, &inside_txt] {
        let res = dispatch_local_ai_mcp_tool(
            &data,
            &home,
            "cloak_models_adopt_scan",
            &json!({"adoptPath": path.to_string_lossy()}),
            SecurityProfile::LocalOnly,
        );
        assert!(res.is_err(), "expected adoptPath confinement failure for {}", path.display());
    }

    #[cfg(unix)]
    {
        let link = lm_dir.join("link.gguf");
        std::os::unix::fs::symlink(&outside_gguf, &link).unwrap();
        let res = dispatch_local_ai_mcp_tool(
            &data,
            &home,
            "cloak_models_adopt_scan",
            &json!({"adoptPath": link.to_string_lossy()}),
            SecurityProfile::LocalOnly,
        );
        assert!(res.is_err(), "expected symlink adoptPath rejection");
    }

    let spec_res = dispatch_local_ai_mcp_tool(
        &data,
        &home,
        "cloak_speculative_check",
        &json!({
            "targetPath": outside_gguf.to_string_lossy(),
            "draftPath": outside_gguf.to_string_lossy(),
        }),
        SecurityProfile::LocalOnly,
    );
    assert!(spec_res.is_err(), "expected out-of-root speculative targetPath rejection");
}
