use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use axum::{Router, routing::{get, post}};
use cloak_core::{
    CheckOutcome, DataRecipeFormat, DataRecipeRequest, ExecutionProfile, ExtendedEvalRequest,
    LoraJobStore, LoraTrainingJobSpec, RecipeConversationInput, RecipeTurnInput,
    adopt_local_weight_zero_copy, build_training_dataset, estimate_apple_silicon_lora_plan,
    evaluate_speculative_benchmark, import_external_agent_sessions, inspect_local_gguf_file,
    lora_job_config_path, render_mlx_lora_config_yaml, run_extended_evaluation,
    scan_adoptable_local_weights, validate_lookup_city_temp_tool_call,
};
#[cfg(unix)]
use cloak_core::inspect_local_mlx_dir;
use serde_json::{Value, json};

const MIN_SCAN_WEIGHT_BYTES: u64 = 52 * 1024 * 1024;
const GIB: u64 = 1_073_741_824;

fn write_valid_gguf(path: &Path, model_name: &str, total_len: u64) {
    let push_s = |b: &mut Vec<u8>, s: &str| {
        b.extend_from_slice(&(s.len() as u64).to_le_bytes());
        b.extend_from_slice(s.as_bytes());
    };
    let kv_s = |b: &mut Vec<u8>, k: &str, v: &str| {
        push_s(b, k);
        b.extend_from_slice(&8u32.to_le_bytes());
        push_s(b, v);
    };
    let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &1u64.to_le_bytes(), &2u64.to_le_bytes()].concat();
    kv_s(&mut raw, "general.architecture", "qwen3");
    kv_s(&mut raw, "general.name", model_name);
    if let Some(parent) = path.parent() { fs::create_dir_all(parent).unwrap(); }
    let mut f = File::create(path).unwrap();
    f.write_all(&raw).unwrap();
    f.set_len(total_len.max(raw.len() as u64)).unwrap();
}

#[test]
fn finding_3_ollama_extensionless_blob_scans_and_adopts_zero_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, data) = (tmp.path().join("home"), tmp.path().join("data"));
    let digest_hex = "a".repeat(64);
    let blob = home.join(format!(".ollama/models/blobs/sha256-{digest_hex}"));
    let manifest = home.join(".ollama/models/manifests/registry.ollama.ai/library/qwen3/4b");
    write_valid_gguf(&blob, "qwen3-4b-ollama", MIN_SCAN_WEIGHT_BYTES);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(
        &manifest,
        json!({
            "layers": [{"mediaType": "application/vnd.ollama.image.model", "digest": format!("sha256:{digest_hex}")}]
        }).to_string(),
    ).unwrap();

    let scanned = scan_adoptable_local_weights(&home, &data, 32 * GIB);
    let cand = scanned.iter().find(|c| c.source == "ollama").expect("ollama blob discovered");
    assert_eq!(cand.format, "gguf");
    assert!(!cand.already_pinned);

    let adopted = adopt_local_weight_zero_copy(Path::new(&cand.path), &data, 32 * GIB, None)
        .expect("extensionless verified Ollama GGUF blob must adopt cleanly");
    assert_eq!(adopted.display_name, "qwen3-4b-ollama");

    let rescanned = scan_adoptable_local_weights(&home, &data, 32 * GIB);
    assert!(rescanned.iter().find(|c| c.id == cand.id).unwrap().already_pinned);

    // Non-GGUF extensionless file outside Ollama GGUF magic must still be rejected.
    let bogus = home.join(format!(".ollama/models/blobs/sha256-{}", "b".repeat(64)));
    fs::write(&bogus, b"NOT_GGUF_DATA").unwrap();
    assert!(inspect_local_gguf_file(&bogus, 32 * GIB, None).is_err());
}

