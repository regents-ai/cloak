//! Pearl M6 Qualification: `cloak pearl` CLI binary end-to-end integration tests.

use std::process::{Command, Output};

use chrono::Utc;
use cloak_core::{
    CloakConfig, NormalizedTokenUsage, PEARL_EU_BASE_URL, PearlCapability, PearlCatalogSnapshot,
    PearlConnectionProfile, PearlModelRecord, PearlPersistedState, PearlReceiptInput,
    PearlResidency, PearlUsageReceipt, SecurityProfile, save_pearl_state,
};
use serde_json::Value;

fn run(bin: &str, args: &[&str]) -> Output {
    Command::new(bin).args(args).output().unwrap()
}

fn run_ok_json(bin: &str, args: &[&str], label: &str) -> Value {
    let out = run(bin, args);
    assert!(
        out.status.success(),
        "{label} failed (code {:?}): stdout={} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("valid JSON output")
}

#[test]
fn m6_cli_pearl_status_models_validate_json_receipts_and_offline_honesty() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();
    let dir_str = dir.path().to_str().unwrap();

    let mut cfg = CloakConfig::default();
    cfg.firewall_snapshot.security_profile = SecurityProfile::PrivateCloud;
    cfg.save(&dir.path().join("config.json")).unwrap();

    let profile = PearlConnectionProfile {
        residency: PearlResidency::EnterpriseEu,
        selected_model_id: Some("pearl/eu-vision-pro".into()),
        daily_spend_cap_micro_usd: 15_000_000,
        per_request_cap_micro_usd: 1_500_000,
        max_concurrency: 3,
        ..Default::default()
    };
    let fake_key = "sk-prl-infapi-abcdef0123456789abcdef01";
    let receipt = PearlUsageReceipt::new_redacted(
        &profile,
        PearlReceiptInput {
            endpoint_host: "inference-eu.pearlresearch.ai",
            model_id: "pearl/eu-vision-pro",
            upstream_request_id: Some("req-cli-1"),
            usage: Some(&NormalizedTokenUsage {
                prompt_tokens: Some(120),
                completion_tokens: Some(40),
                cached_prompt_tokens: Some(60),
                ..Default::default()
            }),
            estimated_micro_usd: Some(250_000),
            status: "completed",
            partial_stream: false,
            client_stopped: false,
            raw_summary: &format!("Completed with token {fake_key}"),
            ..Default::default()
        },
    );
    let state = PearlPersistedState {
        profile,
        cached_catalog: Some(PearlCatalogSnapshot {
            residency: PearlResidency::EnterpriseEu,
            endpoint_origin: "inference-eu.pearlresearch.ai".into(),
            key_fingerprint_prefix: "0123456789ab".into(),
            fetched_at: Utc::now(),
            models: vec![
                PearlModelRecord {
                    id: "pearl/eu-vision-pro".into(),
                    owned_by: Some("pearl".into()),
                    created: None,
                    context_window: Some(131_072),
                    max_output_tokens: Some(8_192),
                    quantization: Some("fp8".into()),
                    input_usd_per_mtok: Some(0.8),
                    output_usd_per_mtok: Some(2.4),
                    cached_input_usd_per_mtok: Some(0.2),
                    capabilities: vec![PearlCapability::Chat, PearlCapability::Vision],
                    supported_parameters: vec!["reasoning_effort".into()],
                },
                PearlModelRecord {
                    id: "pearl/eu-fast-text".into(),
                    owned_by: Some("pearl".into()),
                    created: None,
                    context_window: Some(32_768),
                    max_output_tokens: Some(4_096),
                    quantization: None,
                    input_usd_per_mtok: Some(0.2),
                    output_usd_per_mtok: Some(0.6),
                    cached_input_usd_per_mtok: None,
                    capabilities: vec![PearlCapability::Chat],
                    supported_parameters: vec![],
                },
            ],
        }),
        recent_receipts: vec![receipt],
        daily_spend: Default::default(),
        quarantined_corrupt_path: None,
    };
    save_pearl_state(dir.path(), &state).unwrap();

    // 1. `cloak pearl status --json`
    let status = run_ok_json(
        bin,
        &["pearl", "--data-dir", dir_str, "--json", "status"],
        "pearl status",
    );
    assert_eq!(status["provider"], "pearl");
    assert_eq!(status["residency"], "enterpriseEu");
    assert_eq!(status["resolvedBaseUrl"], PEARL_EU_BASE_URL);
    assert_eq!(status["cachedModelCount"], 2);
    assert_eq!(status["allowedBySecurityProfile"], true);
    assert!(
        status["storePromptsNotice"]
            .as_str()
            .unwrap()
            .contains("Unknown")
    );

    // 2. Human-readable `cloak pearl status`
    let human = run(bin, &["pearl", "--data-dir", dir_str, "status"]);
    assert!(human.status.success());
    let human_out = String::from_utf8_lossy(&human.stdout);
    assert!(human_out.contains("Pearl Inference Platform"));
    assert!(human_out.contains("inference-eu.pearlresearch.ai"));
    assert!(human_out.contains("2 cached models"));

    // 3. `cloak pearl models --query vision --json`
    let models = run_ok_json(
        bin,
        &[
            "pearl",
            "--data-dir",
            dir_str,
            "--json",
            "models",
            "--query",
            "vision",
        ],
        "pearl models",
    );
    assert_eq!(models["count"], 1);
    assert_eq!(models["models"][0]["id"], "pearl/eu-vision-pro");

    // 4. `cloak pearl validate-json` (valid & invalid)
    let valid_json = run_ok_json(
        bin,
        &[
            "pearl",
            "--data-dir",
            dir_str,
            "--json",
            "validate-json",
            "--schema",
            r#"{"type":"object","required":["summary"],"properties":{"summary":{"type":"string","minLength":1}}}"#,
            "--candidate",
            r#"{"summary":"Ready"}"#,
        ],
        "pearl validate-json valid",
    );
    assert_eq!(valid_json["valid"], true);
    assert_eq!(valid_json["validatedBy"], "Cloak");

    let invalid_json = run_ok_json(
        bin,
        &[
            "pearl",
            "--data-dir",
            dir_str,
            "--json",
            "validate-json",
            "--schema",
            r#"{"type":"object","required":["summary"],"additionalProperties":false}"#,
            "--candidate",
            r#"{"extra":123}"#,
        ],
        "pearl validate-json invalid",
    );
    assert_eq!(invalid_json["valid"], false);
    assert!(!invalid_json["errors"].as_array().unwrap().is_empty());

    // 5. `cloak pearl receipts --limit 5 --json` redacts any embedded Pearl key.
    let receipts = run_ok_json(
        bin,
        &[
            "pearl",
            "--data-dir",
            dir_str,
            "--json",
            "receipts",
            "--limit",
            "5",
        ],
        "pearl receipts",
    );
    assert_eq!(receipts["count"], 1);
    assert_eq!(receipts["spentTodayMicroUsd"], 250_000);
    assert!(
        !receipts.to_string().contains(fake_key),
        "raw Pearl API key must never appear in CLI receipts"
    );

    // 6. Strict Offline Session honesty via CLI.
    cfg.offline_session_enforced = true;
    cfg.save(&dir.path().join("config.json")).unwrap();
    let offline_status = run_ok_json(
        bin,
        &["pearl", "--data-dir", dir_str, "--json", "status"],
        "pearl status offline",
    );
    assert_eq!(offline_status["offlineSessionEnforced"], true);
    assert_eq!(offline_status["allowedBySecurityProfile"], false);
}
