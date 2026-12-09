//! Local AI Milestones 2 & 3 + Cross-Ecosystem Bridges (Mobile Companion, Regents Web Account, Taskmarket).
//!
//! - Milestone 2: Extended warmup/sampled evaluations (`llama-bench`-style), two-profile side-by-side
//!   comparison, and closed-by-default Model & Context Inspector snapshots.
//! - Milestone 3: Platform-qualified staging workspace with drift-checked atomic apply, workflow-scoped
//!   offline readiness verification, and explicit outbound disclosure bundles for cloud escalation.
//! - Cross-Ecosystem Bridges: Export pinned GGUF/MLX studio models to paired Regents mobile devices,
//!   non-transitive `OwnedDeviceScope` seeded from optional linked Regents Web/Account devices, and
//!   secret-free portable `LocalModelRecipeBundle` export/import.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::local_models_studio::{
    ArtifactFormat, ArtifactProvenance, CheckOutcome, DEFAULT_SMOKE_TIMEOUT_SECS,
    EvaluationCheckResult, EvaluationRun, ExecutionProfile, ModelArtifact, PinnedArtifactStore,
    StudioError, is_strict_loopback_endpoint,
};
use crate::privacy_shield::PrivacyShield;
use crate::regents_account::{LinkedRegentsDevice, RegentsAccountSummary};
use crate::scrub_engine::ScrubEngine;
use crate::security_profile::{DoorRoute, PlatformKind, SecurityProfile};
use crate::storage;