#[cfg(unix)]
#[test]
fn finding_4_hf_cache_symlinks_resolve_within_root_and_reject_escapes() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let (home, data, outside) = (tmp.path().join("home"), tmp.path().join("data"), tmp.path().join("outside"));
    let hf_hub = home.join(".cache/huggingface/hub");

    // 1. Confined HF GGUF snapshot symlink -> ../../blobs/<oid>
    let gguf_repo = hf_hub.join("models--unsloth--Qwen3-GGUF");
    let gguf_blob = gguf_repo.join("blobs/gguf_oid_1");
    let gguf_snap = gguf_repo.join("snapshots/rev1");
    write_valid_gguf(&gguf_blob, "qwen3-hf-q4", MIN_SCAN_WEIGHT_BYTES);
    fs::create_dir_all(&gguf_snap).unwrap();
    let gguf_link = gguf_snap.join("qwen3-q4.gguf");
    symlink("../../blobs/gguf_oid_1", &gguf_link).unwrap();

    // 2. Confined HF MLX snapshot symlinks -> ../../blobs/<oid>
    let mlx_repo = hf_hub.join("models--mlx-community--Qwen3-4bit");
    let mlx_blobs = mlx_repo.join("blobs");
    let mlx_snap = mlx_repo.join("snapshots/rev2");
    fs::create_dir_all(&mlx_blobs).unwrap();
    fs::create_dir_all(&mlx_snap).unwrap();
    fs::write(mlx_blobs.join("cfg_oid"), r#"{"model_type":"qwen3","hidden_size":2048,"num_hidden_layers":24}"#).unwrap();
    fs::write(mlx_blobs.join("tok_oid"), "{}").unwrap();
    let st_blob = mlx_blobs.join("st_oid");
    let f = File::create(&st_blob).unwrap();
    f.set_len(MIN_SCAN_WEIGHT_BYTES).unwrap();
    symlink("../../blobs/cfg_oid", mlx_snap.join("config.json")).unwrap();
    symlink("../../blobs/tok_oid", mlx_snap.join("tokenizer.json")).unwrap();
    symlink("../../blobs/st_oid", mlx_snap.join("model.safetensors")).unwrap();

    // 3. Escaping symlink pointing outside HF cache root must be ignored and rejected!
    let outside_gguf = outside.join("escaped.gguf");
    write_valid_gguf(&outside_gguf, "escaped", MIN_SCAN_WEIGHT_BYTES);
    let evil_snap = hf_hub.join("models--evil--escape/snapshots/rev3");
    fs::create_dir_all(hf_hub.join("models--evil--escape/blobs")).unwrap();
    fs::create_dir_all(&evil_snap).unwrap();
    let evil_link = evil_snap.join("escape.gguf");
    symlink(&outside_gguf, &evil_link).unwrap();

    let scanned = scan_adoptable_local_weights(&home, &data, 32 * GIB);
    let hf_gguf = scanned.iter().find(|c| c.display_name == "qwen3-q4.gguf").expect("confined HF GGUF symlink discovered");
    assert_eq!(hf_gguf.source, "huggingface");
    assert!(hf_gguf.size_bytes >= MIN_SCAN_WEIGHT_BYTES);

    let hf_mlx = scanned.iter().find(|c| c.source == "huggingface" && c.format == "mlx").expect("confined HF MLX snapshot discovered");
    assert!(hf_mlx.size_bytes >= MIN_SCAN_WEIGHT_BYTES);

    assert!(!scanned.iter().any(|c| c.display_name == "escape.gguf"), "escaping HF symlink must never be offered");
    assert!(inspect_local_gguf_file(&evil_link, 32 * GIB, None).is_err(), "escaping symlink must be rejected");

    let adopted_gguf = adopt_local_weight_zero_copy(&gguf_link, &data, 32 * GIB, None).expect("confined HF GGUF adopts");
    assert_eq!(adopted_gguf.display_name, "qwen3-hf-q4");

    let mlx_art = inspect_local_mlx_dir(&mlx_snap, true, 32 * GIB, None).expect("confined HF MLX snapshot inspects");
    assert!(mlx_art.files.iter().any(|f| f.path == "model.safetensors" && f.size_bytes == Some(MIN_SCAN_WEIGHT_BYTES)));
}

#[test]
fn finding_5_pinning_one_gguf_leaves_sibling_gguf_unpinned() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, data) = (tmp.path().join("home"), tmp.path().join("data"));
    let shared_dir = home.join(".lmstudio/models/qwen3");
    let q4 = shared_dir.join("qwen3-q4.gguf");
    let q8 = shared_dir.join("qwen3-q8.gguf");
    write_valid_gguf(&q4, "qwen3-q4", MIN_SCAN_WEIGHT_BYTES);
    write_valid_gguf(&q8, "qwen3-q8", MIN_SCAN_WEIGHT_BYTES);

    adopt_local_weight_zero_copy(&q4, &data, 64 * GIB, None).unwrap();
    let scanned = scan_adoptable_local_weights(&home, &data, 64 * GIB);
    let c4 = scanned.iter().find(|c| c.display_name == "qwen3-q4.gguf").unwrap();
    let c8 = scanned.iter().find(|c| c.display_name == "qwen3-q8.gguf").unwrap();
    assert!(c4.already_pinned, "adopted quant must be marked pinned");
    assert!(!c8.already_pinned, "sibling quant in same dir must remain adoptable");
}

#[test]
fn finding_6_duplicate_gguf_filenames_get_unique_stable_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, data) = (tmp.path().join("home"), tmp.path().join("data"));
    let a = home.join(".lmstudio/models/repo-a/model.gguf");
    let b = home.join(".lmstudio/models/repo-b/model.gguf");
    write_valid_gguf(&a, "repo-a", MIN_SCAN_WEIGHT_BYTES);
    write_valid_gguf(&b, "repo-b", MIN_SCAN_WEIGHT_BYTES);

    let first = scan_adoptable_local_weights(&home, &data, 32 * GIB);
    let second = scan_adoptable_local_weights(&home, &data, 32 * GIB);
    assert_eq!(first.len(), 2);
    assert_ne!(first[0].id, first[1].id, "duplicate filenames in different dirs must have unique IDs");
    assert_eq!(first[0].id, second[0].id, "IDs must be deterministic across rescans");
    assert_eq!(first[1].id, second[1].id);
}

#[test]
fn finding_7_codex_response_item_import_extracts_single_turn_without_double_counting() {
    let tmp = tempfile::tempdir().unwrap();
    let sess_dir = tmp.path().join(".codex/sessions/2026/12/13");
    fs::create_dir_all(&sess_dir).unwrap();
    let rollout = [
        json!({"type": "session_meta", "payload": {"id": "sess-1"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Fix the GGUF scanner"}]}}),
        json!({"type": "event_msg", "payload": {"type": "user_message", "message": "Fix the GGUF scanner"}}),
        json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": "thinking..."}]}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Added Ollama blob magic check."}]}}),
        json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "Added Ollama blob magic check."}}),
    ].into_iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n");
    fs::write(sess_dir.join("rollout-1.jsonl"), rollout).unwrap();

    let rep = import_external_agent_sessions(tmp.path(), &["codex".into()], true, true, &[], 10);
    assert_eq!(rep.conversations.len(), 1);
    assert_eq!(rep.conversations[0].turns.len(), 1, "must extract 1 turn without double-counting event_msg");
    assert_eq!(rep.conversations[0].turns[0].user, "Fix the GGUF scanner");
    assert_eq!(rep.conversations[0].turns[0].assistant.as_deref(), Some("Added Ollama blob magic check."));
}