// ============================================================================
// Milestone 2: Extended Benchmarks, Side-by-Side Comparison & Context Inspector
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalPromptCheck {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub expected_substring: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtendedEvalRequest {
    pub base_url: String,
    pub model_id: String,
    pub artifact_id: String,
    pub profile: ExecutionProfile,
    pub hardware_summary: String,
    #[serde(default = "default_warmup")] pub warmup_runs: u32,
    #[serde(default = "default_samples")] pub sample_runs: u32,
    #[serde(default)] pub timeout_secs: Option<u64>,
    #[serde(default = "default_true")] pub run_json_fixture: bool,
    #[serde(default = "default_true")] pub run_tool_fixture: bool,
    #[serde(default)] pub personal_prompts: Vec<PersonalPromptCheck>,
}

fn default_warmup() -> u32 { 1 }
fn default_samples() -> u32 { 3 }
fn default_true() -> bool { true }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtendedEvalSummary {
    pub run: EvaluationRun,
    pub warmup_runs: u32,
    pub samples_collected: u32,
    pub warm_ttft_median_ms: Option<u64>,
    pub decode_tok_per_sec_median: Option<f64>,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
}

fn median_u64(mut vals: Vec<u64>) -> Option<u64> {
    if vals.is_empty() { return None; }
    vals.sort_unstable();
    Some(vals[vals.len() / 2])
}

fn p95_u64(mut vals: Vec<u64>) -> Option<u64> {
    if vals.is_empty() { return None; }
    vals.sort_unstable();
    let idx = ((vals.len() as f64) * 0.95).ceil() as usize;
    Some(vals[idx.saturating_sub(1).min(vals.len() - 1)])
}

fn median_f64(mut vals: Vec<f64>) -> Option<f64> {
    if vals.is_empty() { return None; }
    vals.sort_by(|a, b| a.total_cmp(b));
    Some(vals[vals.len() / 2])
}

/// Runs warmup + repeated timed samples + structured JSON, tool-calling, and optional personal
/// regression checks strictly against a loopback endpoint. Timeouts are always `Inconclusive`.
pub async fn run_extended_evaluation(req: ExtendedEvalRequest) -> Result<ExtendedEvalSummary, StudioError> {
    if !is_strict_loopback_endpoint(&req.base_url) {
        return Err(StudioError::NonLoopbackUrl(req.base_url));
    }
    let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(DEFAULT_SMOKE_TIMEOUT_SECS).clamp(5, 90));
    let client = reqwest::Client::builder().timeout(timeout).no_proxy().build()
        .map_err(|e| StudioError::Network(e.to_string()))?;
    let base = req.base_url.trim_end_matches('/');
    let mut checks = Vec::new();

    // 1. Endpoint availability
    let t0 = Instant::now();
    let ready = client.get(format!("{base}/v1/models")).send().await.is_ok_and(|r| r.status().is_success());
    let load_elapsed = t0.elapsed().as_millis() as u64;
    let load_ms = Some(load_elapsed);
    checks.push(EvaluationCheckResult {
        id: "endpoint_ready".into(), title: "Local endpoint responds".into(),
        outcome: if ready { CheckOutcome::Passed } else { CheckOutcome::Failed },
        duration_ms: load_elapsed,
        detail: if ready { "GET /v1/models returned 200.".into() } else { "Loopback /v1/models unavailable.".into() },
        capability_tag: None,
    });

    let warmup = req.warmup_runs.min(3);
    let samples = req.sample_runs.clamp(1, 10);
    let mut sample_latencies = Vec::new();
    let mut sample_tps = Vec::new();

    if ready {
        let bench_body = serde_json::json!({
            "model": req.model_id,
            "messages": [{"role": "user", "content": "List three prime numbers separated by commas."}],
            "max_tokens": 32,
            "temperature": 0.0
        });
        for _ in 0..warmup {
            let _ = client.post(format!("{base}/v1/chat/completions")).json(&bench_body).send().await;
        }
        let mut timed_out = false;
        for _ in 0..samples {
            let ts = Instant::now();
            match client.post(format!("{base}/v1/chat/completions")).json(&bench_body).send().await {
                Ok(r) if r.status().is_success() => {
                    let dur = ts.elapsed().as_millis() as u64;
                    if let Ok(v) = r.json::<serde_json::Value>().await {
                        let txt = v.pointer("/choices/0/message/content").and_then(|s| s.as_str()).unwrap_or("").trim();
                        if !txt.is_empty() {
                            sample_latencies.push(dur);
                            if let Some(toks) = v.pointer("/usage/completion_tokens").and_then(|n| n.as_u64()) && dur > 0 {
                                sample_tps.push((toks as f64) / (dur as f64 / 1000.0));
                            }
                        }
                    }
                }
                Err(e) if e.is_timeout() => { timed_out = true; break; }
                _ => {}
            }
        }
        let outcome = if !sample_latencies.is_empty() { CheckOutcome::Passed } else if timed_out { CheckOutcome::Inconclusive } else { CheckOutcome::Failed };
        checks.push(EvaluationCheckResult {
            id: "sampled_perf".into(), title: "Warmup & sampled generation".into(), outcome,
            duration_ms: median_u64(sample_latencies.clone()).unwrap_or(0),
            detail: format!("{}/{samples} warm samples completed after {warmup} warmup run(s).", sample_latencies.len()),
            capability_tag: (outcome == CheckOutcome::Passed).then(|| "text".into()),
        });

        // 2. JSON schema fixture
        if req.run_json_fixture {
            let tj = Instant::now();
            let jbody = serde_json::json!({
                "model": req.model_id,
                "messages": [{"role": "user", "content": "Return only valid JSON: {\"status\":\"ok\",\"count\":2}"}],
                "response_format": {"type": "json_object"},
                "max_tokens": 40,
                "temperature": 0.0
            });
            match client.post(format!("{base}/v1/chat/completions")).json(&jbody).send().await {
                Ok(r) if r.status().is_success() => {
                    let dur = tj.elapsed().as_millis() as u64;
                    let content = r.json::<serde_json::Value>().await.ok()
                        .and_then(|v| v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).map(str::to_string)).unwrap_or_default();
                    let ok = serde_json::from_str::<serde_json::Value>(content.trim()).ok()
                        .is_some_and(|v| v.as_object().is_some_and(|o| o.get("status").and_then(|s| s.as_str()) == Some("ok")));
                    checks.push(EvaluationCheckResult {
                        id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                        outcome: if ok { CheckOutcome::Passed } else { CheckOutcome::Failed }, duration_ms: dur,
                        detail: if ok { "Returned valid JSON matching fixture.".into() } else { "JSON output did not satisfy fixture.".into() },
                        capability_tag: ok.then(|| "json_schema".into()),
                    });
                }
                Err(e) if e.is_timeout() => checks.push(EvaluationCheckResult {
                    id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                    outcome: CheckOutcome::Inconclusive, duration_ms: tj.elapsed().as_millis() as u64,
                    detail: "Timed out (never counted as pass).".into(), capability_tag: None,
                }),
                _ => checks.push(EvaluationCheckResult {
                    id: "json_fixture".into(), title: "Strict JSON fixture".into(),
                    outcome: CheckOutcome::Failed, duration_ms: tj.elapsed().as_millis() as u64,
                    detail: "Endpoint rejected or failed JSON fixture request.".into(), capability_tag: None,
                }),
            }
        }

        // 3. Tool-calling fixture
        if req.run_tool_fixture {
            let tt = Instant::now();
            let tbody = serde_json::json!({
                "model": req.model_id,
                "messages": [{"role": "user", "content": "Use the lookup_city_temp tool for Boston."}],
                "tools": [{
                    "type": "function",
                    "function": {
                        "name": "lookup_city_temp",
                        "description": "Look up current temperature for a city",
                        "parameters": { "type": "object", "properties": { "city": { "type": "string" } }, "required": ["city"] }
                    }
                }],
                "tool_choice": "auto",
                "max_tokens": 64,
                "temperature": 0.0
            });
            match client.post(format!("{base}/v1/chat/completions")).json(&tbody).send().await {
                Ok(r) if r.status().is_success() => {
                    let dur = tt.elapsed().as_millis() as u64;
                    let v = r.json::<serde_json::Value>().await.unwrap_or_default();
                    let called = v.pointer("/choices/0/message/tool_calls").and_then(|a| a.as_array())
                        .is_some_and(|arr| arr.iter().any(|tc| tc.pointer("/function/name").and_then(|n| n.as_str()) == Some("lookup_city_temp")));
                    checks.push(EvaluationCheckResult {
                        id: "tool_call_fixture".into(), title: "Structured tool-call fixture".into(),
                        outcome: if called { CheckOutcome::Passed } else { CheckOutcome::Failed }, duration_ms: dur,
                        detail: if called { "Model emitted valid structured tool_call for lookup_city_temp.".into() } else { "Model did not emit the expected tool_call.".into() },
                        capability_tag: called.then(|| "tools".into()),
                    });
                }
                Err(e) if e.is_timeout() => checks.push(EvaluationCheckResult {
                    id: "tool_call_fixture".into(), title: "Structured tool-call fixture".into(),
                    outcome: CheckOutcome::Inconclusive, duration_ms: tt.elapsed().as_millis() as u64,
                    detail: "Tool fixture timed out (inconclusive).".into(), capability_tag: None,
                }),
                _ => checks.push(EvaluationCheckResult {
                    id: "tool_call_fixture".into(), title: "Structured tool-call fixture".into(),
                    outcome: CheckOutcome::Failed, duration_ms: tt.elapsed().as_millis() as u64,
                    detail: "Endpoint rejected tool-call fixture.".into(), capability_tag: None,
                }),
            }
        }

        // 4. Optional personal regression prompts (early-warning local checks)
        for p in req.personal_prompts.iter().take(8) {
            let tp = Instant::now();
            let pbody = serde_json::json!({
                "model": req.model_id,
                "messages": [{"role": "user", "content": p.prompt}],
                "max_tokens": 128,
                "temperature": 0.0
            });
            match client.post(format!("{base}/v1/chat/completions")).json(&pbody).send().await {
                Ok(r) if r.status().is_success() => {
                    let dur = tp.elapsed().as_millis() as u64;
                    let txt = r.json::<serde_json::Value>().await.ok()
                        .and_then(|v| v.pointer("/choices/0/message/content").and_then(|s| s.as_str()).map(str::to_string)).unwrap_or_default();
                    let matched = txt.to_ascii_lowercase().contains(&p.expected_substring.to_ascii_lowercase());
                    checks.push(EvaluationCheckResult {
                        id: format!("personal:{}", p.id), title: p.title.clone(),
                        outcome: if matched { CheckOutcome::Passed } else { CheckOutcome::Failed }, duration_ms: dur,
                        detail: if matched { "Matched expected personal check criteria.".into() } else { "Output changed on personal regression prompt.".into() },
                        capability_tag: None,
                    });
                }
                Err(e) if e.is_timeout() => checks.push(EvaluationCheckResult {
                    id: format!("personal:{}", p.id), title: p.title.clone(),
                    outcome: CheckOutcome::Inconclusive, duration_ms: tp.elapsed().as_millis() as u64,
                    detail: "Timed out (inconclusive).".into(), capability_tag: None,
                }),
                _ => checks.push(EvaluationCheckResult {
                    id: format!("personal:{}", p.id), title: p.title.clone(),
                    outcome: CheckOutcome::Failed, duration_ms: tp.elapsed().as_millis() as u64,
                    detail: "Request failed.".into(), capability_tag: None,
                }),
            }
        }
    }

    let warm_ttft_median_ms = median_u64(sample_latencies.clone());
    let p50_ms = warm_ttft_median_ms;
    let p95_ms = p95_u64(sample_latencies.clone());
    let decode_tok_per_sec_median = median_f64(sample_tps);
    let run = EvaluationRun {
        run_id: Uuid::new_v4().to_string(),
        artifact_id: req.artifact_id,
        profile_id: req.profile.profile_id.clone(),
        profile_fingerprint: req.profile.compute_fingerprint(),
        suite_version: "extended-v1".into(),
        hardware_summary: req.hardware_summary,
        cold_load: warmup == 0,
        recorded_at: Utc::now(),
        load_ms,
        ttft_ms: warm_ttft_median_ms,
        tok_per_sec: decode_tok_per_sec_median,
        checks,
    };
    Ok(ExtendedEvalSummary {
        run, warmup_runs: warmup, samples_collected: sample_latencies.len() as u32,
        warm_ttft_median_ms, decode_tok_per_sec_median, p50_ms, p95_ms,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareTargetInput {
    pub label: String,
    pub artifact_id: String,
    pub base_url: String,
    pub model_id: String,
    pub profile_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareProfilesRequest {
    pub prompt: String,
    pub baseline: CompareTargetInput,
    pub candidate: CompareTargetInput,
    #[serde(default)] pub max_tokens: Option<u32>,
    #[serde(default)] pub timeout_secs: Option<u64>,
    #[serde(default)] pub reference_usd_per_million_tokens: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareSideResult {
    pub label: String,
    pub artifact_id: String,
    pub profile_fingerprint: String,
    pub outcome: CheckOutcome,
    pub reply: String,
    pub latency_ms: u64,
    pub output_tokens: Option<u64>,
    pub tok_per_sec: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileComparisonReport {
    pub comparison_id: String,
    pub compared_at: DateTime<Utc>,
    pub prompt: String,
    pub baseline: CompareSideResult,
    pub candidate: CompareSideResult,
    pub local_api_fees_usd: f64,
    pub cost_note: String,
    pub reference_rate_note: Option<String>,
    pub baseline_preserved_note: String,
}

async fn run_compare_side(client: &reqwest::Client, target: &CompareTargetInput, prompt: &str, max_tokens: u32) -> CompareSideResult {
    let url = format!("{}/v1/chat/completions", target.base_url.trim_end_matches('/'));
    let body = serde_json::json!({
        "model": target.model_id,
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": max_tokens,
        "temperature": 0.0
    });
    let t0 = Instant::now();
    match client.post(&url).json(&body).send().await {
        Ok(r) if r.status().is_success() => {
            let ms = t0.elapsed().as_millis() as u64;
            let v = r.json::<serde_json::Value>().await.unwrap_or_default();
            let reply = v.pointer("/choices/0/message/content").and_then(|s| s.as_str()).unwrap_or("").to_string();
            let toks = v.pointer("/usage/completion_tokens").and_then(|n| n.as_u64());
            let tps = toks.filter(|_| ms > 0).map(|t| (t as f64) / (ms as f64 / 1000.0));
            CompareSideResult {
                label: target.label.clone(), artifact_id: target.artifact_id.clone(),
                profile_fingerprint: target.profile_fingerprint.clone(),
                outcome: if reply.trim().is_empty() { CheckOutcome::Failed } else { CheckOutcome::Passed },
                reply, latency_ms: ms, output_tokens: toks, tok_per_sec: tps, error: None,
            }
        }
        Ok(r) => CompareSideResult {
            label: target.label.clone(), artifact_id: target.artifact_id.clone(),
            profile_fingerprint: target.profile_fingerprint.clone(), outcome: CheckOutcome::Failed,
            reply: String::new(), latency_ms: t0.elapsed().as_millis() as u64, output_tokens: None, tok_per_sec: None,
            error: Some(format!("HTTP {}", r.status().as_u16())),
        },
        Err(e) => CompareSideResult {
            label: target.label.clone(), artifact_id: target.artifact_id.clone(),
            profile_fingerprint: target.profile_fingerprint.clone(),
            outcome: if e.is_timeout() { CheckOutcome::Inconclusive } else { CheckOutcome::Failed },
            reply: String::new(), latency_ms: t0.elapsed().as_millis() as u64, output_tokens: None, tok_per_sec: None,
            error: Some(if e.is_timeout() { "Timed out (inconclusive)".into() } else { e.to_string() }),
        },
    }
}

/// Runs the exact same prompt sequentially against a pinned baseline and candidate over loopback,
/// preserving the baseline configuration untouched unless the user explicitly switches.
pub async fn compare_two_profiles(req: CompareProfilesRequest) -> Result<ProfileComparisonReport, StudioError> {
    if !is_strict_loopback_endpoint(&req.baseline.base_url) { return Err(StudioError::NonLoopbackUrl(req.baseline.base_url)); }
    if !is_strict_loopback_endpoint(&req.candidate.base_url) { return Err(StudioError::NonLoopbackUrl(req.candidate.base_url)); }
    let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(DEFAULT_SMOKE_TIMEOUT_SECS).clamp(5, 90));
    let client = reqwest::Client::builder().timeout(timeout).no_proxy().build()
        .map_err(|e| StudioError::Network(e.to_string()))?;
    let max_toks = req.max_tokens.unwrap_or(192).clamp(16, 1024);
    let baseline = run_compare_side(&client, &req.baseline, &req.prompt, max_toks).await;
    let candidate = run_compare_side(&client, &req.candidate, &req.prompt, max_toks).await;
    let total_toks = baseline.output_tokens.unwrap_or(0) + candidate.output_tokens.unwrap_or(0) + (req.prompt.len() as u64 / 4).max(1) * 2;
    let reference_rate_note = req.reference_usd_per_million_tokens.filter(|r| *r > 0.0).map(|rate| {
        let est = (total_toks as f64 / 1_000_000.0) * rate;
        format!("Illustrative reference estimate (~${est:.5} at ${rate:.2}/1M tokens, dated Dec 2026); not guaranteed savings.")
    });
    Ok(ProfileComparisonReport {
        comparison_id: Uuid::new_v4().to_string(),
        compared_at: Utc::now(),
        prompt: req.prompt,
        baseline,
        candidate,
        local_api_fees_usd: 0.0,
        cost_note: "Local API fees: $0 (hardware, electricity, and setup remain real costs).".into(),
        reference_rate_note,
        baseline_preserved_note: "Your pinned baseline configuration was not modified. Reject the candidate cleanly or pin it side-by-side.".into(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextInspectorInput {
    pub system_chars: usize,
    pub rag_chars: usize,
    pub attachment_chars: usize,
    pub history_chars: usize,
    pub reserved_reply_tokens: u32,
    pub context_window_limit: u32,
    pub active_artifact: Option<ModelArtifact>,
    pub active_profile: Option<ExecutionProfile>,
    #[serde(default)] pub valid_eval_checks_passed: Vec<String>,
    #[serde(default)] pub kv_cache_mode: Option<String>,
    #[serde(default)] pub kv_cache_entries: Option<usize>,
    #[serde(default)] pub observed_free_ram_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextInspectorSnapshot {
    pub system_tokens: u32,
    pub rag_tokens: u32,
    pub attachment_tokens: u32,
    pub history_tokens: u32,
    pub reserved_reply_tokens: u32,
    pub total_estimated_tokens: u32,
    pub context_window_limit: u32,
    pub utilization_pct: f32,
    pub will_truncate: bool,
    pub active_model_label: String,
    pub active_format: Option<ArtifactFormat>,
    pub pinned_revision_short: Option<String>,
    pub profile_fingerprint: Option<String>,
    pub kv_cache_summary: String,
    pub headroom_note: String,
    pub verified_checks: Vec<String>,
}

pub fn build_context_inspector_snapshot(input: &ContextInspectorInput) -> ContextInspectorSnapshot {
    let est = |chars: usize| ((chars as u64).div_ceil(4)).min(u64::from(u32::MAX)) as u32;
    let (sys, rag, att, hist) = (est(input.system_chars), est(input.rag_chars), est(input.attachment_chars), est(input.history_chars));
    let total = sys.saturating_add(rag).saturating_add(att).saturating_add(hist).saturating_add(input.reserved_reply_tokens);
    let limit = input.context_window_limit.max(512);
    let utilization_pct = ((total as f32 / limit as f32) * 100.0).min(999.0);
    let pinned_revision_short = input.active_artifact.as_ref().and_then(|a| match &a.provenance {
        ArtifactProvenance::HuggingFace { revision, .. } => Some(revision.chars().take(10).collect()),
        ArtifactProvenance::LocalFile { .. } => a.files.first().and_then(|f| f.sha256.as_ref().map(|s| s.chars().take(10).collect())),
    });
    let kv_cache_summary = match (&input.kv_cache_mode, input.kv_cache_entries) {
        (Some(m), Some(n)) => format!("Encrypted on-disk prefix cache ({m} · {n} cached prefix{})", if n == 1 { "" } else { "es" }),
        _ => "RAM-only session KV state".into(),
    };
    let headroom_note = match input.observed_free_ram_bytes {
        Some(b) => format!("Recent OS observation: {:.1} GB available RAM (not a hard reservation).", b as f64 / 1_073_741_824.0),
        None => "Current headroom not sampled yet.".into(),
    };
    ContextInspectorSnapshot {
        system_tokens: sys, rag_tokens: rag, attachment_tokens: att, history_tokens: hist,
        reserved_reply_tokens: input.reserved_reply_tokens, total_estimated_tokens: total,
        context_window_limit: limit, utilization_pct, will_truncate: total > limit,
        active_model_label: input.active_artifact.as_ref().map(|a| a.display_name.clone()).unwrap_or_else(|| "Built-in local model".into()),
        active_format: input.active_artifact.as_ref().map(|a| a.format),
        pinned_revision_short,
        profile_fingerprint: input.active_profile.as_ref().map(|p| p.fingerprint.clone()),
        kv_cache_summary, headroom_note,
        verified_checks: input.valid_eval_checks_passed.clone(),
    }
}

// ============================================================================
// Milestone 3: Isolated Staging Workspace, Offline Readiness & Cloud Escalation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlatformIsolationLevel { EnforcedSandbox, StagingDirectoryOnly }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformIsolationPosture {
    pub platform: PlatformKind,
    pub level: PlatformIsolationLevel,
    pub mechanism: String,
    pub note: String,
}

/// Reports the honest execution isolation posture on this OS.
/// Never equates Windows Job Objects with filesystem/network isolation.
pub fn detect_platform_isolation_posture() -> PlatformIsolationPosture {
    let platform = PlatformKind::current();
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").is_file() {
            return PlatformIsolationPosture {
                platform, level: PlatformIsolationLevel::EnforcedSandbox,
                mechanism: "macOS Seatbelt (sandbox-exec) + private staging workspace".into(),
                note: "Tasks run in a private staging workspace with network/filesystem restrictions; original project files stay untouched until you approve the diff.".into(),
            };
        }
        PlatformIsolationPosture {
            platform, level: PlatformIsolationLevel::StagingDirectoryOnly,
            mechanism: "Private staging workspace (sandbox-exec unavailable)".into(),
            note: "Original project files stay untouched until diff approval, but OS process sandboxing is unavailable.".into(),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let caps = crate::linux_sandbox::probe_linux_sandbox_capabilities();
        if caps.bwrap_path.is_some() || caps.landlock_supported {
            return PlatformIsolationPosture {
                platform, level: PlatformIsolationLevel::EnforcedSandbox,
                mechanism: "Linux bubblewrap / Landlock + private staging workspace".into(),
                note: "Tasks run inside an isolated staging workspace; original project files stay untouched until you approve the diff.".into(),
            };
        }
        PlatformIsolationPosture {
            platform, level: PlatformIsolationLevel::StagingDirectoryOnly,
            mechanism: "Private staging workspace (bubblewrap/Landlock unavailable)".into(),
            note: "Original project files stay untouched until diff approval, but Linux kernel sandboxing is unavailable on this host.".into(),
        }
    }
    #[cfg(target_os = "windows")]
    {
        PlatformIsolationPosture {
            platform, level: PlatformIsolationLevel::StagingDirectoryOnly,
            mechanism: "Private staging workspace (Job Objects are process/resource limits only)".into(),
            note: "Windows Job Objects do not provide filesystem/network isolation; full OS isolation requires the Sealed Hyper-V MicroVM. Original project files remain untouched until you review and approve the exact diff.".into(),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        PlatformIsolationPosture {
            platform, level: PlatformIsolationLevel::StagingDirectoryOnly,
            mechanism: "Private staging workspace".into(),
            note: "Original project files stay untouched until diff approval.".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedWorkspaceSession {
    pub session_id: String,
    pub created_at: DateTime<Utc>,
    pub project_root: String,
    pub staging_dir: String,
    pub baseline_hashes: BTreeMap<String, String>,
    pub isolation_posture: PlatformIsolationPosture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StagedFileChangeKind { Added, Modified, Deleted }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFileDiff {
    pub relative_path: String,
    pub kind: StagedFileChangeKind,
    pub baseline_sha256: Option<String>,
    pub staged_sha256: Option<String>,
    pub preview_diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedDiffManifest {
    pub session_id: String,
    pub manifest_sha256: String,
    pub changes: Vec<StagedFileDiff>,
    pub isolation_posture: PlatformIsolationPosture,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileStagedApprovalSummary {
    pub session_id: String,
    pub title: String,
    pub file_count: usize,
    pub manifest_sha256_prefix: String,
    pub isolation_mechanism: String,
    pub paths: Vec<String>,
}

impl StagedDiffManifest {
    /// Secret-free summary for optional paired Regents Mobile App inspection/approval.
    pub fn to_mobile_approval_summary(&self) -> MobileStagedApprovalSummary {
        MobileStagedApprovalSummary {
            session_id: self.session_id.clone(),
            title: format!("Apply {} staged file change{}", self.changes.len(), if self.changes.len() == 1 { "" } else { "s" }),
            file_count: self.changes.len(),
            manifest_sha256_prefix: self.manifest_sha256.chars().take(16).collect(),
            isolation_mechanism: self.isolation_posture.mechanism.clone(),
            paths: self.changes.iter().take(12).map(|c| c.relative_path.clone()).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedApplyOutcome {
    pub applied_paths: Vec<String>,
    pub deleted_paths: Vec<String>,
    pub manifest_sha256: String,
}

fn validate_safe_rel_path(rel: &str) -> Result<PathBuf, StudioError> {
    let p = Path::new(rel.trim());
    if p.as_os_str().is_empty() || p.is_absolute() {
        return Err(StudioError::InvalidRef(format!("unsafe relative path `{rel}`")));
    }
    for comp in p.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(StudioError::InvalidRef(format!("path traversal rejected in `{rel}`")));
        }
    }
    if crate::private_inbox::is_refused_secret_file(p) {
        return Err(StudioError::PolicyBlocked(format!("Refused secret/credential file `{rel}` from staging workspace.")));
    }
    Ok(p.to_path_buf())
}

fn sha256_bytes_hex(bytes: &[u8]) -> String { hex::encode(Sha256::digest(bytes)) }

fn simple_line_diff(before: &str, after: &str) -> String {
    let mut out = Vec::new();
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    for line in &old {
        if !new.contains(line) { out.push(format!("- {line}")); }
        if out.len() >= 20 { break; }
    }
    for line in &new {
        if !old.contains(line) { out.push(format!("+ {line}")); }
        if out.len() >= 40 { break; }
    }
    out.join("\n")
}

/// Creates a private `0700` staging copy of explicitly approved project files, recording
/// baseline SHA-256 digests so original project files remain untouched until drift-checked apply.
pub fn create_staged_workspace(
    project_root: &Path,
    selected_rel_paths: &[String],
    staging_root: &Path,
) -> Result<StagedWorkspaceSession, StudioError> {
    let canonical_root = fs::canonicalize(project_root)?;
    let session_id = format!("stage-{}", &Uuid::new_v4().to_string()[..12]);
    let staging_dir = staging_root.join(&session_id);
    storage::make_owner_only_dir(&staging_dir)?;
    let mut baseline_hashes = BTreeMap::new();
    for raw_rel in selected_rel_paths {
        let rel = validate_safe_rel_path(raw_rel)?;
        let src = canonical_root.join(&rel);
        let canonical_src = fs::canonicalize(&src)?;
        if !canonical_src.starts_with(&canonical_root) || !canonical_src.is_file() {
            return Err(StudioError::PolicyBlocked(format!("Symlink or path outside project root rejected: {raw_rel}")));
        }
        let bytes = fs::read(&canonical_src)?;
        let rel_key = rel.to_string_lossy().replace('\\', "/");
        baseline_hashes.insert(rel_key, sha256_bytes_hex(&bytes));
        let dst = staging_dir.join(&rel);
        if let Some(parent) = dst.parent() { storage::make_owner_only_dir(parent)?; }
        storage::write_owner_only_atomically(&dst, &bytes)?;
    }
    Ok(StagedWorkspaceSession {
        session_id, created_at: Utc::now(),
        project_root: canonical_root.to_string_lossy().into_owned(),
        staging_dir: staging_dir.to_string_lossy().into_owned(),
        baseline_hashes,
        isolation_posture: detect_platform_isolation_posture(),
    })
}

fn collect_relative_files(root: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    for entry in fs::read_dir(cur)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() { collect_relative_files(root, &p, out)?; }
        else if p.is_file() && let Ok(rel) = p.strip_prefix(root) {
            out.insert(rel.to_string_lossy().replace('\\', "/"), fs::read(&p)?);
        }
    }
    Ok(())
}

use std::io;

pub fn build_staged_diff_manifest(session: &StagedWorkspaceSession) -> Result<StagedDiffManifest, StudioError> {
    let staging_dir = Path::new(&session.staging_dir);
    let project_root = Path::new(&session.project_root);
    let mut staged_files = BTreeMap::new();
    if staging_dir.is_dir() { collect_relative_files(staging_dir, staging_dir, &mut staged_files)?; }

    let mut all_paths = BTreeSet::new();
    for k in session.baseline_hashes.keys() { all_paths.insert(k.clone()); }
    for k in staged_files.keys() { all_paths.insert(k.clone()); }

    let mut changes = Vec::new();
    let mut manifest_hasher = Sha256::new();
    for rel in all_paths {
        let _ = validate_safe_rel_path(&rel)?;
        let base_sha = session.baseline_hashes.get(&rel);
        let staged = staged_files.get(&rel);
        match (base_sha, staged) {
            (Some(b), Some(s_bytes)) => {
                let s_sha = sha256_bytes_hex(s_bytes);
                if &s_sha != b {
                    let orig_text = fs::read_to_string(project_root.join(&rel)).unwrap_or_default();
                    let staged_text = String::from_utf8_lossy(s_bytes);
                    manifest_hasher.update(format!("M:{rel}:{b}:{s_sha}\n").as_bytes());
                    changes.push(StagedFileDiff {
                        relative_path: rel, kind: StagedFileChangeKind::Modified,
                        baseline_sha256: Some(b.clone()), staged_sha256: Some(s_sha),
                        preview_diff: simple_line_diff(&orig_text, &staged_text),
                    });
                }
            }
            (None, Some(s_bytes)) => {
                let s_sha = sha256_bytes_hex(s_bytes);
                let staged_text = String::from_utf8_lossy(s_bytes);
                manifest_hasher.update(format!("A:{rel}:{s_sha}\n").as_bytes());
                changes.push(StagedFileDiff {
                    relative_path: rel, kind: StagedFileChangeKind::Added,
                    baseline_sha256: None, staged_sha256: Some(s_sha),
                    preview_diff: simple_line_diff("", &staged_text),
                });
            }
            (Some(b), None) => {
                manifest_hasher.update(format!("D:{rel}:{b}\n").as_bytes());
                changes.push(StagedFileDiff {
                    relative_path: rel, kind: StagedFileChangeKind::Deleted,
                    baseline_sha256: Some(b.clone()), staged_sha256: None,
                    preview_diff: "- (file removed in staging)".into(),
                });
            }
            (None, None) => {}
        }
    }
    Ok(StagedDiffManifest {
        session_id: session.session_id.clone(),
        manifest_sha256: hex::encode(manifest_hasher.finalize()),
        changes,
        isolation_posture: session.isolation_posture.clone(),
    })
}

/// Applies an approved staged diff manifest to `project_root` ONLY if:
/// 1. The current staging manifest hash still matches `approved_manifest_sha256`, AND
/// 2. Every original target file in `project_root` still matches its recorded `baseline_sha256`
///    (fail-closed drift protection so stale approvals never overwrite newer work).
pub fn apply_staged_diff(
    session: &StagedWorkspaceSession,
    approved_manifest_sha256: &str,
) -> Result<StagedApplyOutcome, StudioError> {
    let manifest = build_staged_diff_manifest(session)?;
    if manifest.manifest_sha256 != approved_manifest_sha256.trim() {
        return Err(StudioError::PolicyBlocked("Staging workspace changed after approval; review the updated diff before applying.".into()));
    }
    let project_root = Path::new(&session.project_root);
    let staging_dir = Path::new(&session.staging_dir);

    // Phase 1: Drift-check every target file BEFORE writing a single byte.
    for change in &manifest.changes {
        let rel = validate_safe_rel_path(&change.relative_path)?;
        let dst = project_root.join(&rel);
        match (&change.kind, &change.baseline_sha256) {
            (StagedFileChangeKind::Added, _) => {
                if dst.exists() {
                    return Err(StudioError::PolicyBlocked(format!("Drift detected: `{}` already exists in project root; apply aborted with zero files overwritten.", change.relative_path)));
                }
            }
            (StagedFileChangeKind::Modified | StagedFileChangeKind::Deleted, Some(expected_base)) => {
                let current_bytes = fs::read(&dst).map_err(|_| StudioError::PolicyBlocked(format!("Drift detected: `{}` was removed or became unreadable before apply.", change.relative_path)))?;
                let actual_sha = sha256_bytes_hex(&current_bytes);
                if &actual_sha != expected_base {
                    return Err(StudioError::PolicyBlocked(format!("Drift detected: `{}` was modified outside Cloak since staging; apply aborted with zero files overwritten.", change.relative_path)));
                }
            }
            _ => {}
        }
    }

    // Phase 2: Apply approved changes atomically.
    let mut applied_paths = Vec::new();
    let mut deleted_paths = Vec::new();
    for change in &manifest.changes {
        let rel = validate_safe_rel_path(&change.relative_path)?;
        let dst = project_root.join(&rel);
        match change.kind {
            StagedFileChangeKind::Added | StagedFileChangeKind::Modified => {
                let bytes = fs::read(staging_dir.join(&rel))?;
                if let Some(parent) = dst.parent() { fs::create_dir_all(parent)?; }
                storage::write_owner_only_atomically(&dst, &bytes)?;
                applied_paths.push(change.relative_path.clone());
            }
            StagedFileChangeKind::Deleted => {
                if dst.exists() { fs::remove_file(&dst)?; }
                deleted_paths.push(change.relative_path.clone());
            }
        }
    }
    Ok(StagedApplyOutcome { applied_paths, deleted_paths, manifest_sha256: manifest.manifest_sha256 })
}

// ---- Workflow-Scoped Offline Readiness Verification ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineReadinessInput {
    pub workflow_name: String,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub has_verified_local_model: bool,
    pub active_model_label: Option<String>,
    pub local_engine_available: bool,
    pub rag_folder_count: usize,
    pub requires_rag_folders: bool,
    pub offline_dataset_count: usize,
    pub requires_offline_dataset: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadinessCheckItem {
    pub id: String,
    pub label: String,
    pub ready: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineReadinessReport {
    pub workflow_name: String,
    pub ready_offline: bool,
    pub items: Vec<ReadinessCheckItem>,
    pub summary: String,
}

pub fn check_offline_readiness(input: &OfflineReadinessInput) -> OfflineReadinessReport {
    let mut items = vec![
        ReadinessCheckItem {
            id: "verified_model".into(), label: "Pinned local model verified on disk".into(),
            ready: input.has_verified_local_model,
            detail: if input.has_verified_local_model {
                format!("Installed & verified: {}.", input.active_model_label.as_deref().unwrap_or("Local model"))
            } else { "Install and verify a supported local GGUF or MLX model first.".into() },
        },
        ReadinessCheckItem {
            id: "local_engine".into(), label: "Local inference engine ready".into(),
            ready: input.local_engine_available,
            detail: if input.local_engine_available { "Local runtime binary or loopback server is available.".into() } else { "Local runtime is unavailable on this device.".into() },
        },
    ];
    if input.requires_rag_folders {
        items.push(ReadinessCheckItem {
            id: "local_rag".into(), label: "Approved local folders indexed".into(),
            ready: input.rag_folder_count > 0,
            detail: if input.rag_folder_count > 0 { format!("{} local folder(s) indexed offline.", input.rag_folder_count) } else { "Add and index at least one local folder.".into() },
        });
    }
    if input.requires_offline_dataset {
        items.push(ReadinessCheckItem {
            id: "offline_data".into(), label: "Offline reference pack installed".into(),
            ready: input.offline_dataset_count > 0,
            detail: if input.offline_dataset_count > 0 { format!("{} offline pack(s) installed.", input.offline_dataset_count) } else { "Download the required offline pack before disconnecting.".into() },
        });
    }
    let ready_offline = items.iter().all(|i| i.ready);
    let summary = if ready_offline {
        format!("Ready for offline workflow `{}` (policy: {}, strict offline session: {}).", input.workflow_name, input.security_profile.short_title(), if input.offline_session_enforced { "on" } else { "off" })
    } else {
        format!("Not yet ready for offline workflow `{}`; resolve the missing item(s) above before disconnecting.", input.workflow_name)
    };
    OfflineReadinessReport { workflow_name: input.workflow_name.clone(), ready_offline, items, summary }
}

// ---- Explicit Outbound Disclosure Bundle ("Escalate This Turn") ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EscalationBuildRequest {
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub destination_route: DoorRoute,
    pub target_model: String,
    pub selected_prompt: String,
    #[serde(default)] pub selected_local_answer: Option<String>,
    #[serde(default)] pub selected_context_excerpts: Vec<String>,
    #[serde(default)] pub selected_attachment_names: Vec<String>,
    #[serde(default)] pub earlier_turns_omitted: usize,
    #[serde(default)] pub private_terms: Vec<String>,
    #[serde(default)] pub mask_entities: bool,
    #[serde(default)] pub spend_limit_micro_usd: Option<u64>,
    #[serde(default)] pub candidate_fallback_routes: Vec<DoorRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudEscalationBundle {
    pub destination_route: DoorRoute,
    pub destination_host: String,
    pub target_model: String,
    pub outbound_payload: String,
    pub included_sections: Vec<String>,
    pub omitted_earlier_turns: usize,
    pub completeness_warning: Option<String>,
    pub secrets_scrubbed_count: usize,
    pub secret_kinds: Vec<String>,
    pub entities_masked_count: usize,
    pub spend_limit_micro_usd: Option<u64>,
    pub allowed_fallback_routes: Vec<DoorRoute>,
    pub single_turn_only: bool,
    pub approval_fingerprint: String,
}

/// Builds a fresh, explicit outbound cloud escalation payload from ONLY user-selected inputs.
/// Never attaches omitted earlier local turns automatically and binds approval to a SHA-256 fingerprint.
pub fn prepare_cloud_escalation_bundle(req: &EscalationBuildRequest) -> Result<CloudEscalationBundle, StudioError> {
    if req.offline_session_enforced {
        return Err(StudioError::PolicyBlocked("Cloud escalation is blocked while Strict Offline Session is enabled.".into()));
    }
    if req.destination_route == DoorRoute::Local {
        return Err(StudioError::InvalidRef("Choose a cloud destination route for cloud escalation.".into()));
    }
    if let Some(refusal) = req.security_profile.route_refusal(req.destination_route) {
        return Err(StudioError::PolicyBlocked(refusal));
    }
    let prompt = req.selected_prompt.trim();
    if prompt.is_empty() {
        return Err(StudioError::InvalidRef("Selected prompt is empty.".into()));
    }

    let mut sections = vec!["Selected prompt".to_string()];
    let mut parts = vec![prompt.to_string()];
    if let Some(ans) = req.selected_local_answer.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        sections.push("Selected local draft answer".into());
        parts.push(format!("---\nPrevious local draft:\n{ans}"));
    }
    if !req.selected_context_excerpts.is_empty() {
        sections.push(format!("{} explicitly selected context excerpt(s)", req.selected_context_excerpts.len()));
        parts.push(format!("---\nSelected context:\n{}", req.selected_context_excerpts.join("\n\n")));
    }
    if !req.selected_attachment_names.is_empty() {
        sections.push(format!("Explicitly selected attachment(s): {}", req.selected_attachment_names.join(", ")));
    }
    let raw_payload = parts.join("\n\n");
    let secret_hits = PrivacyShield::detect_secrets(&raw_payload);
    let secret_kinds: Vec<String> = secret_hits.iter().map(|s| s.kind.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let scrubbed = ScrubEngine::scrub_text(&raw_payload, req.mask_entities, &req.private_terms);

    let lower = prompt.to_ascii_lowercase();
    let references_earlier = ["above", "earlier", "those two", "previous", "compare them", "that file"].iter().any(|k| lower.contains(k));
    let completeness_warning = (req.earlier_turns_omitted > 0 && req.selected_context_excerpts.is_empty() && references_earlier).then(|| {
        format!("{} earlier local turn(s) are NOT attached. If this prompt refers to earlier context, select those excerpts explicitly before sending.", req.earlier_turns_omitted)
    });

    let allowed_fallback_routes: Vec<DoorRoute> = req.candidate_fallback_routes.iter().copied()
        .filter(|r| *r != DoorRoute::Local && req.security_profile.allows_route(*r))
        .collect::<BTreeSet<_>>().into_iter().collect();

    let mut fp = Sha256::new();
    fp.update(req.destination_route.as_str().as_bytes());
    fp.update(b"|");
    fp.update(req.target_model.as_bytes());
    fp.update(b"|");
    fp.update(scrubbed.scrubbed.as_bytes());
    let approval_fingerprint = hex::encode(fp.finalize())[..24].to_string();

    Ok(CloudEscalationBundle {
        destination_route: req.destination_route,
        destination_host: req.destination_route.destination_host().into(),
        target_model: req.target_model.clone(),
        outbound_payload: scrubbed.scrubbed,
        included_sections: sections,
        omitted_earlier_turns: req.earlier_turns_omitted,
        completeness_warning,
        secrets_scrubbed_count: scrubbed.secret_count,
        secret_kinds,
        entities_masked_count: scrubbed.entity_count,
        spend_limit_micro_usd: req.spend_limit_micro_usd,
        allowed_fallback_routes,
        single_turn_only: true,
        approval_fingerprint,
    })
}

// ============================================================================
// Cross-Ecosystem Bridges: Regents Mobile App & Regents Web App / Account
// ============================================================================

/// Pinned GGUF/MLX studio model record exposed to the paired Regents mobile companion over E2EE LAN/Tailscale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileMeshPinnedModel {
    pub id: String,
    pub name: String,
    pub family: String,
    pub format: ArtifactFormat,
    pub commit_sha: Option<String>,
    pub size_bytes: u64,
    pub loaded: bool,
    pub pinned: bool,
    pub active_for_connected_apps: bool,
    pub context_window: u32,
    pub capabilities: Vec<String>,
    pub verified_checks: Vec<String>,
    pub measured_tok_per_sec: Option<f64>,
    pub apple_silicon_mlx: bool,
}

/// Exports verified installed Studio artifacts so a paired Regents Mobile App automatically discovers
/// the user's pinned custom GGUF & MLX models with accurate capabilities and measured speed.
pub fn export_pinned_models_for_mobile_companion(store: &PinnedArtifactStore) -> Vec<MobileMeshPinnedModel> {
    store.data.artifacts.iter().filter(|a| a.files_verified).map(|art| {
        let prof = store.data.profiles.iter().find(|p| p.artifact_id == art.artifact_id);
        let valid_runs = prof.map(|p| store.valid_evaluations_for(p)).unwrap_or_default();
        let latest = valid_runs.last().copied();
        let mut caps = BTreeSet::from(["chat".to_string()]);
        if art.has_mmproj_sibling
            || art.gguf_metadata.as_ref().is_some_and(|m| m.has_vision_projector)
            || art.mlx_metadata.as_ref().is_some_and(|m| m.has_vision_config && m.has_vision_processor)
        {
            caps.insert("vision".into());
        }
        if let Some(m) = &art.gguf_metadata {
            for c in &m.capabilities { caps.insert(c.clone()); }
        }
        let mut verified = BTreeSet::new();
        for r in &valid_runs {
            for c in &r.checks {
                if c.outcome == CheckOutcome::Passed { verified.insert(c.id.clone()); }
            }
            for tag in r.passed_capabilities() { caps.insert(tag); }
        }
        let commit_sha = match &art.provenance {
            ArtifactProvenance::HuggingFace { revision, .. } => Some(revision.clone()),
            ArtifactProvenance::LocalFile { .. } => art.files.first().and_then(|f| f.sha256.clone()),
        };
        let ctx = prof.map(|p| p.context_length)
            .or_else(|| art.gguf_metadata.as_ref().and_then(|m| m.context_length))
            .or_else(|| art.mlx_metadata.as_ref().and_then(|m| m.max_position_embeddings))
            .unwrap_or(8_192);
        MobileMeshPinnedModel {
            id: art.artifact_id.clone(),
            name: art.display_name.clone(),
            family: if art.format == ArtifactFormat::MlxSnapshot { "vmlx".into() } else { "gguf".into() },
            format: art.format,
            commit_sha,
            size_bytes: art.resource_estimate.download_bytes_known.unwrap_or(0),
            loaded: false,
            pinned: true,
            active_for_connected_apps: store.data.active_artifact_id.as_deref() == Some(art.artifact_id.as_str()),
            context_window: ctx,
            capabilities: caps.into_iter().collect(),
            verified_checks: verified.into_iter().collect(),
            measured_tok_per_sec: latest.and_then(|r| r.tok_per_sec),
            apple_silicon_mlx: art.format == ArtifactFormat::MlxSnapshot,
        }
    }).collect()
}

/// Non-transitive approved owned-device scope seeded from linked Regents Web/Account devices.
/// Distinct from `LocalOnly` (on-device) and mathematically restricted to narrow-only on forwarding/fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedOwnedDevice {
    pub device_id: String,
    pub label: String,
    pub platform: String,
    pub box_pub_key_b64_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedDeviceScope {
    pub scope_id: String,
    pub created_at: DateTime<Utc>,
    pub execution_classification: String,
    pub non_transitive: bool,
    pub approved_devices: Vec<ApprovedOwnedDevice>,
}

pub fn build_owned_device_scope_from_regents_account(
    profile: SecurityProfile,
    account: &RegentsAccountSummary,
    selected_device_ids: &[String],
) -> Result<OwnedDeviceScope, StudioError> {
    if !profile.allows_cloud_integrations() {
        return Err(StudioError::PolicyBlocked("Linked Regents Account devices require Cloud allowed (PrivateCloud) and remain distinct from LocalOnly on-device execution.".into()));
    }
    let wanted: BTreeSet<&str> = selected_device_ids.iter().map(String::as_str).collect();
    let approved_devices: Vec<ApprovedOwnedDevice> = account.linked_devices.iter()
        .filter(|d: &&LinkedRegentsDevice| (wanted.is_empty() || wanted.contains(d.device_id.as_str())) && !d.box_pub_key_b64_url.trim().is_empty())
        .map(|d| ApprovedOwnedDevice {
            device_id: d.device_id.clone(), label: d.label.clone(),
            platform: d.platform.clone(), box_pub_key_b64_url: d.box_pub_key_b64_url.clone(),
        }).collect();
    if approved_devices.is_empty() {
        return Err(StudioError::InvalidRef("No verified linked Regents devices matched the selected device IDs.".into()));
    }
    Ok(OwnedDeviceScope {
        scope_id: Uuid::new_v4().to_string(),
        created_at: Utc::now(),
        execution_classification: "ownedRemoteDevice".into(),
        non_transitive: true,
        approved_devices,
    })
}

/// Intersects `current` scope with `subset_device_ids` so a request's approved device set can only narrow, never expand.
pub fn narrow_owned_device_scope(current: &OwnedDeviceScope, subset_device_ids: &[String]) -> OwnedDeviceScope {
    let allowed: BTreeSet<&str> = subset_device_ids.iter().map(String::as_str).collect();
    let mut narrowed = current.clone();
    narrowed.approved_devices.retain(|d| allowed.contains(d.device_id.as_str()));
    narrowed
}

/// Secret-free, prompt-free, weight-free portable configuration recipe for replicating a pinned
/// local model across a user's machines (e.g., devices linked via Regents Web / Mobile).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelRecipeBundle {
    pub schema_version: u32,
    pub exported_at: DateTime<Utc>,
    pub source_device_label: String,
    pub artifact: ModelArtifact,
    pub profile: ExecutionProfile,
    pub latest_evaluation: Option<EvaluationRun>,
    pub notice: String,
}

pub fn export_model_recipe_bundle(
    store: &PinnedArtifactStore,
    artifact_id: &str,
    source_device_label: &str,
) -> Result<LocalModelRecipeBundle, StudioError> {
    let mut artifact = store.data.artifacts.iter().find(|a| a.artifact_id == artifact_id).cloned()
        .ok_or_else(|| StudioError::InvalidRef(format!("pinned artifact `{artifact_id}` not found")))?;
    let profile = store.data.profiles.iter().find(|p| p.artifact_id == artifact_id).cloned()
        .ok_or_else(|| StudioError::InvalidRef(format!("execution profile for `{artifact_id}` not found")))?;
    let latest_evaluation = store.valid_evaluations_for(&profile).last().copied().cloned();
    // Strip machine-local filesystem paths before exporting so recipes stay portable & secret-free!
    artifact.local_dir = None;
    if let ArtifactProvenance::LocalFile { ref mut path } = artifact.provenance {
        let fname = Path::new(path.as_str()).file_name().and_then(|n| n.to_str()).unwrap_or("local.gguf").to_string();
        *path = fname;
    }
    Ok(LocalModelRecipeBundle {
        schema_version: 1,
        exported_at: Utc::now(),
        source_device_label: source_device_label.into(),
        artifact,
        profile,
        latest_evaluation,
        notice: "Portable Cloak local model recipe (zero weights, zero prompts, zero secrets). Import side-by-side on another Cloak device to reproduce this exact pinned revision and execution profile.".into(),
    })
}

pub fn import_model_recipe_bundle(
    store: &mut PinnedArtifactStore,
    raw_json: &str,
) -> Result<ModelArtifact, StudioError> {
    let bundle: LocalModelRecipeBundle = serde_json::from_str(raw_json)?;
    if bundle.schema_version != 1 {
        return Err(StudioError::InvalidRef(format!("unsupported recipe schema version {}", bundle.schema_version)));
    }
    let mut artifact = bundle.artifact;
    // Imported recipes are not yet verified on this target disk until installed/verified locally.
    artifact.local_dir = None;
    artifact.files_verified = false;
    artifact.installed_at = None;
    artifact.badge_text = format!("Imported recipe from {} · Install to verify on this device", bundle.source_device_label);
    let mut profile = bundle.profile;
    profile.artifact_id = artifact.artifact_id.clone();
    profile.refresh_fingerprint();
    store.pin_side_by_side(artifact.clone(), profile)?;
    Ok(artifact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_models_studio::{HfInspectConfig, inspect_hf_mlx_repo, inspect_local_mlx_dir, search_hf_mlx_repos};
    use axum::{Router, http::Uri, routing::{get, post}};

    #[tokio::test]
    async fn milestone_1b_mlx_local_remote_and_hardware_gate() {
        let tmp = tempfile::tempdir().unwrap();
        let mlx_dir = tmp.path().join("Qwen3-8B-4bit");
        fs::create_dir_all(&mlx_dir).unwrap();
        fs::write(mlx_dir.join("config.json"), br#"{"model_type":"qwen3","max_position_embeddings":32768,"hidden_size":4096,"num_hidden_layers":36,"num_key_value_heads":8,"quantization":{"bits":4,"group_size":64}}"#).unwrap();
        fs::write(mlx_dir.join("tokenizer.json"), b"{}").unwrap();
        fs::write(mlx_dir.join("model.safetensors"), b"weights").unwrap();

        // Apple Silicon host -> Supported MLX snapshot
        let art_mac = inspect_local_mlx_dir(&mlx_dir, true, 32 * 1_073_741_824, Some(100 * 1_073_741_824)).unwrap();
        assert_eq!(art_mac.format, ArtifactFormat::MlxSnapshot);
        assert_eq!(art_mac.compatibility, crate::local_models_studio::CompatibilityVerdict::Supported);
        assert_eq!(art_mac.mlx_metadata.as_ref().unwrap().quantization_bits, Some(4));

        // Non-Apple-Silicon host -> cleanly Unsupported with honest explanation
        let art_win = inspect_local_mlx_dir(&mlx_dir, false, 32 * 1_073_741_824, None).unwrap();
        assert!(matches!(art_win.compatibility, crate::local_models_studio::CompatibilityVerdict::Unsupported { ref reason } if reason.contains("Apple Silicon")));

        // Remote HF MLX inspect + search over mock server (never downloads safetensors!)
        let app = Router::new()
            .route("/api/models/mlx-community/Qwen3-8B-4bit", get(|| async {
                axum::Json(serde_json::json!({
                    "sha": "mlx9988776655",
                    "gated": false,
                    "tags": ["mlx", "license:apache-2.0"],
                    "siblings": [
                        { "rfilename": "config.json", "size": 120, "lfs": { "oid": "aaaa", "size": 120 } },
                        { "rfilename": "tokenizer.json", "size": 400, "lfs": { "oid": "bbbb", "size": 400 } },
                        { "rfilename": "model.safetensors", "size": 4_500_000_000u64, "lfs": { "oid": "cccc", "size": 4_500_000_000u64 } }
                    ]
                }))
            }))
            .route("/mlx-community/Qwen3-8B-4bit/resolve/mlx9988776655/config.json", get(|| async {
                r#"{"model_type":"qwen3_vl","vision_config":{},"max_position_embeddings":32768,"quantization":{"bits":4,"group_size":64}}"#
            }))
            .route("/api/models", get(|uri: Uri| async move {
                let q = uri.query().unwrap_or("");
                assert!(q.contains("filter=mlx"));
                axum::Json(serde_json::json!([{ "id": "mlx-community/Qwen3-8B-4bit", "author": "mlx-community", "downloads": 9000, "likes": 200, "gated": false, "tags": ["mlx"] }]))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let cfg = HfInspectConfig { base_url: base, is_apple_silicon: true, ..Default::default() };
        let insp = inspect_hf_mlx_repo("mlx-community/Qwen3-8B-4bit", &cfg).await.unwrap();
        assert_eq!(insp.commit_sha, "mlx9988776655");
        assert_eq!(insp.compatibility, crate::local_models_studio::CompatibilityVerdict::Supported);
        assert_eq!(insp.download_specs.len(), 3);
        let srch = search_hf_mlx_repos("qwen3", 5, &cfg).await.unwrap();
        assert_eq!(srch.hits[0].repo_id, "mlx-community/Qwen3-8B-4bit");
    }

    #[tokio::test]
    async fn milestone_2_extended_eval_compare_and_context_inspector() {
        let app = Router::new()
            .route("/v1/models", get(|| async { axum::Json(serde_json::json!({ "data": [{"id": "m"}] })) }))
            .route("/v1/chat/completions", post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                if body.get("tools").is_some() {
                    return axum::Json(serde_json::json!({ "choices": [{ "message": { "tool_calls": [{ "function": { "name": "lookup_city_temp", "arguments": "{\"city\":\"Boston\"}" } }] } }], "usage": { "completion_tokens": 12 } }));
                }
                if body.get("response_format").is_some() {
                    return axum::Json(serde_json::json!({ "choices": [{ "message": { "content": "{\"status\":\"ok\",\"count\":2}" } }], "usage": { "completion_tokens": 10 } }));
                }
                axum::Json(serde_json::json!({ "choices": [{ "message": { "content": "2, 3, 5 — verified answer" } }], "usage": { "completion_tokens": 8 } }))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let mut prof = ExecutionProfile {
            profile_id: "p1".into(), artifact_id: "a1".into(), engine_name: "llama.cpp".into(),
            engine_build: "b5200".into(), backend: "metal".into(), context_length: 16_384,
            kv_cache_type_k: "q8_0".into(), kv_cache_type_v: "q8_0".into(), gpu_offload_layers: Some(-1),
            parallel_slots: 1, adapter_paths: vec![], speculative_draft_id: None, chat_template_hash: None,
            temperature: Some(0.0), top_p: None, seed: None, fingerprint: String::new(),
        };
        prof.refresh_fingerprint();

        let eval = run_extended_evaluation(ExtendedEvalRequest {
            base_url: base.clone(), model_id: "m".into(), artifact_id: "a1".into(), profile: prof.clone(),
            hardware_summary: "M4 Max".into(), warmup_runs: 1, sample_runs: 2, timeout_secs: Some(10),
            run_json_fixture: true, run_tool_fixture: true,
            personal_prompts: vec![PersonalPromptCheck { id: "math".into(), title: "Primes".into(), prompt: "primes".into(), expected_substring: "verified".into() }],
        }).await.unwrap();
        assert_eq!(eval.samples_collected, 2);
        assert!(eval.run.passed_capabilities().contains(&"tools".to_string()));
        assert!(eval.run.passed_capabilities().contains(&"json_schema".to_string()));

        let cmp = compare_two_profiles(CompareProfilesRequest {
            prompt: "Give three primes".into(),
            baseline: CompareTargetInput { label: "Baseline".into(), artifact_id: "a1".into(), base_url: base.clone(), model_id: "m".into(), profile_fingerprint: prof.fingerprint.clone() },
            candidate: CompareTargetInput { label: "Candidate".into(), artifact_id: "a2".into(), base_url: base, model_id: "m".into(), profile_fingerprint: "cand-fp".into() },
            max_tokens: Some(64), timeout_secs: Some(10), reference_usd_per_million_tokens: Some(3.0),
        }).await.unwrap();
        assert_eq!(cmp.local_api_fees_usd, 0.0);
        assert!(cmp.reference_rate_note.as_deref().unwrap().contains("Illustrative"));

        let snap = build_context_inspector_snapshot(&ContextInspectorInput {
            system_chars: 400, rag_chars: 1200, attachment_chars: 800, history_chars: 4000,
            reserved_reply_tokens: 1024, context_window_limit: 8192, active_artifact: None,
            active_profile: Some(prof), valid_eval_checks_passed: vec!["tool_call_fixture".into()],
            kv_cache_mode: Some("ephemeral".into()), kv_cache_entries: Some(2), observed_free_ram_bytes: Some(20 * 1_073_741_824),
        });
        assert!(!snap.will_truncate && snap.total_estimated_tokens > 2000);
    }

    #[test]
    fn milestone_3_staged_workspace_drift_guard_escalation_and_mobile_web_bridges() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        let stage_root = tmp.path().join("stage");
        fs::create_dir_all(&proj).unwrap();
        fs::write(proj.join("notes.txt"), "hello world\n").unwrap();
        fs::write(proj.join(".env"), "SECRET=1\n").unwrap();

        // Refuses secret files
        assert!(create_staged_workspace(&proj, &[".env".into()], &stage_root).is_err());

        // Stages file without touching original, computes manifest, detects drift fail-closed
        let sess = create_staged_workspace(&proj, &["notes.txt".into()], &stage_root).unwrap();
        fs::write(Path::new(&sess.staging_dir).join("notes.txt"), "hello staged world\n").unwrap();
        let manifest = build_staged_diff_manifest(&sess).unwrap();
        assert_eq!(manifest.changes.len(), 1);
        assert_eq!(manifest.to_mobile_approval_summary().file_count, 1);

        // External edit causes drift -> apply aborts with zero overwrites
        fs::write(proj.join("notes.txt"), "concurrent edit\n").unwrap();
        assert!(matches!(apply_staged_diff(&sess, &manifest.manifest_sha256), Err(StudioError::PolicyBlocked(ref m)) if m.contains("Drift detected")));
        assert_eq!(fs::read_to_string(proj.join("notes.txt")).unwrap(), "concurrent edit\n");

        // Fresh staging with no drift applies cleanly
        let sess2 = create_staged_workspace(&proj, &["notes.txt".into()], &stage_root).unwrap();
        fs::write(Path::new(&sess2.staging_dir).join("notes.txt"), "approved update\n").unwrap();
        let m2 = build_staged_diff_manifest(&sess2).unwrap();
        let applied = apply_staged_diff(&sess2, &m2.manifest_sha256).unwrap();
        assert_eq!(applied.applied_paths, vec!["notes.txt"]);
        assert_eq!(fs::read_to_string(proj.join("notes.txt")).unwrap(), "approved update\n");

        // Escalation bundle: explicit payload only, flags omitted turns, scrubs secrets, single-turn-only
        let fake_stripe = format!("{}_{}", "sk_live", "0123456789abcdefghijklmno");
        let esc = prepare_cloud_escalation_bundle(&EscalationBuildRequest {
            security_profile: SecurityProfile::PrivateCloud, offline_session_enforced: false,
            destination_route: DoorRoute::Near, target_model: "deepseek".into(),
            selected_prompt: format!("Compare those two designs above with token {fake_stripe}"),
            selected_local_answer: None, selected_context_excerpts: vec![], selected_attachment_names: vec![],
            earlier_turns_omitted: 4, private_terms: vec![], mask_entities: true,
            spend_limit_micro_usd: Some(50_000), candidate_fallback_routes: vec![DoorRoute::Local, DoorRoute::Venice],
        }).unwrap();
        assert!(esc.single_turn_only && esc.completeness_warning.is_some());
        assert!(!esc.outbound_payload.contains(&fake_stripe));
        assert_eq!(esc.allowed_fallback_routes, vec![DoorRoute::Venice]);

        // Regents Web Account -> non-transitive narrow-only OwnedDeviceScope
        let acct = RegentsAccountSummary {
            privy_user_id: "did:privy:1".into(), handle: Some("sean".into()), display_name: Some("Sean".into()),
            linked_wallets: vec![],
            linked_devices: vec![
                LinkedRegentsDevice { device_id: "mac-studio".into(), platform: "macos".into(), label: "Studio".into(), box_pub_key_b64_url: "pk1".into(), last_seen_at_unix: 10 },
                LinkedRegentsDevice { device_id: "iphone-16".into(), platform: "ios".into(), label: "iPhone".into(), box_pub_key_b64_url: "pk2".into(), last_seen_at_unix: 10 },
            ],
        };
        let scope = build_owned_device_scope_from_regents_account(SecurityProfile::PrivateCloud, &acct, &[]).unwrap();
        assert_eq!(scope.approved_devices.len(), 2);
        let narrowed = narrow_owned_device_scope(&scope, &["mac-studio".into(), "untrusted-friend".into()]);
        assert_eq!(narrowed.approved_devices.len(), 1);
        assert_eq!(narrowed.approved_devices[0].device_id, "mac-studio");

        // Offline readiness check
        let ready = check_offline_readiness(&OfflineReadinessInput {
            workflow_name: "Offline Q&A".into(), security_profile: SecurityProfile::LocalOnly, offline_session_enforced: true,
            has_verified_local_model: true, active_model_label: Some("Qwen3".into()), local_engine_available: true,
            rag_folder_count: 1, requires_rag_folders: true, offline_dataset_count: 0, requires_offline_dataset: false,
        });
        assert!(ready.ready_offline);
    }
}