#[test]
fn finding_8_9_10_data_recipe_dir_layout_format_commands_and_lora_rank_config() {
    let tmp = tempfile::tempdir().unwrap();
    let convs = vec![
        RecipeConversationInput {
            id: "c1".into(), title: "One".into(), system_prompt: None,
            turns: vec![RecipeTurnInput { user: "Explain Rust borrow rules".into(), assistant: Some("One mutable or many shared refs.".into()), thinking: None, rejected_assistant: Some("Use unsafe everywhere.".into()) }],
        },
        RecipeConversationInput {
            id: "c2".into(), title: "Two".into(), system_prompt: None,
            turns: vec![RecipeTurnInput { user: "Explain Arc".into(), assistant: Some("Atomic reference counting.".into()), thinking: None, rejected_assistant: Some("Raw pointer cast.".into()) }],
        },
    ];

    for (fmt, name, expected_key, is_mlx_sft) in [
        (DataRecipeFormat::Chatml, "ds-chatml", "messages", true),
        (DataRecipeFormat::Sharegpt, "ds-sharegpt", "conversations", false),
        (DataRecipeFormat::Dpo, "ds-dpo", "chosen", false),
        (DataRecipeFormat::Grpo, "ds-grpo", "reference_answer", false),
    ] {
        let ds_dir = tmp.path().join(name);
        let rep = build_training_dataset(&DataRecipeRequest {
            format: fmt, conversations: convs.clone(), source_files: vec![], data_dir: None,
            include_taskmarket_playbooks: false, scrub_secrets: true, mask_pii: true,
            private_words: vec![], include_thinking: false, host_ram_bytes: 32 * GIB,
            output_path: Some(ds_dir.clone()),
        }).unwrap();
        assert_eq!(rep.row_count, 2);
        let train_text = fs::read_to_string(ds_dir.join("train.jsonl")).unwrap();
        let valid_text = fs::read_to_string(ds_dir.join("valid.jsonl")).unwrap();
        assert!(!train_text.trim().is_empty() && !valid_text.trim().is_empty());
        let first_row: Value = serde_json::from_str(train_text.lines().next().unwrap()).unwrap();
        assert!(first_row.get(expected_key).is_some(), "format {name} missing schema key {expected_key}");

        if is_mlx_sft {
            let expected_data_flag = format!("--data '{}'", ds_dir.to_string_lossy().replace('\'', "'\"'\"'"));
            assert!(rep.mlx_lora_command.starts_with("mlx_lm.lora "));
            assert!(rep.mlx_lora_command.contains(&expected_data_flag), "ChatML --data must single-quote dataset directory, got: {}", rep.mlx_lora_command);
            assert!(!rep.mlx_lora_command.contains(".jsonl'"), "--data must not point to a .jsonl file");
            let cfg = fs::read_to_string(ds_dir.join("lora_config.yaml")).unwrap();
            assert!(cfg.contains("lora_parameters:") && cfg.contains("rank: 16"));
            assert!(rep.mlx_lora_command.contains("-c '") && rep.mlx_lora_command.contains("lora_config.yaml'"));
        } else {
            assert!(rep.mlx_lora_command.starts_with("# "), "non-SFT format {name} must not emit raw mlx_lm.lora SFT command: {}", rep.mlx_lora_command);
            assert!(rep.mlx_lora_command.contains("not "));
        }
    }

    // Disjoint train/val split when caller explicitly passes .../train.jsonl (zero leakage).
    let train_out_dir = tmp.path().join("split-file-check");
    let train_out = train_out_dir.join("train.jsonl");
    let split_rep = build_training_dataset(&DataRecipeRequest {
        format: DataRecipeFormat::Chatml, conversations: convs.clone(), source_files: vec![], data_dir: None,
        include_taskmarket_playbooks: false, scrub_secrets: true, mask_pii: true,
        private_words: vec![], include_thinking: false, host_ram_bytes: 32 * GIB,
        output_path: Some(train_out.clone()),
    }).unwrap();
    assert_eq!(split_rep.row_count, 2);
    let train_lines: Vec<String> = fs::read_to_string(&train_out).unwrap().lines().map(str::to_string).collect();
    let valid_lines: Vec<String> = fs::read_to_string(train_out_dir.join("valid.jsonl")).unwrap().lines().map(str::to_string).collect();
    assert_eq!((train_lines.len(), valid_lines.len()), (1, 1));
    assert!(valid_lines.iter().all(|v| !train_lines.contains(v)), "valid.jsonl rows must not leak into train.jsonl");

    // Shell metacharacters ($, `, ", ') in dataset path must be POSIX single-quote escaped (never double-quoted).
    #[cfg(unix)]
    let tricky_name = "ds_$(id)_\"dq\"_'sq'";
    #[cfg(not(unix))]
    let tricky_name = "ds_$(id)_'sq'";
    let tricky_dir = tmp.path().join(tricky_name);
    let tricky_rep = build_training_dataset(&DataRecipeRequest {
        format: DataRecipeFormat::Chatml, conversations: convs, source_files: vec![], data_dir: None,
        include_taskmarket_playbooks: false, scrub_secrets: true, mask_pii: true,
        private_words: vec![], include_thinking: false, host_ram_bytes: 32 * GIB,
        output_path: Some(tricky_dir.clone()),
    }).unwrap();
    let escaped_dir = tricky_dir.to_string_lossy().replace('\'', "'\"'\"'");
    assert!(tricky_rep.mlx_lora_command.contains(&format!("--data '{escaped_dir}'")), "expected POSIX single-quoted path: {}", tricky_rep.mlx_lora_command);
    assert!(!tricky_rep.mlx_lora_command.contains("--data \""), "must not wrap dataset path in expandable double quotes");

    // Finding #10: plan & job spec propagate rank 16 into trainer YAML config & argv.
    let plan = estimate_apple_silicon_lora_plan(8 * GIB, 4096, 32 * GIB, 0, 16, 1, 4);
    assert_eq!(plan.recommended_rank, 16);
    assert!(plan.mlx_command.contains("rank: 16") && plan.mlx_command.contains("-c ./cloak-dataset/lora_config.yaml"));
    assert!(render_mlx_lora_config_yaml(16, Some(16)).contains("rank: 16"));

    let data_dir = tmp.path().join("cloak-data");
    let store = LoraJobStore::new(&data_dir);
    let job = store.propose_job(LoraTrainingJobSpec {
        model_repo_or_path: "mlx-community/Qwen3.5-4B-MLX-4bit".into(),
        dataset_dir: tmp.path().join("ds-chatml").to_string_lossy().into_owned(),
        adapter_out_dir: "adapters/rank16-test".into(),
        iters: 50, lora_rank: 16, batch_size: 1, learning_rate: 1e-4,
        max_seq_length: 2048, resume_adapter_file: None, early_stop_patience: 3,
    }).unwrap();
    let cfg_path = lora_job_config_path(&job.spec);
    let cfg_body = fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_body.contains("lora_parameters:") && cfg_body.contains("rank: 16"));
    let c_pos = job.argv.iter().position(|a| a == "-c").expect("argv must pass -c config");
    assert_eq!(job.argv[c_pos + 1], cfg_path.to_string_lossy());
}

#[test]
fn finding_11_draft_speed_reports_honest_recommendation_not_runtime_mutation() {
    let faster = evaluate_speculative_benchmark(40.0, 55.0);
    assert!(faster.keep_enabled);
    assert!(faster.summary.contains("Recommendation") && faster.summary.contains("not changed"));
    assert!(!faster.summary.to_ascii_lowercase().contains("keeping enabled"));

    let slower = evaluate_speculative_benchmark(40.0, 39.0);
    assert!(!slower.keep_enabled);
    assert!(slower.summary.contains("Not recommended") && slower.summary.contains("not changed"));
    assert!(!slower.summary.to_ascii_lowercase().contains("auto-disabled"));
}

#[tokio::test]
async fn finding_12_tool_call_qualification_validates_boston_schema_arguments() {
    for bad in [
        json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp"}}]}}]}),
        json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": "{}"}}]}}]}),
        json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": "{not-json"}}]}}]}),
        json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": "{\"city\":\"   \"}"}}]}}]}),
        json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": "{\"city\":42}"}}]}}]}),
        json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": "{\"city\":\"Paris\"}"}}]}}]}),
        json!({"choices": [{"message": {"tool_calls": [{"type": "invalid", "function": {"name": "lookup_city_temp", "arguments": "{\"city\":\"Boston\"}"}}]}}]}),
    ] {
        assert!(!validate_lookup_city_temp_tool_call(&bad), "invalid tool call should fail: {bad}");
    }
    assert!(validate_lookup_city_temp_tool_call(&json!({"choices": [{"message": {"tool_calls": [{"type": "function", "function": {"name": "lookup_city_temp", "arguments": "{\"city\":\"Boston\"}"}}]}}]})));
    assert!(validate_lookup_city_temp_tool_call(&json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": {"city": "Boston, MA"}}}]}}]})));

    let make_eval = |base_url: String| {
        let mut prof = ExecutionProfile {
            profile_id: "p1".into(), artifact_id: "a1".into(), engine_name: "llama.cpp".into(), engine_build: "b1".into(),
            backend: "metal".into(), context_length: 8192, kv_cache_type_k: "q8_0".into(), kv_cache_type_v: "q8_0".into(),
            gpu_offload_layers: Some(-1), parallel_slots: 1, adapter_paths: vec![], speculative_draft_id: None,
            chat_template_hash: None, temperature: Some(0.0), top_p: None, seed: None, fingerprint: String::new(),
            ..ExecutionProfile::default()
        };
        prof.refresh_fingerprint();
        ExtendedEvalRequest {
            base_url, model_id: "m".into(), artifact_id: "a1".into(), profile: prof,
            hardware_summary: "test".into(), warmup_runs: 0, sample_runs: 1, timeout_secs: Some(10),
            run_json_fixture: false, run_tool_fixture: true, personal_prompts: vec![],
        }
    };

    let bad_app = Router::new()
        .route("/v1/models", get(|| async { axum::Json(json!({"data": [{"id": "m"}]})) }))
        .route("/v1/chat/completions", post(|axum::Json(body): axum::Json<Value>| async move {
            if body.get("tools").is_some() {
                return axum::Json(json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "lookup_city_temp", "arguments": "{}"}}]}}], "usage": {"completion_tokens": 5}}));
            }
            axum::Json(json!({"choices": [{"message": {"content": "2, 3, 5"}}], "usage": {"completion_tokens": 4}}))
        }));
    let l_bad = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bad_base = format!("http://{}", l_bad.local_addr().unwrap());
    tokio::spawn(async move { let _ = axum::serve(l_bad, bad_app).await; });
    let bad_eval = run_extended_evaluation(make_eval(bad_base)).await.unwrap();
    let bad_check = bad_eval.run.checks.iter().find(|c| c.id == "tool_call_fixture").unwrap();
    assert_eq!(bad_check.outcome, CheckOutcome::Failed);
    assert!(!bad_eval.run.passed_capabilities().contains(&"tools".to_string()));

    let good_app = Router::new()
        .route("/v1/models", get(|| async { axum::Json(json!({"data": [{"id": "m"}]})) }))
        .route("/v1/chat/completions", post(|axum::Json(body): axum::Json<Value>| async move {
            if body.get("tools").is_some() {
                return axum::Json(json!({"choices": [{"message": {"tool_calls": [{"type": "function", "function": {"name": "lookup_city_temp", "arguments": "{\"city\":\"Boston\"}"}}]}}], "usage": {"completion_tokens": 8}}));
            }
            axum::Json(json!({"choices": [{"message": {"content": "2, 3, 5"}}], "usage": {"completion_tokens": 4}}))
        }));
    let l_good = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let good_base = format!("http://{}", l_good.local_addr().unwrap());
    tokio::spawn(async move { let _ = axum::serve(l_good, good_app).await; });
    let good_eval = run_extended_evaluation(make_eval(good_base)).await.unwrap();
    let good_check = good_eval.run.checks.iter().find(|c| c.id == "tool_call_fixture").unwrap();
    assert_eq!(good_check.outcome, CheckOutcome::Passed);
    assert!(good_eval.run.passed_capabilities().contains(&"tools".to_string()));
}
